#![allow(clippy::undocumented_unsafe_blocks)]

use std::{ffi::c_ulong, ptr};

use pyo3::{
    Borrowed, Bound, PyAny, PyErr, PyResult, Python,
    exceptions::{PyAttributeError, PyTypeError},
    ffi, intern,
    prelude::{PyAnyMethods, PyStringMethods, PyTypeMethods},
    types::{PyString, PyTuple, PyTupleMethods, PyType},
};

use crate::common::structures::layout::{ClassLayout, own_class_layout};

fn slot_pointer(object: *mut ffi::PyObject, offset: isize) -> *mut *mut ffi::PyObject {
    object.cast::<u8>().wrapping_offset(offset).cast()
}

pub(crate) fn read_slot<'py>(
    object: &Bound<'py, PyAny>,
    offset: isize,
) -> Option<Bound<'py, PyAny>> {
    unsafe {
        let value = *slot_pointer(object.as_ptr(), offset);
        (!value.is_null()).then(|| Bound::from_borrowed_ptr(object.py(), value))
    }
}

pub(crate) fn borrow_slot<'a, 'py>(
    object: &'a Bound<'py, PyAny>,
    offset: isize,
) -> Option<Borrowed<'a, 'py, PyAny>> {
    unsafe {
        let value = *slot_pointer(object.as_ptr(), offset);
        Borrowed::from_ptr_or_opt(object.py(), value)
    }
}

pub(crate) fn write_slot(object: &Bound<'_, PyAny>, offset: isize, value: Bound<'_, PyAny>) {
    unsafe {
        let slot = slot_pointer(object.as_ptr(), offset);
        let previous = *slot;
        *slot = value.into_ptr();
        if !previous.is_null() {
            ffi::Py_DECREF(previous);
        }
    }
}

fn is_gc_type(ty: *mut ffi::PyTypeObject) -> bool {
    unsafe { ffi::PyType_IS_GC(ty) != 0 }
}

pub(crate) fn may_be_tracked(value: *mut ffi::PyObject) -> bool {
    unsafe {
        ffi::PyDict_Check(value) != 0
            || (is_gc_type(ffi::Py_TYPE(value)) && ffi::PyObject_GC_IsTracked(value) != 0)
    }
}

fn untrack_if_possible(object: &Bound<'_, PyAny>, layout: &ClassLayout) {
    let pointer = object.as_ptr();

    unsafe {
        if ffi::PyObject_GC_IsTracked(pointer) == 0 {
            return;
        }
    }

    let tracked = layout.offsets.iter().any(|&offset| {
        let value = unsafe { *slot_pointer(pointer, offset) };
        !value.is_null() && may_be_tracked(value)
    });

    if !tracked {
        unsafe { ffi::PyObject_GC_UnTrack(pointer.cast()) };
    }
}

pub(crate) fn untrack(object: &Bound<'_, PyAny>) {
    unsafe {
        let pointer = object.as_ptr();
        if ffi::PyObject_GC_IsTracked(pointer) != 0 {
            ffi::PyObject_GC_UnTrack(pointer.cast());
        }
    }
}

pub(crate) fn track_if_needed(object: *mut ffi::PyObject, value: *mut ffi::PyObject) {
    unsafe {
        if value.is_null()
            || !is_gc_type(ffi::Py_TYPE(object))
            || ffi::PyObject_GC_IsTracked(object) != 0
        {
            return;
        }

        if may_be_tracked(value) {
            ffi::PyObject_GC_Track(object.cast());
        }
    }
}

pub(crate) fn allocate<'py>(ty: &Bound<'py, PyType>) -> PyResult<Bound<'py, PyAny>> {
    let pointer = ty.as_type_ptr();

    unsafe {
        let alloc = (*pointer).tp_alloc.unwrap_or(ffi::PyType_GenericAlloc);

        Bound::from_owned_ptr_or_err(ty.py(), alloc(pointer, 0))
    }
}

pub(crate) fn finish<'py>(
    object: Bound<'py, PyAny>,
    layout: &ClassLayout,
    run_post_init: bool,
) -> PyResult<Bound<'py, PyAny>> {
    untrack_if_possible(&object, layout);

    if run_post_init && let Some(post_init) = &layout.post_init {
        post_init.bind(object.py()).call1((&object,))?;
    }

    Ok(object)
}

fn clear_member_slots(object: *mut ffi::PyObject) {
    unsafe {
        let ty = ffi::Py_TYPE(object);
        let mro = (*ty).tp_mro;

        if mro.is_null() {
            return;
        }

        for index in 0..ffi::PyTuple_GET_SIZE(mro) {
            let base = ffi::PyTuple_GET_ITEM(mro, index).cast::<ffi::PyTypeObject>();

            if ffi::PyType_HasFeature(base, ffi::Py_TPFLAGS_HEAPTYPE) == 0 {
                continue;
            }

            let count = ffi::Py_SIZE(base.cast());
            let metatype_size = (*ffi::Py_TYPE(base.cast())).tp_basicsize;
            let members = base
                .cast::<u8>()
                .offset(metatype_size)
                .cast::<ffi::PyMemberDef>();

            for member in 0..count {
                let member = &*members.offset(member);

                if member.type_code != ffi::Py_T_OBJECT_EX {
                    continue;
                }

                let slot = slot_pointer(object, member.offset);
                let value = *slot;

                if !value.is_null() {
                    *slot = std::ptr::null_mut();
                    ffi::Py_DECREF(value);
                }
            }
        }
    }
}

pub(crate) unsafe extern "C" fn nogc_dealloc(object: *mut ffi::PyObject) {
    unsafe {
        let ty = ffi::Py_TYPE(object);

        if (*ty).tp_finalize.is_some() && ffi::PyObject_CallFinalizerFromDealloc(object) < 0 {
            return;
        }

        clear_member_slots(object);

        if let Some(free) = (*ty).tp_free {
            free(object.cast());
        }

        if ffi::PyType_HasFeature(ty, ffi::Py_TPFLAGS_HEAPTYPE) != 0 {
            ffi::Py_DECREF(ty.cast());
        }
    }
}

fn find_layout_field(layout: &ClassLayout, name: &Bound<'_, PyAny>) -> PyResult<Option<usize>> {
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

fn check_abstract(ty: &Bound<'_, PyType>) -> PyResult<()> {
    let py = ty.py();
    let abstract_methods = ty.getattr(intern!(py, "__abstractmethods__"))?;

    let mut methods = abstract_methods
        .try_iter()?
        .map(|method| {
            let method = method?;
            let name = method.cast::<PyString>()?.to_str()?.to_owned();
            let repr = method.repr()?.to_str()?.to_owned();
            Ok((name, repr))
        })
        .collect::<PyResult<Vec<_>>>()?;

    if methods.is_empty() {
        return Ok(());
    }

    methods.sort_unstable_by(|a, b| a.0.cmp(&b.0));

    let suffix = if methods.len() == 1 { "" } else { "s" };
    let names = methods
        .into_iter()
        .map(|(_, repr)| repr)
        .collect::<Vec<_>>()
        .join(", ");

    Err(PyTypeError::new_err(format!(
        "Can't instantiate abstract class {} without an implementation for abstract method{suffix} {names}",
        ty.name()?
    )))
}

pub(crate) fn construct<'a, 'py: 'a>(
    ty: &Bound<'py, PyType>,
    positional: impl ExactSizeIterator<Item = Borrowed<'a, 'py, PyAny>>,
    keywords: impl Iterator<Item = (Borrowed<'a, 'py, PyAny>, Borrowed<'a, 'py, PyAny>)>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = ty.py();

    if unsafe { ffi::PyType_HasFeature(ty.as_type_ptr(), ffi::Py_TPFLAGS_IS_ABSTRACT) } != 0 {
        check_abstract(ty)?;
    }

    let class_layout = match own_class_layout(ty.as_any())? {
        Some(layout) => layout,
        None => {
            return Err(PyTypeError::new_err(format!(
                "Type `{}` isn't fully defined",
                ty.qualname()?
            )));
        }
    };

    let layout = class_layout.get();
    let given = positional.len();

    if given > layout.positional {
        return Err(PyTypeError::new_err("Extra positional arguments provided"));
    }

    let object = allocate(ty)?;

    for (index, value) in positional.enumerate() {
        write_slot(&object, layout.offsets[index], value.to_owned());
    }

    let mut next = given;
    for (name, value) in keywords {
        if layout
            .names
            .get(next)
            .is_some_and(|field| field.as_ptr() == name.as_ptr())
        {
            write_slot(&object, layout.offsets[next], value.to_owned());
            next += 1;
            continue;
        }
        let name = name.to_owned();
        let Some(index) = find_layout_field(layout, &name)? else {
            return Err(PyTypeError::new_err(format!(
                "Unexpected keyword argument '{name}'"
            )));
        };

        if index < given {
            return Err(PyTypeError::new_err(format!(
                "Argument '{name}' given by name and position"
            )));
        }

        write_slot(&object, layout.offsets[index], value.to_owned());
    }

    for index in next..layout.len() {
        if read_slot(&object, layout.offsets[index]).is_some() {
            continue;
        }

        let Some(default) = layout.produce_default(py, index)? else {
            return Err(PyTypeError::new_err(format!(
                "Missing required argument '{}'",
                layout.names[index].bind(py)
            )));
        };

        write_slot(&object, layout.offsets[index], default);
    }

    finish(object, layout, true)
}

fn raise(py: Python<'_>, err: PyErr) -> *mut ffi::PyObject {
    err.restore(py);
    std::ptr::null_mut()
}

pub(crate) unsafe extern "C" fn record_vectorcall(
    callable: *mut ffi::PyObject,
    args: *const *mut ffi::PyObject,
    nargsf: usize,
    kwnames: *mut ffi::PyObject,
) -> *mut ffi::PyObject {
    unsafe {
        let py = Python::assume_attached();
        let ty = Borrowed::from_ptr(py, callable).cast_unchecked::<PyType>();

        let nargs = ffi::PyVectorcall_NARGS(nargsf) as usize;
        let keyword_count = if kwnames.is_null() {
            0
        } else {
            ffi::PyTuple_GET_SIZE(kwnames) as usize
        };

        let values = if args.is_null() {
            &[]
        } else {
            std::slice::from_raw_parts(args, nargs + keyword_count)
        };

        let positional = values[..nargs]
            .iter()
            .map(|&value| Borrowed::from_ptr(py, value));

        let keywords = (0..keyword_count).map(|index| {
            (
                Borrowed::from_ptr(py, ffi::PyTuple_GET_ITEM(kwnames, index as ffi::Py_ssize_t)),
                Borrowed::from_ptr(py, values[nargs + index]),
            )
        });

        match construct(&ty.to_owned(), positional, keywords) {
            Ok(object) => object.into_ptr(),
            Err(err) => raise(py, err),
        }
    }
}

pub(crate) unsafe extern "C" fn record_new(
    subtype: *mut ffi::PyTypeObject,
    args: *mut ffi::PyObject,
    kwargs: *mut ffi::PyObject,
) -> *mut ffi::PyObject {
    unsafe {
        let py = Python::assume_attached();

        let ty = Borrowed::from_ptr(py, subtype.cast::<ffi::PyObject>()).cast_unchecked::<PyType>();

        let args = Borrowed::from_ptr(py, args).cast_unchecked::<PyTuple>();

        let mut keywords = Vec::new();

        if !kwargs.is_null() {
            let mut position: ffi::Py_ssize_t = 0;
            let mut key = std::ptr::null_mut();
            let mut value = std::ptr::null_mut();

            while ffi::PyDict_Next(kwargs, &raw mut position, &raw mut key, &raw mut value) != 0 {
                keywords.push((Borrowed::from_ptr(py, key), Borrowed::from_ptr(py, value)));
            }
        }

        match construct(&ty.to_owned(), args.iter_borrowed(), keywords.into_iter()) {
            Ok(object) => object.into_ptr(),
            Err(err) => raise(py, err),
        }
    }
}

unsafe extern "C" fn frozen_setattro(
    object: *mut ffi::PyObject,
    _name: *mut ffi::PyObject,
    _value: *mut ffi::PyObject,
) -> std::ffi::c_int {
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

pub(crate) fn finalize_record_type(cls: &Bound<'_, PyType>, gc: bool, frozen: bool) {
    let pointer = cls.as_type_ptr();

    unsafe {
        (*pointer).tp_vectorcall = Some(record_vectorcall);

        if let (Some(current), Some(base)) = ((*pointer).tp_new, ffi::PyBaseObject_Type.tp_new)
            && ptr::fn_addr_eq(current, base)
        {
            (*pointer).tp_new = Some(record_new);
        }

        if !gc {
            let flags = (&raw mut (*pointer).tp_flags).cast::<c_ulong>();
            *flags &= !ffi::Py_TPFLAGS_HAVE_GC;

            (*pointer).tp_dealloc = Some(nogc_dealloc);
            (*pointer).tp_free = Some(ffi::PyObject_Free);
        }

        if frozen {
            (*pointer).tp_setattro = Some(frozen_setattro);
        }

        ffi::PyType_Modified(pointer);
    }
}
