#![allow(clippy::undocumented_unsafe_blocks)]

use pyo3::{
    Borrowed, Bound, PyAny, PyResult, ffi,
    prelude::{PyAnyMethods, PyTypeMethods},
    types::PyType,
};

use crate::common::structures::layout::ClassLayout;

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
