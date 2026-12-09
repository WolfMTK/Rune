use std::fmt::Write;

use pyo3::{
    Bound, PyAny, PyResult,
    exceptions::PyValueError,
    intern,
    prelude::PyAnyMethods,
    types::{PyList, PyString, PyTuple, PyTupleMethods, PyType, PyTypeMethods},
};

use crate::{
    common::{
        model::{ModelInfo, own_model_info},
        py_typing::{
            origin_or_self, resolve_generic_fields, resolve_namedtuple_fields, struct_field_types,
            type_args, typing_generic_alias,
        },
        r#struct::{StructInfo, own_info},
    },
    constants::{GENERATED_NAMEDTUPLE_PREFIX, MODEL_INFO_ATTRIBUTE, STRUCT_INFO_ATTRIBUTE},
};

pub(crate) fn has_own_struct_info(candidate: &Bound<'_, PyAny>) -> PyResult<bool> {
    let Ok(class) = candidate.cast::<PyType>() else {
        return Ok(false);
    };
    Ok(own_info(class)?.is_some())
}

pub(crate) fn is_struct_class(candidate: &Bound<'_, PyAny>) -> PyResult<bool> {
    if has_own_struct_info(candidate)? {
        return Ok(true);
    }
    let Ok(class) = candidate.cast::<PyType>() else {
        return Ok(false);
    };
    let py = candidate.py();
    Ok(class
        .getattr_opt(intern!(py, STRUCT_INFO_ATTRIBUTE))?
        .is_some_and(|info| info.is_instance_of::<StructInfo>()))
}

pub(crate) fn is_named_tuple_class(candidate: &Bound<'_, PyAny>) -> PyResult<bool> {
    let py = candidate.py();
    let Ok(class) = candidate.cast::<PyType>() else {
        return Ok(false);
    };
    if class.is(py.get_type::<PyTuple>()) || !class.is_subclass_of::<PyTuple>()? {
        return Ok(false);
    }
    let Some(fields) = candidate.getattr_opt(intern!(py, "_fields"))? else {
        return Ok(false);
    };
    Ok(fields.is_instance_of::<PyTuple>() && candidate.hasattr(intern!(py, "_field_defaults"))?)
}

pub(crate) fn struct_class<'py>(ty: &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyAny>>> {
    let candidate = origin_or_self(ty)?;
    Ok(is_struct_class(&candidate)?.then_some(candidate))
}

pub(crate) fn struct_info<'py>(class: &Bound<'py, PyAny>) -> PyResult<Bound<'py, StructInfo>> {
    let info = match class.cast::<PyType>() {
        Ok(ty) => own_info(ty)?,
        Err(_) => None,
    };
    info.ok_or_else(|| match class.repr() {
        Ok(repr) => PyValueError::new_err(format!("Type '{repr}' isn't fully defined")),
        Err(err) => err,
    })
}

pub(crate) fn has_own_model_info(candidate: &Bound<'_, PyAny>) -> PyResult<bool> {
    let Ok(class) = candidate.cast::<PyType>() else {
        return Ok(false);
    };

    Ok(own_model_info(class)?.is_some())
}

pub(crate) fn is_model_class(candidate: &Bound<'_, PyAny>) -> PyResult<bool> {
    if has_own_model_info(candidate)? {
        return Ok(true);
    }

    let Ok(class) = candidate.cast::<PyType>() else {
        return Ok(false);
    };

    let py = candidate.py();

    Ok(class
        .getattr_opt(intern!(py, MODEL_INFO_ATTRIBUTE))?
        .is_some_and(|info| info.is_instance_of::<ModelInfo>()))
}

pub(crate) fn model_class<'py>(ty: &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyAny>>> {
    let candidate = origin_or_self(ty)?;

    Ok(is_model_class(&candidate)?.then_some(candidate))
}

pub(crate) fn model_info<'py>(class: &Bound<'py, PyAny>) -> PyResult<Bound<'py, ModelInfo>> {
    let info = match class.cast::<PyType>() {
        Ok(ty) => own_model_info(ty)?,
        Err(_) => None,
    };

    info.ok_or_else(|| match class.repr() {
        Ok(repr) => PyValueError::new_err(format!("Type '{repr}' isn't fully defined")),
        Err(err) => err,
    })
}

pub(crate) fn model_field_pairs<'py>(
    ty: &Bound<'py, PyAny>,
    class: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = ty.py();

    if class.is(ty) {
        let info = model_info(class)?;
        let model_fields = class.getattr(intern!(py, "__model_fields__"))?;
        let pairs = info
            .get()
            .fields
            .bind(py)
            .iter()
            .map(|name| {
                let name = name.cast_into::<PyString>()?;
                let field_info = model_fields.get_item(&name)?;
                let annotation = field_info.getattr(intern!(py, "annotation"))?;

                Ok(PyTuple::new(py, [name.into_any(), annotation])?.into_any())
            })
            .collect::<PyResult<Vec<_>>>()?;
        return Ok(PyList::new(py, pairs)?.into_any());
    }

    resolve_generic_fields(py)?.call1((ty,))
}

pub(crate) fn class_tag<'py>(class: &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyAny>>> {
    let info = struct_info(class)?;
    Ok(info
        .get()
        .tag
        .as_ref()
        .map(|tag| tag.bind(class.py()).clone()))
}

pub(crate) fn struct_field_pairs<'py>(
    ty: &Bound<'py, PyAny>,
    class: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = ty.py();
    let info = struct_info(class)?;
    if class.is(ty) {
        return info
            .get()
            .field_types(py, || struct_field_types(py)?.call1((class,)));
    }
    resolve_generic_fields(py)?.call1((ty,))
}

pub(crate) fn named_tuple_field_pairs<'py>(ty: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    resolve_namedtuple_fields(ty.py())?.call1((ty,))
}

pub(crate) fn parametrized_identity(
    class: &Bound<'_, PyAny>,
    ty: &Bound<'_, PyAny>,
) -> PyResult<String> {
    let mut identity = format!("{:p}[", class.as_ptr());
    let Some(args) = type_args(ty)? else {
        identity.push(']');
        return Ok(identity);
    };
    for (i, arg) in args.iter_borrowed().enumerate() {
        if i > 0 {
            identity.push(',');
        }
        let _ = write!(identity, "{}", arg.repr()?);
    }
    identity.push(']');
    Ok(identity)
}

pub(crate) fn check_instantiable_alias(ty: &Bound<'_, PyAny>) -> PyResult<bool> {
    let py = ty.py();
    Ok(ty.get_type().is(typing_generic_alias(py)?)
        && ty
            .getattr(intern!(py, "_inst"))
            .is_ok_and(|inst| inst.is_truthy().unwrap_or(false)))
}

pub(crate) fn has_generated_new(class: &Bound<'_, PyAny>) -> bool {
    let py = class.py();
    class
        .getattr(intern!(py, "__new__"))
        .and_then(|new| new.getattr(intern!(py, "__globals__")))
        .and_then(|globals| globals.get_item(intern!(py, "__name__")))
        .and_then(|module| module.extract::<String>())
        .is_ok_and(|module| module.starts_with(GENERATED_NAMEDTUPLE_PREFIX))
}
