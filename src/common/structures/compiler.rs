use pyo3::{
    Bound, Py, PyAny, PyResult, Python,
    exceptions::PyTypeError,
    intern,
    prelude::{PyAnyMethods, PyDictMethods},
    types::{
        PyDict, PyFrozenSet, PyList, PyNone, PySet, PyString, PyStringMethods, PyTuple,
        PyTupleMethods,
    },
};

use crate::{
    common::{
        aliases::{expand_type_alias, type_arg_or_any, typevar_bound, union_members},
        cache::{cached_tag_lookup, plain_field_cache, plain_fields},
        classes::{class_tag, is_named_tuple_class, is_struct_class, model_class, struct_class},
        py_typing::{
            any, date, datetime, decimal_type, deque, frozendict, is_annotated_origin,
            is_enum_class, is_final_origin, is_literal_origin, is_new_type, is_plain_class,
            is_type, is_type_alias, is_typeddict_class, is_typevar, is_union_origin, is_unset_type,
            new_type_supertype, time, timedelta, type_args, type_name, type_origin, uuid,
        },
        raw::raw_type,
        structures::{
            enums::{
                AbstractContainer, ArrayOutput, BytesType, Constraint, ConstraintSubject,
                Constructor, Insertion, Primitive, Shape,
            },
            layout::{Field, ModelLayout, StructLayout, TupleLayout, own_class_layout},
            plan::{
                ArrayPlan, ConstraintSet, EnumPlan, FieldDecode, FieldPlan, GcMode, LiteralPlan,
                Node, RecordPlan, TuplePlan, UnionMember, UnionPlan,
            },
        },
        types::{NodeId, RuneMap, TagIndex},
    },
    constants::kind,
    msgpack::ext::ext_type,
};

pub(crate) struct Compiler<'py> {
    pub(crate) py: Python<'py>,
    pub(crate) has_hook: bool,
    pub(crate) lax: bool,
    pub(crate) nodes: Vec<Node>,
    pub(crate) constraint_sets: Vec<ConstraintSet>,
    pub(crate) compiled: RuneMap<usize, NodeId>,
}

impl<'py> Compiler<'py> {
    pub(crate) fn compile(&mut self, ty: &Bound<'py, PyAny>) -> PyResult<NodeId> {
        let key = ty.as_ptr() as usize;

        if let Some(&id) = self.compiled.get(&key) {
            return Ok(id);
        }

        if let Some(bound) = typevar_bound(ty)? {
            let id = self.compile(&bound)?;
            self.compiled.insert(key, id);
            return Ok(id);
        }

        let id = self.push_node(key, ty);
        self.apply_shape(ty, id)?;
        Ok(id)
    }

    fn push_node(&mut self, key: usize, ty: &Bound<'py, PyAny>) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(Node {
            ty: ty.clone().unbind(),
            shape: Shape::Any,
            accepted_kinds: kind::ANY,
            calls_user_code: false,
            children_call_user_code: false,
        });
        self.compiled.insert(key, id);
        id
    }

    fn apply_shape(&mut self, ty: &Bound<'py, PyAny>, id: NodeId) -> PyResult<()> {
        let shape = self.classify(ty, id)?;
        let node = &mut self.nodes[id];
        node.accepted_kinds = shape.accepted_kinds(self.lax);
        node.calls_user_code = shape.calls_user_code(self.has_hook);
        node.shape = shape;
        Ok(())
    }

    fn classify(&mut self, ty: &Bound<'py, PyAny>, id: NodeId) -> PyResult<Shape> {
        if ty.is(any(self.py)?) || is_typevar(ty)? {
            return Ok(Shape::Any);
        }

        if is_new_type(ty)? {
            return self.classify_as(new_type_supertype(ty)?, id);
        }

        if let Some(primitive) = Primitive::from_type(ty) {
            return Ok(Shape::Primitive(primitive));
        }

        let origin = type_origin(ty)?;
        if let Some(origin) = &origin {
            if is_union_origin(origin)? {
                let members = union_members(ty)?;
                let any = any(self.py)?;
                if members.iter().any(|member| member.is(any)) {
                    return Ok(Shape::Any);
                }
                return Ok(Shape::Union(self.union_plan(members)?));
            }
            if is_literal_origin(origin)? {
                return Ok(Shape::Literal(LiteralPlan::load(ty)?));
            }
            if is_final_origin(origin)? {
                return self.classify_as(type_arg_or_any(ty, 0)?, id);
            }
        }
        self.classify_concrete(ty, origin, id)
    }

    fn classify_concrete(
        &mut self,
        ty: &Bound<'py, PyAny>,
        origin: Option<Bound<'py, PyAny>>,
        id: NodeId,
    ) -> PyResult<Shape> {
        let base = origin.unwrap_or_else(|| ty.clone());

        if is_enum_class(&base)? {
            return Ok(Shape::Enum(EnumPlan::load(ty)?));
        }
        if let Some(shape) = self.collection_shape(ty, &base)? {
            return Ok(shape);
        }
        if let Some(shape) = self.record_shape(ty, &base, id)? {
            return Ok(shape);
        }
        if let Some(shape) = self.builtin_shape(&base)? {
            return Ok(shape);
        }
        if let Some(container) = AbstractContainer::of(&base)? {
            return self.abstract_container(ty, container);
        }
        if is_type_alias(&base) {
            return self.classify_alias(ty, id);
        }
        if is_annotated_origin(&base)? {
            return self.annotated(ty, id);
        }
        Ok(Shape::Custom(base.unbind()))
    }

    fn collection_shape(
        &mut self,
        ty: &Bound<'py, PyAny>,
        base: &Bound<'py, PyAny>,
    ) -> PyResult<Option<Shape>> {
        if self.is_array_type(base)? {
            let item = match type_args(ty)? {
                None => self.compile(any(self.py)?)?,
                Some(args) if args.is_empty() => self.compile(any(self.py)?)?,
                Some(args) if args.len() == 1 => self.compile(&args.get_item(0)?)?,
                Some(args) => self.union_item(ty, &args)?,
            };
            return Ok(Some(Shape::Array(ArrayPlan::new(
                vec![item],
                true,
                base.clone(),
            ))));
        }
        if frozendict(self.py).is_some_and(|class| base.is(class)) {
            let (keys, key, values) = self.dict_entries(ty)?;
            return Ok(Some(Shape::Frozendict {
                class: base.clone().unbind(),
                keys,
                key,
                values,
            }));
        }
        if is_type::<PyDict>(base) {
            let (keys, key, values) = self.dict_entries(ty)?;
            return Ok(Some(Shape::Dict { keys, key, values }));
        }
        if is_type::<PyTuple>(base) {
            return Ok(Some(self.tuple(ty, base.clone())?));
        }
        Ok(None)
    }

    fn record_shape(
        &mut self,
        ty: &Bound<'py, PyAny>,
        base: &Bound<'py, PyAny>,
        id: NodeId,
    ) -> PyResult<Option<Shape>> {
        if is_named_tuple_class(base)? {
            return Ok(Some(self.named_tuple(ty, base.clone())?));
        }

        if let Some(class) = model_class(ty)? {
            return Ok(Some(Shape::Record(Box::new(
                self.model_record(ty, &class)?,
            ))));
        }

        if is_struct_class(base)? {
            let member = TaggedMember {
                ty: ty.clone(),
                class: base.clone(),
                node: id,
            };
            return Ok(Some(Shape::Record(Box::new(self.record(&member)?))));
        }

        if is_typeddict_class(base)? || is_plain_class(base)? {
            return Ok(Some(Shape::Record(Box::new(self.plain_record(ty, base)?))));
        }

        Ok(None)
    }

    fn record_from_fields(
        &mut self,
        ty: &Bound<'py, PyAny>,
        class: &Bound<'py, PyAny>,
        fields: Box<[Field]>,
        tag: Option<Py<PyAny>>,
        tag_field: String,
        array_like: bool,
        forbid_unknown_fields: bool,
        tag_index: Option<TagIndex>,
    ) -> PyResult<RecordPlan> {
        let fields = fields
            .into_vec()
            .into_iter()
            .map(|field| {
                let node = self.compile(field.ty.bind(self.py))?;
                let hint = FieldDecode::of(&self.nodes, node);

                Ok(FieldPlan {
                    node,
                    hint,
                    is_required: field.default.is_none(),
                    default: None,
                    name: field.name,
                    key: field.key,
                })
            })
            .collect::<PyResult<Vec<_>>>()?;

        let slot_by_name: RuneMap<Box<str>, usize> = fields
            .iter()
            .enumerate()
            .map(|(slot, field)| (field.name.clone(), slot))
            .collect();

        if slot_by_name.len() != fields.len() {
            return Err(PyTypeError::new_err(format!(
                "{} has duplicate field names after applying `rename`",
                type_name(ty)?
            )));
        }

        let min_array_length = fields
            .iter()
            .rposition(|field| field.is_required)
            .map_or(0, |last_required| last_required + 1);

        let has_str_tag = tag
            .as_ref()
            .is_some_and(|tag| tag.bind(self.py).is_instance_of::<PyString>());

        let constructor = Constructor::detect(ty, class)?;
        let gc_mode = self.gc_mode(&fields);

        Ok(RecordPlan {
            target: ty.clone().unbind(),
            slot_by_name,
            min_array_length,
            fields,
            has_str_tag,
            tag,
            tag_field,
            array_like,
            forbid_unknown_fields,
            constructor,
            gc_mode,
            tag_index,
        })
    }

    fn builtin_shape(&self, base: &Bound<'py, PyAny>) -> PyResult<Option<Shape>> {
        if base.is(decimal_type(self.py)?) {
            return Ok(Some(Shape::Decimal));
        }
        if base.is(date(self.py)?) {
            return Ok(Some(Shape::Date));
        }
        if base.is(time(self.py)?) {
            return Ok(Some(Shape::Time));
        }
        if base.is(datetime(self.py)?) {
            return Ok(Some(Shape::DateTime));
        }
        if base.is(timedelta(self.py)?) {
            return Ok(Some(Shape::TimeDelta));
        }
        if base.is(uuid(self.py)?) {
            return Ok(Some(Shape::Uuid));
        }
        if let Some(bytes) = BytesType::from_type(base) {
            return Ok(Some(Shape::Bytes(bytes)));
        }
        if let Some(shape) = native_shape(base) {
            return Ok(Some(shape));
        }
        Ok(None)
    }

    fn dict_entries(
        &mut self,
        ty: &Bound<'py, PyAny>,
    ) -> PyResult<(Option<NodeId>, NodeId, NodeId)> {
        let args = type_args(ty)?;
        let key = args
            .as_ref()
            .and_then(|args| args.iter_borrowed().next().map(|arg| arg.to_owned()));
        let values = match args
            .as_ref()
            .and_then(|args| args.iter_borrowed().nth(1).map(|arg| arg.to_owned()))
        {
            Some(values) => self.compile(&values)?,
            None => self.compile(any(self.py)?)?,
        };
        let key_id = match key {
            Some(key) => self.compile(&key)?,
            None => self.compile(any(self.py)?)?,
        };
        let keys = (!matches!(
            self.nodes[key_id].shape,
            Shape::Any | Shape::Primitive(Primitive::Str)
        ))
        .then_some(key_id);
        Ok((keys, key_id, values))
    }

    fn constraint_subject(&self, id: NodeId) -> ConstraintSubject {
        match &self.nodes[id].shape {
            Shape::Constrained { inner, .. } => self.constraint_subject(*inner),
            shape => ConstraintSubject::of(shape),
        }
    }

    fn abstract_container(
        &mut self,
        ty: &Bound<'py, PyAny>,
        container: AbstractContainer,
    ) -> PyResult<Shape> {
        let concrete = match container {
            AbstractContainer::Sequence => self.py.get_type::<PyList>(),
            AbstractContainer::Set => self.py.get_type::<PySet>(),
            AbstractContainer::Mapping => self.py.get_type::<PyDict>(),
        };
        let concrete = match type_args(ty)? {
            None => concrete.into_any(),
            Some(args) if args.is_empty() => concrete.into_any(),
            Some(args) if args.len() == 1 => concrete.get_item(args.get_item(0)?)?,
            Some(args) => concrete.get_item(&args)?,
        };
        let inner = self.compile(&concrete)?;
        Ok(match container {
            AbstractContainer::Mapping => Shape::AbstractDict(inner),
            AbstractContainer::Sequence | AbstractContainer::Set => Shape::AbstractArray(inner),
        })
    }

    fn classify_alias(&mut self, ty: &Bound<'py, PyAny>, id: NodeId) -> PyResult<Shape> {
        let value = expand_type_alias(ty)?;
        self.classify_as(value, id)
    }

    fn classify_as(&mut self, ty: Bound<'py, PyAny>, id: NodeId) -> PyResult<Shape> {
        let ty = typevar_bound(&ty)?.unwrap_or(ty);
        self.nodes[id].ty = ty.clone().unbind();
        self.classify(&ty, id)
    }

    fn annotated(&mut self, ty: &Bound<'py, PyAny>, id: NodeId) -> PyResult<Shape> {
        let inner = ty.getattr(intern!(self.py, "__origin__"))?;
        let constraints = Constraint::from_annotated(ty)?;
        if constraints.is_empty() {
            return self.classify_as(inner, id);
        }
        let inner_id = self.compile(&inner)?;
        let subject = self.constraint_subject(inner_id);
        if let Some(constraint) = constraints
            .iter()
            .find(|constraint| !constraint.applies_to(subject))
        {
            return Err(PyTypeError::new_err(format!(
                "Can only set `{}` on {} - type `{}` is not supported",
                constraint.field(),
                constraint.requirement(),
                ty.repr()?
            )));
        }
        let constraints = constraints
            .into_iter()
            .map(|constraint| constraint.for_subject(self.py, subject))
            .collect::<PyResult<Vec<_>>>()?;
        let accepted_kinds = self.nodes[inner_id].accepted_kinds;
        self.constraint_sets.push(ConstraintSet {
            subject,
            constraints,
        });
        Ok(Shape::Constrained {
            inner: inner_id,
            accepted_kinds,
            constraints: self.constraint_sets.len() - 1,
        })
    }

    fn is_array_type(&self, base: &Bound<'py, PyAny>) -> PyResult<bool> {
        Ok(is_type::<PyList>(base)
            || is_type::<PySet>(base)
            || is_type::<PyFrozenSet>(base)
            || (base.is(deque(self.py)?) && !self.has_hook))
    }

    fn tuple(&mut self, ty: &Bound<'py, PyAny>, base: Bound<'py, PyAny>) -> PyResult<Shape> {
        let args = type_args(ty)?;
        let is_bare = args.as_ref().is_none_or(|args| args.is_empty())
            && (is_type::<PyTuple>(ty) || !ty.hasattr(intern!(self.py, "__args__"))?);
        let is_variadic = if is_bare {
            true
        } else {
            let args = args.as_ref().expect("non-bare tuple has arguments");
            args.len() == 2 && args.get_item(1)?.is(self.py.Ellipsis())
        };
        let items = if is_bare {
            vec![self.compile(any(self.py)?)?]
        } else {
            let args = args.as_ref().expect("non-bare tuple has arguments");
            self.compile_all(args, args.len() - usize::from(is_variadic))?
        };
        Ok(Shape::Array(ArrayPlan::new(items, is_variadic, base)))
    }

    fn named_tuple(&mut self, ty: &Bound<'py, PyAny>, class: Bound<'py, PyAny>) -> PyResult<Shape> {
        let layout = TupleLayout::load(ty, &class)?;
        let fields = layout
            .fields
            .iter()
            .map(|field| self.compile(field.ty.bind(self.py)))
            .collect::<PyResult<Vec<_>>>()?;
        Ok(Shape::NamedTuple(TuplePlan {
            class: class.unbind(),
            fields,
            required_count: layout.required_count,
            has_generated_new: layout.has_generated_new,
        }))
    }

    fn gc_mode(&self, fields: &[FieldPlan]) -> GcMode {
        if fields
            .iter()
            .any(|field| field.is_required && self.always_tracked(field.node))
        {
            GcMode::AlwaysTracked
        } else if fields.iter().all(|field| self.always_untracked(field.node)) {
            GcMode::AlwaysUntracked
        } else {
            GcMode::Scan
        }
    }

    fn always_tracked(&self, id: NodeId) -> bool {
        match &self.nodes[id].shape {
            Shape::Array(array) => matches!(array.output, ArrayOutput::List),
            Shape::Dict { .. } => true,
            Shape::Constrained { inner, .. } => self.always_tracked(*inner),
            _ => false,
        }
    }

    fn always_untracked(&self, id: NodeId) -> bool {
        match &self.nodes[id].shape {
            Shape::Primitive(_) | Shape::Literal(_) => true,
            Shape::Union(union) => {
                union.tagged.is_empty()
                    && union
                        .plain
                        .iter()
                        .all(|member| self.always_untracked(member.node))
            }
            Shape::Constrained { inner, .. } => self.always_untracked(*inner),
            _ => false,
        }
    }

    fn record(&mut self, member: &TaggedMember<'py>) -> PyResult<RecordPlan> {
        let ty = &member.ty;
        let layout = StructLayout::load(ty, &member.class)?;
        let tag_index = if layout.settings.tag.is_some() {
            self.build_tag_index_impl(std::slice::from_ref(member), &layout)?
        } else {
            None
        };
        self.record_from_fields(
            ty,
            &member.class,
            layout.fields,
            layout.settings.tag,
            layout.settings.tag_field,
            layout.settings.array_like,
            layout.settings.forbid_unknown_fields,
            tag_index,
        )
    }

    fn model_record(
        &mut self,
        ty: &Bound<'py, PyAny>,
        class: &Bound<'py, PyAny>,
    ) -> PyResult<RecordPlan> {
        let layout = ModelLayout::load(ty, class)?;
        self.record_from_fields(
            ty,
            class,
            layout.fields,
            layout.settings.tag,
            layout.settings.tag_field,
            layout.settings.array_like,
            layout.settings.forbid_unknown_fields,
            None,
        )
    }

    fn plain_record(
        &mut self,
        ty: &Bound<'py, PyAny>,
        class: &Bound<'py, PyAny>,
    ) -> PyResult<RecordPlan> {
        let cached = plain_field_cache(ty)?;
        let fields = cached
            .iter()
            .map(|(key, entry)| {
                let (field_ty, is_required, default): (Bound<'py, PyAny>, bool, Bound<'py, PyAny>) =
                    entry.extract()?;
                let key = key.cast_into::<PyString>()?;
                let node = self.compile(&field_ty)?;
                let hint = FieldDecode::of(&self.nodes, node);
                Ok(FieldPlan {
                    node,
                    hint,
                    name: key.to_str()?.into(),
                    key: key.unbind(),
                    is_required,
                    default: (!is_required).then(|| default.unbind()),
                })
            })
            .collect::<PyResult<Vec<_>>>()?;
        let slot_by_name: RuneMap<Box<str>, usize> = fields
            .iter()
            .enumerate()
            .map(|(slot, field)| (field.name.clone(), slot))
            .collect();
        let constructor = if is_typeddict_class(class)? {
            Constructor::Dict
        } else {
            Constructor::Keywords {
                pre_init: class
                    .getattr_opt(intern!(ty.py(), "__attrs_pre_init__"))?
                    .map(Bound::unbind),
            }
        };
        let gc_mode = self.gc_mode(&fields);
        Ok(RecordPlan {
            target: ty.clone().unbind(),
            slot_by_name,
            min_array_length: 0,
            fields,
            has_str_tag: false,
            tag: None,
            tag_field: String::new(),
            array_like: false,
            forbid_unknown_fields: false,
            constructor,
            gc_mode,
            tag_index: None,
        })
    }

    fn union_item(
        &mut self,
        ty: &Bound<'py, PyAny>,
        args: &Bound<'py, PyTuple>,
    ) -> PyResult<NodeId> {
        let any = any(self.py)?;
        if args.iter_borrowed().any(|arg| arg.is(any)) {
            return self.compile(any);
        }
        let args = args.iter_borrowed().map(|arg| arg.to_owned()).collect();
        let shape = Shape::Union(self.union_plan(args)?);
        let accepted_kinds = shape.accepted_kinds(self.lax);
        let calls_user_code = shape.calls_user_code(self.has_hook);
        let id = self.nodes.len();
        self.nodes.push(Node {
            ty: ty.clone().unbind(),
            shape,
            accepted_kinds,
            calls_user_code,
            children_call_user_code: false,
        });
        Ok(id)
    }

    fn union_plan(&mut self, mut args: Vec<Bound<'py, PyAny>>) -> PyResult<UnionPlan> {
        let mut accepts_none = false;
        let mut tagged = Vec::new();
        let mut plain: Vec<UnionMember> = Vec::new();

        let mut error = None;
        args.retain(|arg| {
            if error.is_some() {
                return false;
            }

            if arg.is_none() || is_type::<PyNone>(arg) {
                accepts_none = true;
                return false;
            }

            match is_unset_type(arg) {
                Ok(true) => false,
                Ok(false) => true,
                Err(err) => {
                    error = Some(err);
                    false
                }
            }
        });

        if let Some(error) = error {
            return Err(error);
        }

        if args.len() > 1 {
            args.retain(|arg| !arg.is(raw_type(self.py)));
        }

        args.into_iter().try_for_each(|arg| -> PyResult<()> {
            if let Some(class) = struct_class(&arg)?
                && class_tag(&class)?.is_some()
            {
                tagged.push((arg, class));
                return Ok(());
            }
            plain.push(UnionMember {
                node: self.compile(&arg)?,
                ty: arg.unbind(),
            });
            Ok(())
        })?;
        let tag_lookup = if tagged.len() > 1 {
            Some(cached_tag_lookup(self.py, &tagged)?.unbind())
        } else {
            None
        };
        let members = tagged
            .into_iter()
            .map(|(ty, class)| {
                Ok(TaggedMember {
                    node: self.compile(&ty)?,
                    ty,
                    class,
                })
            })
            .collect::<PyResult<Vec<_>>>()?;
        let tag_index = if members.is_empty() {
            None
        } else {
            self.build_tag_index(&members)?
        };
        let tagged: Vec<NodeId> = members.iter().map(|member| member.node).collect();
        let tagged_kinds = tagged
            .iter()
            .fold(0, |mask, &node| mask | self.nodes[node].accepted_kinds);
        let accepted_kinds = plain
            .iter()
            .map(|member| member.node)
            .chain(tagged.iter().copied())
            .fold(if accepts_none { kind::NULL } else { 0 }, |mask, node| {
                mask | self.nodes[node].accepted_kinds
            });
        Ok(UnionPlan {
            accepts_none,
            accepted_kinds,
            tagged_kinds,
            plain,
            tagged,
            tag_index,
            tag_lookup,
        })
    }

    fn build_tag_index(&self, members: &[TaggedMember<'py>]) -> PyResult<Option<TagIndex>> {
        let Some((first_member, _)) = members.split_first() else {
            return Ok(None);
        };

        let first_layout = StructLayout::load(&first_member.ty, &first_member.class)?;
        self.build_tag_index_impl(members, &first_layout)
    }

    fn build_tag_index_impl(
        &self,
        members: &[TaggedMember<'py>],
        first_layout: &StructLayout,
    ) -> PyResult<Option<TagIndex>> {
        let Some((first_member, remaining)) = members.split_first() else {
            return Ok(None);
        };

        let first = &first_layout.settings;
        let mut index = TagIndex::default();

        let mut insert = |layout: &StructLayout, member: &TaggedMember<'py>| -> PyResult<bool> {
            let Some(tag) = &layout.settings.tag else {
                return Ok(false);
            };

            if layout.settings.array_like != first.array_like
                || layout.settings.tag_field != first.tag_field
                || layout.has_field(&first.tag_field)
            {
                return Ok(false);
            }

            match index.insert(tag.bind(self.py), member.node)? {
                Insertion::Added => Ok(true),
                Insertion::Duplicate | Insertion::Unsupported => Ok(false),
            }
        };

        if !insert(first_layout, first_member)? {
            return Ok(None);
        }

        for member in remaining {
            let layout = StructLayout::load(&member.ty, &member.class)?;
            if !insert(&layout, member)? {
                return Ok(None);
            }
        }

        Ok(Some(index.finish()))
    }

    fn compile_all(&mut self, types: &Bound<'py, PyTuple>, len: usize) -> PyResult<Vec<NodeId>> {
        types
            .iter_borrowed()
            .take(len)
            .map(|ty| self.compile(&ty))
            .collect()
    }
}

struct TaggedMember<'py> {
    ty: Bound<'py, PyAny>,
    class: Bound<'py, PyAny>,
    node: NodeId,
}

pub(crate) fn plain_field_pairs<'py>(ty: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = ty.py();
    let fields = plain_fields(ty, true)?;

    let pairs = fields
        .iter()
        .map(|(name, entry)| {
            let (field_ty, _, _): (Bound<'py, PyAny>, bool, Bound<'py, PyAny>) = entry.extract()?;

            PyTuple::new(py, [name, field_ty])
        })
        .collect::<PyResult<Vec<_>>>()?;

    Ok(PyList::new(py, pairs)?.into_any())
}

#[inline(never)]
fn native_shape(base: &Bound<'_, PyAny>) -> Option<Shape> {
    let py = base.py();
    if base.is(raw_type(py)) {
        Some(Shape::Raw)
    } else if base.is(ext_type(py)) {
        Some(Shape::Ext)
    } else {
        None
    }
}

pub(crate) fn accepts_unset(ty: &Bound<'_, PyAny>) -> PyResult<bool> {
    if is_unset_type(ty)? {
        return Ok(true);
    }
    if is_new_type(ty)? {
        return accepts_unset(&new_type_supertype(ty)?);
    }
    if is_type_alias(ty) {
        return accepts_unset(&expand_type_alias(ty)?);
    }
    let Some(origin) = type_origin(ty)? else {
        return Ok(false);
    };
    if is_union_origin(&origin)? {
        if let Some(args) = type_args(ty)? {
            for arg in args.iter_borrowed() {
                if accepts_unset(&arg)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    } else if is_annotated_origin(&origin)? || is_final_origin(&origin)? {
        accepts_unset(&type_arg_or_any(ty, 0)?)
    } else {
        Ok(false)
    }
}
