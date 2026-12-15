use pyo3::{
    Bound, PyAny, PyErr, PyResult, Python,
    exceptions::PyKeyError,
    intern,
    prelude::PyDictMethods,
    types::{
        PyAnyMethods, PyBool, PyDict, PyInt, PyString, PyStringMethods, PyTuple, PyTupleMethods,
        PyType,
    },
};
use smallvec::{SmallVec, smallvec};

use crate::common::{
    failure::LengthRule,
    naming::type_name_of,
    py_typing::type_origin,
    reader::{Key, Reader, RecordKey, Text, kind},
    runtime,
    structures::{
        converter::{
            convert::ObjectConverter, decode::Converter, predicates::is_typed_dict,
            tagged::TagGroup,
        },
        cursor::Checkpoint,
        enums::{Constructor, PathSegment, Scalar, Shape},
        errors::{Fail, non_text_key},
        plan::{FieldDecode, FieldPlan, RecordPlan},
        values::{string_from_parts, string_from_read_text},
    },
    types::{Decoded, FieldValues, Length, NodeId, Outcome},
};

pub(crate) struct Entries<'a> {
    pub(crate) items: SmallVec<[(Text<'a>, usize); 16]>,
    pub(crate) end: Checkpoint,
}

impl<'py, 'a, W: Reader<'a>> Converter<'_, 'py, W> {
    pub(super) fn decode_struct(&mut self, id: NodeId) -> Decoded<'py> {
        let plan = self.plan.record_plan(id);
        let found = self.wire.peek_kind()?;
        if plan.tag.is_some() {
            let group = TagGroup {
                members: std::slice::from_ref(&id),
                lookup: None,
                tag_index: plan.tag_index.as_ref(),
                optional_tag: true,
            };
            if let Some(value) = self.decode_tagged(&group, found)? {
                return Ok(value);
            }
        } else if plan.array_like && found == kind::ARRAY {
            return self.decode_array_struct(id);
        } else if !plan.array_like && found == kind::MAP {
            return self.decode_map_struct(id);
        }
        let expected = if plan.array_like { "array" } else { "object" };
        Err(Fail::mismatch(expected, kind::container_name(found)))
    }

    fn decode_array_struct(&mut self, id: NodeId) -> Decoded<'py> {
        let plan = self.plan.record_plan(id);
        let mut values: FieldValues<'py> = smallvec![None; plan.fields.len()];
        let length = Length::at_least(plan.min_array_length);
        self.decode_sequence(&length, self.fields_call_user_code(id), |this, index| {
            match plan.fields.get(index) {
                Some(field) => values[index] = Some(this.decode_node(field.node)?),
                None => {
                    plan.check_extra_array_item(0)?;
                    this.skip()?;
                }
            }
            Ok(())
        })?;
        plan.instantiate(self.py, values)
    }

    fn decode_map_struct(&mut self, id: NodeId) -> Decoded<'py> {
        let plan = self.plan.record_plan(id);
        let start = self.wire.checkpoint();
        if !self.fields_call_user_code(id) {
            let len = self.wire.enter_map()?;
            if matches!(plan.constructor, Constructor::Direct { .. }) {
                match self.fill_direct(len, plan, 0) {
                    Ok((instance, present)) => {
                        return plan.finish_direct(self.py, instance, present);
                    }
                    Err(fail) if fail.is_syntax() => return Err(fail),
                    Err(_) => self.wire.restore(start),
                }
            } else {
                match self.fill_values(len, plan, 0) {
                    Ok(values) => return plan.instantiate(self.py, values),
                    Err(fail) if fail.is_syntax() => return Err(fail),
                    Err(_) => self.wire.restore(start),
                }
            }
        }
        let entries = self.index_map()?;
        let values = self.entry_values(&entries, plan)?;
        plan.instantiate(self.py, values)
    }

    #[inline(always)]
    fn decode_field(&mut self, field: &FieldPlan) -> Decoded<'py> {
        self.decode_node_hint(field.node, field.hint)
    }

    #[inline(always)]
    pub(crate) fn decode_node_hint(&mut self, id: NodeId, hint: FieldDecode) -> Decoded<'py> {
        match hint {
            FieldDecode::Str | FieldDecode::OptionalStr => {
                if let Some((text, ascii)) = self.wire.plain_string() {
                    self.wire.position += text.len() + 2;
                    return Ok(string_from_parts(self.py, text, ascii)?.into_any());
                }
                if self.wire.peek_kind()? != kind::STR {
                    return self.decode_node(id);
                }
                let text = self.wire.read_string()?;
                Ok(string_from_read_text(self.py, &text)?.into_any())
            }
            FieldDecode::Enum => {
                let node = self.plan.node(id);
                let Shape::Enum(members) = &node.shape else {
                    unreachable!()
                };
                if let Some((text, _)) = self.wire.plain_string()
                    && let Some(value) = members.members.get_str(text)
                {
                    self.wire.position += text.len() + 2;
                    return Ok(value.bind(self.py).clone());
                }
                self.decode_enum(node.ty.bind(self.py), members)
            }
            FieldDecode::DateTime => self.decode_datetime(self.plan.node(id).accepted_kinds),
            FieldDecode::Int => {
                if let Some(scalar) = self.wire.read_integer()? {
                    return match scalar {
                        Scalar::Float(_) if self.plan.lax => crate::common::lax::primitive(
                            self.py,
                            crate::common::structures::enums::Primitive::Int,
                            &scalar,
                        )?
                        .ok_or_else(|| Fail::mismatch("int", "float")),
                        Scalar::Float(_) => Err(Fail::mismatch("int", "float")),
                        _ => Ok(scalar.to_py_checked(self.py)?),
                    };
                }
                self.decode_node(id)
            }
            FieldDecode::LiteralStr if self.wire.peek_kind()? == kind::STR => {
                let start = self.wire.checkpoint();
                let text = self.wire.read_string()?;
                if let Shape::Literal(literal) = &self.plan.node(id).shape
                    && let Some(value) = literal.find_str(self.py, &text)
                {
                    return Ok(value);
                }
                self.wire.restore(start);
                self.decode_node(id)
            }
            FieldDecode::TaggedUnion => self.decode_tagged_union(id),
            _ => self.decode_node(id),
        }
    }

    #[inline(never)]
    fn decode_tagged_union(&mut self, id: NodeId) -> Decoded<'py> {
        let found = self.wire.peek_kind()?;
        let Shape::Union(union) = &self.plan.node(id).shape else {
            unreachable!("tagged union hint requires a union")
        };
        if union.tagged_kinds & found != 0 {
            let group = TagGroup {
                members: &union.tagged,
                lookup: union.tag_lookup.as_ref().map(|lookup| lookup.bind(self.py)),
                tag_index: union.tag_index.as_ref(),
                optional_tag: false,
            };
            if let Some(value) = self.decode_tagged(&group, found)? {
                return Ok(value);
            }
        }
        self.decode_node(id)
    }

    pub(crate) fn fill_direct(
        &mut self,
        len: Option<usize>,
        plan: &RecordPlan,
        first_index: usize,
    ) -> Outcome<(Bound<'py, PyAny>, u64)> {
        let Constructor::Direct { layout, class, .. } = &plan.constructor else {
            unreachable!("direct decoding requires a direct constructor")
        };
        let layout = layout.get();
        let instance = runtime::allocate(class.bind(self.py))?;
        let mut present = 0u64;
        let mut index = first_index;
        let mut next_slot = 0;
        loop {
            let next = plan.fields.get(next_slot);
            let expected_key = next.and_then(|field| field.json_key.as_ref());
            let required = next
                .and_then(|field| field.next_required)
                .and_then(|slot| plan.fields[slot].json_key.as_ref().map(|key| (slot, key)));
            let Some(key) = self
                .wire
                .next_record_key(len, index, expected_key, required)?
            else {
                break;
            };
            let slot = match key {
                RecordKey::Expected => next_slot,
                RecordKey::Required(slot) => slot,
                RecordKey::Other(Key::Text(key)) => {
                    let Some(slot) = plan.slot_of(&key, next_slot) else {
                        plan.check_unknown_key(&key)?;
                        self.skip()?;
                        index += 1;
                        continue;
                    };
                    slot
                }
                RecordKey::Other(Key::Value(found)) => return Err(non_text_key(found)),
            };
            next_slot = slot + 1;
            let value = self.decode_field(&plan.fields[slot])?;
            runtime::write_slot(&instance, layout.offsets[slot], value);
            present |= 1u64.rotate_left(slot as u32);
            index += 1;
        }
        self.wire.leave();
        Ok((instance, present))
    }

    #[inline(always)]
    pub(crate) fn fill_values(
        &mut self,
        len: Option<usize>,
        plan: &RecordPlan,
        first_index: usize,
    ) -> Outcome<FieldValues<'py>> {
        let mut values: FieldValues<'py> = smallvec![None; plan.fields.len()];
        self.each_entry(len, first_index, |this, key, index| {
            match plan.slot_of(&key, index - first_index) {
                Some(slot) => values[slot] = Some(this.decode_node(plan.fields[slot].node)?),
                None => {
                    plan.check_unknown_key(&key)?;
                    this.skip()?;
                }
            }
            Ok(())
        })?;
        check_required_fields(plan, &values)?;
        self.wire.leave();
        Ok(values)
    }

    pub(crate) fn index_map(&mut self) -> Outcome<Entries<'a>> {
        let len = self.wire.enter_map()?;
        let mut items = SmallVec::new();
        self.each_entry(len, 0, |this, key, _| {
            items.push((key, this.wire.position));
            this.skip()
        })?;
        Ok(Entries {
            items,
            end: self.wire.checkpoint(),
        })
    }

    pub(crate) fn entry_values(
        &mut self,
        entries: &Entries<'a>,
        plan: &RecordPlan,
    ) -> Outcome<FieldValues<'py>> {
        let mut latest_entry: SmallVec<[Option<usize>; 16]> = smallvec![None; plan.fields.len()];
        for (entry, (key, _)) in entries.items.iter().enumerate() {
            if let Some(&slot) = plan.slot_by_name.get(key.as_ref()) {
                latest_entry[slot] = Some(entry);
            } else {
                plan.check_unknown_key(key)?;
            }
        }
        let mut values = SmallVec::with_capacity(plan.fields.len());
        for (field, entry) in plan.fields.iter().zip(latest_entry) {
            let Some(entry) = entry else {
                if field.is_required {
                    return Err(Fail::missing_field(&field.name));
                }
                values.push(None);
                continue;
            };
            let (key, position) = &entries.items[entry];
            self.wire.restore(entries.end.moved_to(*position));
            let value = self
                .decode_node(field.node)
                .map_err(|fail| fail.at(PathSegment::Key(key.to_string())))?;
            values.push(Some(value));
        }
        self.wire.restore(entries.end);
        self.wire.leave();
        Ok(values)
    }
}

fn read_field<'py>(
    obj: &Bound<'py, PyAny>,
    name: &Bound<'py, PyString>,
    getter: Getter,
) -> Option<Bound<'py, PyAny>> {
    match (obj.getattr(name), getter) {
        (Ok(value), _) => Some(value),
        (Err(_), Getter::Attribute) => None,
        (Err(_), Getter::AttributeThenItem) => obj.get_item(name).ok(),
    }
}

fn record_class<'py>(py: Python<'py>, plan: &RecordPlan) -> PyResult<Bound<'py, PyAny>> {
    if let Constructor::Direct { class, .. } = &plan.constructor {
        return Ok(class.bind(py).clone().into_any());
    }
    let target = plan.target.bind(py);
    Ok(type_origin(target)?.unwrap_or_else(|| target.clone()))
}

struct PreparedModel<'py> {
    class: Bound<'py, PyAny>,
    record: Bound<'py, PyDict>,
    fields_set: Bound<'py, PyAny>,
    extras: Bound<'py, PyDict>,
}

impl<'py> PreparedModel<'py> {
    fn new(dict: &Bound<'py, PyDict>, plan: &RecordPlan) -> PyResult<Self> {
        let py = dict.py();
        let class = record_class(py, plan)?;
        let (record, fields_set, extras) = class
            .call_method1(intern!(py, "__rune_prepare_input__"), (dict,))?
            .extract()?;
        Ok(Self {
            class,
            record,
            fields_set,
            extras,
        })
    }

    fn finish(self, instance: &Bound<'py, PyAny>, strict: bool) -> PyResult<()> {
        let py = instance.py();
        let state = instance.getattr(intern!(py, "__dict__"))?;
        state.set_item(intern!(py, "__rune_fields_set__"), self.fields_set)?;
        if !self.extras.is_empty() {
            state.set_item(intern!(py, "__rune_extra__"), self.extras)?;
        }
        self.class
            .call_method1(intern!(py, "__rune_validate_fields__"), (instance, strict))?;
        Ok(())
    }
}

fn check_required_fields(plan: &RecordPlan, values: &FieldValues<'_>) -> Outcome<()> {
    for (field, value) in plan.fields.iter().zip(values) {
        if field.is_required && value.is_none() {
            return Err(Fail::missing_field(&field.name));
        }
    }
    Ok(())
}

fn strict_int_error(value: &Bound<'_, PyAny>, field: &str) -> Fail {
    fn build_error(value: &Bound<'_, PyAny>, field: &str) -> PyResult<PyErr> {
        let py = value.py();
        let message = "Input should be a valid integer";
        let detail = PyDict::new(py);
        detail.set_item("type", "int_type")?;
        detail.set_item("loc", (field,))?;
        detail.set_item("msg", message)?;
        detail.set_item("input", value)?;
        Ok(crate::exceptions::validation_error(
            py,
            (message, vec![detail.unbind()]),
        ))
    }

    match build_error(value, field) {
        Ok(error) | Err(error) => error.into(),
    }
}

fn as_dict<'py>(obj: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyDict>> {
    match obj.cast::<PyDict>() {
        Ok(dict) => Ok(dict.clone()),
        Err(_) => {
            let dict = PyDict::new(obj.py());
            dict.call_method1(intern!(obj.py(), "update"), (obj,))?;
            Ok(dict)
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Getter {
    Attribute,
    AttributeThenItem,
}

impl<'p, 'py> ObjectConverter<'p, 'py> {
    pub(crate) fn sequence_to_struct(
        &mut self,
        items: &[Bound<'py, PyAny>],
        member: NodeId,
        tag_read: bool,
    ) -> Decoded<'py> {
        let plan = self.plan.record_plan(self.base(member));
        let leading = usize::from(plan.tag.is_some());
        let required = leading + plan.min_array_length;
        if items.len() < required {
            return Err(Length::at_least(required).violation(items.len()));
        }
        if leading == 1 && !tag_read {
            self.check_tag(&items[0], plan, PathSegment::Index(0))?;
        }
        let field_count = plan.fields.len();
        if plan.forbid_unknown_fields && items.len() > leading + field_count {
            return Err(Fail::invalid(format!(
                "Expected `array` of at most length {field_count}, got {}",
                items.len() - leading
            )));
        }
        let values = self.nested(|this| {
            plan.fields
                .iter()
                .enumerate()
                .map(|(index, field)| match items.get(leading + index) {
                    Some(item) => this
                        .convert(item, field.node)
                        .map(Some)
                        .map_err(|fail| fail.at(PathSegment::Index(leading + index))),
                    None => Ok(None),
                })
                .collect::<Outcome<FieldValues<'py>>>()
        })?;
        let value = plan.instantiate(self.py, values)?;
        self.constrain(member, value)
    }

    pub(crate) fn convert_dict(&mut self, obj: &Bound<'py, PyAny>, id: NodeId) -> Decoded<'py> {
        let py = self.py;
        if let Some(member) = self.find(id, |shape| matches!(shape, Shape::Dict { .. })) {
            let dict = self.build_dict(&as_dict(obj)?, member)?;
            return self.constrain(member, dict.into_any());
        }
        if let Some(member) = self.find(id, |shape| matches!(shape, Shape::Frozendict { .. })) {
            let Shape::Frozendict { class, .. } = self.base_shape(member) else {
                unreachable!("member is checked as a frozendict above")
            };
            let dict = self.build_dict(&as_dict(obj)?, member)?;
            return self.constrain(member, class.bind(py).call1((dict,))?);
        }
        if let Some(union) = self.tagged_group(id)
            && !self.plan.record_plan(union.tagged[0]).array_like
        {
            let dict = as_dict(obj)?;
            let tag_field = &self.plan.record_plan(union.tagged[0]).tag_field;
            let Some(tag) = dict.get_item(tag_field)? else {
                return Err(Fail::missing_field(tag_field));
            };
            let member = self.lookup_tag(union, &tag, PathSegment::Key(tag_field.clone()))?;
            return self.dict_to_struct(&dict, member, true);
        }
        let map_struct = |shape: &Shape| matches!(shape, Shape::Record(plan) if !plan.array_like || plan.is_model);
        if let Some(member) = self.find(id, map_struct) {
            return self.dict_to_struct(&as_dict(obj)?, member, false);
        }
        Err(self.mismatch(id, "object")?)
    }

    fn build_dict(
        &mut self,
        dict: &Bound<'py, PyDict>,
        member: NodeId,
    ) -> Outcome<Bound<'py, PyDict>> {
        let py = self.py;
        let (Shape::Dict { key, values, .. } | Shape::Frozendict { key, values, .. }) =
            self.base_shape(member)
        else {
            unreachable!("member is checked as a dict above")
        };
        let (key, values) = (*key, *values);
        let out = PyDict::new(py);
        self.nested(|this| {
            for (item_key, item_value) in dict.iter() {
                let is_key = item_key.is_exact_instance_of::<PyString>();
                let converted_key = this
                    .convert_value(&item_key, key, is_key)
                    .map_err(|fail| fail.at(PathSegment::DictKey))?;
                let converted_value = this
                    .convert(&item_value, values)
                    .map_err(|fail| fail.at(PathSegment::MappingKey(item_key.clone().unbind())))?;
                out.set_item(converted_key, converted_value)?;
            }
            Ok(())
        })?;
        Ok(out)
    }

    fn dict_to_struct(
        &mut self,
        dict: &Bound<'py, PyDict>,
        member: NodeId,
        tag_read: bool,
    ) -> Decoded<'py> {
        let plan = self.plan.record_plan(self.base(member));
        let prepared = plan
            .is_model
            .then(|| PreparedModel::new(dict, plan))
            .transpose()?;
        let record = prepared.as_ref().map_or(dict, |model| &model.record);
        let values = self.nested(|this| this.convert_record_fields(record, plan, tag_read))?;
        let instance = plan.instantiate(self.py, values)?;
        if let Some(model) = prepared {
            model.finish(&instance, self.strict)?;
        }
        self.constrain(member, instance)
    }

    fn convert_record_fields(
        &mut self,
        record: &Bound<'py, PyDict>,
        plan: &RecordPlan,
        tag_read: bool,
    ) -> Outcome<FieldValues<'py>> {
        let mut values: FieldValues<'py> = smallvec![None; plan.fields.len()];
        for (key, value) in record.iter() {
            let Ok(key) = key.cast_exact::<PyString>() else {
                return Err(Fail::invalid("Expected `str`".to_owned()).at(PathSegment::DictKey));
            };
            let key = key.to_str()?;
            match plan.slot_by_name.get(key) {
                Some(&slot) => {
                    let field = &plan.fields[slot];
                    let converted = self.convert_record_field(field, &value, key, plan.is_model)?;
                    values[slot] = Some(converted);
                }
                None if plan.tag.is_some() && key == plan.tag_field => {
                    if !tag_read {
                        self.check_tag(&value, plan, PathSegment::Key(key.to_owned()))?;
                    }
                }
                None => plan.check_unknown_key(key)?,
            }
        }
        check_required_fields(plan, &values)?;
        Ok(values)
    }

    fn convert_record_field(
        &mut self,
        field: &FieldPlan,
        value: &Bound<'py, PyAny>,
        key: &str,
        is_model: bool,
    ) -> Decoded<'py> {
        let failure = match self.convert(value, field.node) {
            Ok(converted) => return Ok(converted),
            Err(failure) => failure,
        };

        if is_model && self.strict && matches!(field.hint, FieldDecode::Int) {
            let is_integer = value.is_instance_of::<PyInt>() && !value.is_instance_of::<PyBool>();
            if !is_integer && failure.is_validation(self.py) {
                return Err(strict_int_error(value, key));
            }
        }
        Err(failure.at(PathSegment::Key(key.to_owned())))
    }

    pub(crate) fn convert_other(&mut self, obj: &Bound<'py, PyAny>, id: NodeId) -> Decoded<'py> {
        let py = self.py;
        let class = obj.get_type();
        if self.is_own_instance(id, &class)? {
            return Ok(obj.clone());
        }
        if let Ok(tuple) = obj.cast::<PyTuple>() {
            let items: SmallVec<[_; 8]> = tuple.iter().collect();
            return self.convert_sequence(&items, id);
        }
        let is_mapping = class.hasattr(intern!(py, "__getitem__"))?;
        let is_dict =
            |shape: &Shape| matches!(shape, Shape::Dict { .. } | Shape::Frozendict { .. });
        if is_mapping && self.find(id, is_dict).is_some() {
            if !obj.hasattr(intern!(py, "keys"))? {
                return Err(self.mismatch(id, &type_name_of(obj))?);
            }
            return self.convert_dict(as_dict(obj)?.as_any(), id);
        }
        if is_mapping || self.from_attributes {
            let getter = if self.from_attributes && !is_mapping {
                Getter::Attribute
            } else {
                Getter::AttributeThenItem
            };
            let from_attributes = self.from_attributes;
            let record = |shape: &Shape| {
                matches!(shape, Shape::Record(plan)
                    if !matches!(plan.constructor, Constructor::Dict)
                        && (from_attributes || !plan.array_like))
            };
            if let Some(member) = self.find(id, record) {
                return self.object_to_struct(obj, member, getter, false);
            }
            if let Some(union) = self.tagged_group(id)
                && (from_attributes || !self.plan.record_plan(union.tagged[0]).array_like)
            {
                let tag_field = &self.plan.record_plan(union.tagged[0]).tag_field;
                let name = PyString::new(py, tag_field);
                let Some(tag) = read_field(obj, &name, getter) else {
                    return Err(Fail::missing_field(tag_field));
                };
                let member = self.lookup_tag(union, &tag, PathSegment::Key(tag_field.clone()))?;
                return self.object_to_struct(obj, member, getter, true);
            }
            if is_mapping && let Some(member) = self.find(id, is_typed_dict) {
                return self.mapping_to_typed_dict(obj, member);
            }
        }
        Err(self.mismatch(id, &type_name_of(obj))?)
    }

    fn is_own_instance(&self, id: NodeId, class: &Bound<'py, PyType>) -> PyResult<bool> {
        let py = self.py;
        let matches_class = |member: NodeId| -> PyResult<bool> {
            Ok(match self.base_shape(member) {
                Shape::Record(plan) if !matches!(plan.constructor, Constructor::Dict) => {
                    record_class(py, plan)?.is(class)
                }
                Shape::NamedTuple(tuple) => tuple.class.bind(py).is(class),
                _ => false,
            })
        };
        match self.union_of(id) {
            Some(union) => {
                for member in union
                    .plain
                    .iter()
                    .map(|member| member.node)
                    .chain(union.tagged.iter().copied())
                {
                    if matches_class(member)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            None => matches_class(id),
        }
    }

    fn object_to_struct(
        &mut self,
        obj: &Bound<'py, PyAny>,
        member: NodeId,
        getter: Getter,
        tag_read: bool,
    ) -> Decoded<'py> {
        let py = self.py;
        let plan = self.plan.record_plan(self.base(member));
        if plan.tag.is_some() && !tag_read {
            let name = PyString::new(py, &plan.tag_field);
            if let Some(tag) = read_field(obj, &name, getter) {
                self.check_tag(&tag, plan, PathSegment::Key(plan.tag_field.clone()))?;
            }
        }
        let values = self.nested(|this| {
            let mut use_attribute_names = None;
            let mut values = SmallVec::with_capacity(plan.fields.len());
            for field in &plan.fields {
                let attribute = field.key.bind(py);
                let attribute_name = attribute.to_str()?;
                let renamed = attribute_name != &*field.name;
                let encoded = || PyString::new(py, &field.name);
                let (found, label) = match (renamed, use_attribute_names) {
                    (false, _) | (true, Some(true)) => {
                        (read_field(obj, attribute, getter), attribute_name)
                    }
                    (true, Some(false)) => (read_field(obj, &encoded(), getter), &*field.name),
                    (true, None) => {
                        if let Some(found) = read_field(obj, attribute, getter) {
                            use_attribute_names = Some(true);
                            (Some(found), attribute_name)
                        } else if let Some(found) = read_field(obj, &encoded(), getter) {
                            use_attribute_names = Some(false);
                            (Some(found), &*field.name)
                        } else {
                            (None, attribute_name)
                        }
                    }
                };
                match found {
                    Some(found) => values
                        .push(Some(this.convert(&found, field.node).map_err(|fail| {
                            fail.at(PathSegment::Key(label.to_owned()))
                        })?)),
                    None if field.is_required => return Err(Fail::missing_field(label)),
                    None => values.push(None),
                }
            }
            Ok(values)
        })?;
        let value = plan.instantiate(py, values)?;
        self.constrain(member, value)
    }

    fn mapping_to_typed_dict(&mut self, obj: &Bound<'py, PyAny>, member: NodeId) -> Decoded<'py> {
        let py = self.py;
        let plan = self.plan.record_plan(self.base(member));
        let values = self.nested(|this| {
            let mut values = SmallVec::with_capacity(plan.fields.len());
            for field in &plan.fields {
                let item = match obj.get_item(field.key.bind(py)) {
                    Ok(item) => item,
                    Err(err) if err.is_instance_of::<PyKeyError>(py) => {
                        if field.is_required {
                            return Err(Fail::missing_field(&field.name));
                        }
                        values.push(None);
                        continue;
                    }
                    Err(err) => return Err(err.into()),
                };
                let converted = this
                    .convert(&item, field.node)
                    .map_err(|fail| fail.at(PathSegment::Key(field.name.to_string())))?;
                values.push(Some(converted));
            }
            Ok(values)
        })?;
        let value = plan.instantiate(py, values)?;
        self.constrain(member, value)
    }
}
