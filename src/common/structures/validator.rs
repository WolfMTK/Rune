use pyo3::{
    Bound, Py, PyAny, PyResult,
    exceptions::PyTypeError,
    intern,
    prelude::PyAnyMethods,
    types::{PyList, PyListMethods, PyTuple, PyTupleMethods, PyType},
};

use crate::common::{
    aliases::{enter_type_alias, expand_type_alias, type_arg_or_any},
    classes::{
        is_model_class, is_named_tuple_class, is_struct_class, model_field_pairs,
        named_tuple_field_pairs, parametrized_identity, struct_field_pairs,
    },
    py_typing::{
        is_annotated_origin, is_final_origin, is_literal_origin, is_new_type, is_plain_class,
        is_type_alias, is_typeddict_class, is_typevar, is_union_origin, new_type_supertype,
        type_args, type_origin,
    },
    structures::{compiler::plain_field_pairs, plan::container_kind},
    types::RuneMap,
    validate::ensure_union_is_unambiguous,
};

#[derive(Default)]
pub(crate) struct Validator {
    visited_records: RuneMap<String, usize>,
    validated_types: RuneMap<usize, Py<PyAny>>,
    expanding_aliases: Vec<usize>,
    pending_records: Vec<usize>,
    recursive_references: usize,
}

impl Validator {
    pub(crate) fn visit(&mut self, ty: &Bound<'_, PyAny>) -> PyResult<()> {
        if ty.is_none() {
            return Ok(());
        }
        let key = ty.as_ptr() as usize;
        if self.validated_types.contains_key(&key) {
            return Ok(());
        }
        self.visit_inner(ty)?;
        self.validated_types.insert(key, ty.clone().unbind());
        Ok(())
    }

    fn visit_inner(&mut self, ty: &Bound<'_, PyAny>) -> PyResult<()> {
        if is_typevar(ty)? {
            return self.visit_typevar(ty);
        }
        if is_new_type(ty)? {
            return self.visit(&new_type_supertype(ty)?);
        }
        let origin = type_origin(ty)?;
        let base = origin.as_ref().unwrap_or(ty);
        if is_model_class(base)? {
            self.visit_record(base, ty, false, || model_field_pairs(ty, base))
        } else if is_struct_class(base)? {
            self.visit_record(base, ty, false, || struct_field_pairs(ty, base))
        } else if is_typeddict_class(base)? {
            self.visit_record(base, ty, true, || plain_field_pairs(ty))
        } else if is_plain_class(base)? {
            self.visit_record(base, ty, false, || plain_field_pairs(ty))
        } else if is_named_tuple_class(base)? {
            self.visit_record(base, ty, false, || named_tuple_field_pairs(ty))
        } else if let Some(origin) = origin {
            self.visit_generic(ty, &origin)
        } else if ty.is_instance_of::<PyType>() {
            Ok(())
        } else if is_type_alias(ty) {
            self.visit_alias(ty, ty)
        } else {
            Err(PyTypeError::new_err(format!(
                "Type '{}' is not supported",
                ty.repr()?
            )))
        }
    }

    fn visit_record<'py>(
        &mut self,
        class: &Bound<'py, PyAny>,
        ty: &Bound<'py, PyAny>,
        is_typed_dict: bool,
        field_pairs: impl FnOnce() -> PyResult<Bound<'py, PyAny>>,
    ) -> PyResult<()> {
        let identity = parametrized_identity(class, ty)?;
        let next_id = self.visited_records.len();
        let record_id = *self.visited_records.entry(identity).or_insert(next_id);
        if record_id < next_id {
            if self.pending_records.contains(&record_id) {
                self.recursive_references += 1;
            }
            return Ok(());
        }
        let is_nested = !self.pending_records.is_empty();
        let references_before = self.recursive_references;
        self.pending_records.push(record_id);
        let visited = self.visit_fields(field_pairs);
        self.pending_records.pop();
        match visited {
            Err(_)
                if is_nested && self.recursive_references > references_before && is_typed_dict =>
            {
                Err(PyTypeError::new_err(
                    "TypedDict type is incomplete: a recursively referenced \
                    type failed to initialize",
                ))
            }
            visited => visited,
        }
    }

    fn visit_fields<'py>(
        &mut self,
        field_pairs: impl FnOnce() -> PyResult<Bound<'py, PyAny>>,
    ) -> PyResult<()> {
        let pairs = field_pairs()?;
        if let Ok(pairs) = pairs.cast::<PyTuple>() {
            for pair in pairs.iter_borrowed() {
                self.visit_field_impl(&pair)?;
            }
            return Ok(());
        }
        if let Ok(pairs) = pairs.cast::<PyList>() {
            for pair in pairs.iter() {
                self.visit_field_impl(&pair)?;
            }
            return Ok(());
        }
        for pair in pairs.try_iter()? {
            self.visit_field_impl(&pair?)?;
        }
        Ok(())
    }

    #[inline(always)]
    fn visit_field_impl(&mut self, pair: &Bound<'_, PyAny>) -> PyResult<()> {
        if let Ok(pair) = pair.cast::<PyTuple>() {
            let field_ty = pair.get_borrowed_item(1)?;
            self.visit(&field_ty)
        } else {
            let field_ty = pair.get_item(1)?;
            self.visit(&field_ty)
        }
    }

    fn visit_alias(&mut self, ty: &Bound<'_, PyAny>, alias: &Bound<'_, PyAny>) -> PyResult<()> {
        let value = expand_type_alias(ty)?;
        enter_type_alias(&mut self.expanding_aliases, alias)?;
        let visited = self.visit(&value);
        self.expanding_aliases.pop();
        visited
    }

    fn visit_special_form(
        &mut self,
        ty: &Bound<'_, PyAny>,
        origin: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        if is_type_alias(origin) {
            self.visit_alias(ty, origin)
        } else if is_annotated_origin(origin)? {
            self.visit(&ty.getattr(intern!(ty.py(), "__origin__"))?)
        } else if is_final_origin(origin)? {
            self.visit(&type_arg_or_any(ty, 0)?)
        } else {
            Ok(())
        }
    }

    fn visit_typevar(&mut self, ty: &Bound<'_, PyAny>) -> PyResult<()> {
        let py = ty.py();
        let constraints = ty.getattr(intern!(py, "__constraints__"))?;
        if !constraints.cast::<PyTuple>()?.is_empty() {
            return Err(PyTypeError::new_err(format!(
                "Unbound TypeVar `{}` has constraints",
                ty.repr()?
            )));
        }
        let bound = ty.getattr(intern!(py, "__bound__"))?;
        if bound.is_none() {
            return Ok(());
        }
        self.visit(&bound)
    }

    fn visit_generic(&mut self, ty: &Bound<'_, PyAny>, origin: &Bound<'_, PyAny>) -> PyResult<()> {
        if is_literal_origin(origin)? {
            return Ok(());
        }
        if is_union_origin(origin)? {
            ensure_union_is_unambiguous(ty)?;
        } else if container_kind(origin)?.is_none() {
            return self.visit_special_form(ty, origin);
        }
        let py = ty.py();
        let ellipsis = py.Ellipsis();
        let Some(args) = type_args(ty)? else {
            return Ok(());
        };
        for arg in args.iter_borrowed() {
            if !arg.is(&ellipsis) {
                self.visit(&arg)?;
            }
        }
        Ok(())
    }
}
