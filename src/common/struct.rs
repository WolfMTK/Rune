#![allow(clippy::undocumented_unsafe_blocks)]

use std::{
    ffi::{c_int, c_ulong, c_void},
    ptr,
};

use pyo3::{
    Borrowed, Bound, Py, PyAny, PyErr, PyResult, PyTraverseError, PyVisit, Python,
    exceptions::{PyAttributeError, PyTypeError},
    ffi, intern,
    prelude::{PyAnyMethods, PyDictMethods, PyTypeMethods, pyclass, pyfunction, pymethods},
    types::{PyDict, PyString, PyTuple, PyType},
};

use crate::{
    common::{
        runtime::{
            allocate, finish, read_slot, record_new as struct_new,
            record_vectorcall as struct_vectorcall, track_if_needed, write_slot,
        },
        structures::layout::{ClassLayout, finalize_class_layout, own_class_layout},
    },
    constants::STRUCT_INFO_ATTRIBUTE as INFO_ATTRIBUTE,
};

#[pyclass(frozen, module = "rune.rune", name = "_StructInfo")]
pub(crate) struct StructInfo {
    #[pyo3(get)]
    fields: Py<PyTuple>,
    #[pyo3(get)]
    encode_fields: Py<PyTuple>,
    #[pyo3(get)]
    defaults: Py<PyTuple>,
    #[pyo3(get)]
    config: Py<PyAny>,
    pub(crate) layout: Py<ClassLayout>,
    pub(crate) tag: Option<Py<PyAny>>,
    pub(crate) tag_field: Option<Py<PyString>>,
    pub(crate) array_like: bool,
    pub(crate) omit_defaults: bool,
    pub(crate) forbid_unknown_fields: bool,
}

#[pymethods]
impl StructInfo {
    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        visit.call(&self.fields)?;
        visit.call(&self.encode_fields)?;
        visit.call(&self.defaults)?;
        visit.call(&self.config)?;
        visit.call(&self.layout)?;
        visit.call(&self.tag)?;
        Ok(())
    }
}

impl StructInfo {
    pub(crate) fn len(&self) -> usize {
        self.layout.get().len()
    }

    pub(crate) fn field_types<'py>(
        &self,
        py: Python<'py>,
        resolve: impl FnOnce() -> PyResult<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.layout.get().field_types(py, resolve)
    }
}

pub(crate) fn own_info<'py>(ty: &Bound<'py, PyType>) -> PyResult<Option<Bound<'py, StructInfo>>> {
    let py = ty.py();
    let Some(info) = ty.getattr_opt(intern!(py, INFO_ATTRIBUTE))? else {
        return Ok(None);
    };
    let Ok(info) = info.cast_into::<StructInfo>() else {
        return Ok(None);
    };
    Ok((info.get().layout.get().owner == ty.as_ptr() as usize).then_some(info))
}

fn unset_field(name: &Bound<'_, PyString>) -> PyErr {
    match name.repr() {
        Ok(repr) => PyAttributeError::new_err(format!("Struct field {repr} is unset")),
        Err(err) => err,
    }
}

pub(crate) fn field_value<'py>(
    object: &Bound<'py, PyAny>,
    info: &StructInfo,
    index: usize,
) -> PyResult<Bound<'py, PyAny>> {
    let layout = info.layout.get();
    read_slot(object, layout.offsets[index])
        .ok_or_else(|| unset_field(layout.names[index].bind(object.py())))
}

fn find_field(info: &StructInfo, name: &Bound<'_, PyAny>) -> PyResult<Option<usize>> {
    let layout = info.layout.get();

    if let Some(index) = layout
        .names
        .iter()
        .position(|field| field.as_ptr() == name.as_ptr())
    {
        return Ok(Some(index));
    }

    for (index, field) in layout.names.iter().enumerate() {
        if field.bind(name.py()).as_any().eq(name)? {
            return Ok(Some(index));
        }
    }

    Ok(None)
}

unsafe extern "C" fn struct_setattro(
    object: *mut ffi::PyObject,
    name: *mut ffi::PyObject,
    value: *mut ffi::PyObject,
) -> c_int {
    unsafe {
        let status = ffi::PyObject_GenericSetAttr(object, name, value);
        if status == 0 {
            track_if_needed(object, value);
        }
        status
    }
}

unsafe extern "C" fn frozen_setattro(
    object: *mut ffi::PyObject,
    _name: *mut ffi::PyObject,
    _value: *mut ffi::PyObject,
) -> c_int {
    unsafe {
        let py = Python::assume_attached();
        let ty = Borrowed::from_ptr(py, object).get_type();
        let name = ty
            .name()
            .map_or_else(|_| "?".to_owned(), |name| name.to_string());
        PyAttributeError::new_err(format!("immutable type: '{name}'")).restore(py);
        -1
    }
}

pub(crate) fn mixin_type(py: Python<'_>) -> PyResult<Bound<'_, PyType>> {
    let mut slots = [
        ffi::PyType_Slot {
            slot: ffi::Py_tp_new,
            pfunc: struct_new as *mut c_void,
        },
        ffi::PyType_Slot {
            slot: ffi::Py_tp_setattro,
            pfunc: struct_setattro as *mut c_void,
        },
        ffi::PyType_Slot {
            slot: 0,
            pfunc: ptr::null_mut(),
        },
    ];
    let mut spec = ffi::PyType_Spec {
        name: c"rune._StructMixin".as_ptr(),
        basicsize: 0,
        itemsize: 0,
        flags: (ffi::Py_TPFLAGS_DEFAULT | ffi::Py_TPFLAGS_BASETYPE) as std::ffi::c_uint,
        slots: slots.as_mut_ptr(),
    };
    unsafe {
        Ok(
            Bound::from_owned_ptr_or_err(py, ffi::PyType_FromSpec(&raw mut spec))?
                .cast_into_unchecked::<PyType>(),
        )
    }
}

fn flag(config: &Bound<'_, PyAny>, name: &Bound<'_, PyString>) -> PyResult<bool> {
    config.getattr(name)?.is_truthy()
}

#[pyfunction]
pub(crate) fn _struct_finalize<'py>(
    cls: &Bound<'py, PyType>,
    fields: &Bound<'py, PyTuple>,
    encode_fields: &Bound<'py, PyTuple>,
    defaults: &Bound<'py, PyTuple>,
    keyword_only: usize,
    config: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let py = cls.py();
    let layout = finalize_class_layout(cls, fields, encode_fields, defaults, keyword_only)?;
    let tag_field = config.getattr(intern!(py, "tag_field"))?;
    let info = StructInfo {
        fields: fields.clone().unbind(),
        encode_fields: encode_fields.clone().unbind(),
        defaults: defaults.clone().unbind(),
        config: config.clone().unbind(),
        layout: layout.unbind(),
        tag: (!tag_field.is_none())
            .then(|| config.getattr(intern!(py, "tag")))
            .transpose()?
            .map(Bound::unbind),
        tag_field: (!tag_field.is_none())
            .then(|| tag_field.cast_into::<PyString>())
            .transpose()?
            .map(Bound::unbind),
        array_like: flag(config, intern!(py, "array_like"))?,
        omit_defaults: flag(config, intern!(py, "omit_defaults"))?,
        forbid_unknown_fields: flag(config, intern!(py, "forbid_unknown_fields"))?,
    };
    cls.setattr(intern!(py, INFO_ATTRIBUTE), Bound::new(py, info)?)?;
    finalize_runtime_type(cls, config)?;
    Ok(())
}

fn info_of<'py>(object: &Bound<'py, PyAny>) -> PyResult<Bound<'py, StructInfo>> {
    match own_info(&object.get_type())? {
        Some(info) => Ok(info),
        None => Err(PyTypeError::new_err("`struct` must be a `rune.Struct`")),
    }
}

#[pyfunction]
pub(crate) fn _struct_values<'py>(object: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyTuple>> {
    let info = info_of(object)?;
    let info = info.get();
    let values = (0..info.len())
        .map(|index| field_value(object, info, index))
        .collect::<PyResult<Vec<_>>>()?;
    PyTuple::new(object.py(), values)
}

#[pyfunction]
pub(crate) fn _struct_copy<'py>(object: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let info = info_of(object)?;
    let info = info.get();
    let layout = info.layout.get();
    let copy = allocate(&object.get_type())?;

    for index in 0..info.len() {
        write_slot(
            &copy,
            layout.offsets[index],
            field_value(object, info, index)?,
        );
    }

    finish(copy, info.layout.get(), false)
}

#[pyfunction]
#[pyo3(signature = (object, changes))]
pub(crate) fn _struct_replace<'py>(
    object: &Bound<'py, PyAny>,
    changes: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = object.py();
    let info = info_of(object)?;
    let info = info.get();
    let layout = info.layout.get();
    let ty = object.get_type();
    let mut remaining = changes.len();
    let copy = allocate(&ty)?;
    for index in 0..info.len() {
        let name = layout.names[index].bind(py);
        let value = match changes.get_item(name)? {
            Some(value) => {
                remaining -= 1;
                value
            }
            None => field_value(object, info, index)?,
        };
        write_slot(&copy, layout.offsets[index], value);
    }
    if remaining > 0 {
        for name in changes.keys() {
            if find_field(info, &name)?.is_none() {
                return Err(PyTypeError::new_err(format!(
                    "`{}` has no field {}",
                    ty.name()?,
                    name.repr()?
                )));
            }
        }
    }
    finish(copy, info.layout.get(), true)
}

#[pyfunction]
#[pyo3(signature = (object, name, value, /), text_signature = "(struct, name, value, /)")]
pub(crate) fn force_setattr(
    object: &Bound<'_, PyAny>,
    name: &Bound<'_, PyString>,
    value: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let ty = object.get_type();

    if own_class_layout(ty.as_any())?.is_none() {
        return Err(PyTypeError::new_err(
            "object must be an instance of a Rune record type",
        ));
    }

    let status =
        unsafe { ffi::PyObject_GenericSetAttr(object.as_ptr(), name.as_ptr(), value.as_ptr()) };

    if status < 0 {
        return Err(PyErr::fetch(object.py()));
    }

    track_if_needed(object.as_ptr(), value.as_ptr());
    Ok(())
}

fn finalize_runtime_type(cls: &Bound<'_, PyType>, config: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = cls.py();
    let gc = flag(config, intern!(py, "gc"))?;
    let frozen = flag(config, intern!(py, "frozen"))?;
    let pointer = cls.as_type_ptr();

    unsafe {
        (*pointer).tp_vectorcall = Some(struct_vectorcall);

        if let (Some(current), Some(base)) = ((*pointer).tp_new, ffi::PyBaseObject_Type.tp_new)
            && ptr::fn_addr_eq(current, base)
        {
            (*pointer).tp_new = Some(struct_new);
        }

        if !gc {
            let flags = (&raw mut (*pointer).tp_flags).cast::<c_ulong>();
            *flags &= !ffi::Py_TPFLAGS_HAVE_GC;

            (*pointer).tp_dealloc = Some(crate::common::runtime::nogc_dealloc);
            (*pointer).tp_free = Some(ffi::PyObject_Free);
        }

        if frozen {
            (*pointer).tp_setattro = Some(frozen_setattro);
        }

        ffi::PyType_Modified(pointer);
    }

    Ok(())
}

#[pyfunction]
pub(crate) fn _model_finalize<'py>(
    cls: &Bound<'py, PyType>,
    fields: &Bound<'py, PyTuple>,
    encode_fields: &Bound<'py, PyTuple>,
    defaults: &Bound<'py, PyTuple>,
    keyword_only: usize,
    config: &Bound<'py, PyAny>,
) -> PyResult<()> {
    finalize_class_layout(cls, fields, encode_fields, defaults, keyword_only)?;
    finalize_runtime_type(cls, config)?;
    Ok(())
}
