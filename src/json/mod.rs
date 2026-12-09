use crate::common::macros::format_bindings;

mod formatting;
mod helpers;
mod reader;
mod structures;
mod writer;

pub(crate) use formatting::format;

format_bindings!(
    "rune.json",
    Json,
    structures::JsonWriter,
    structures::Parser,
    decode_hooks: [],
    decode_signature: "(buf, *, type=..., dec_hook=None, strict=True)",
    decoder_hooks: [float_hook],
);

use pyo3::{PyErr, ffi, types::PyString};

#[allow(clippy::undocumented_unsafe_blocks)]
fn json_string<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyString>> {
    if data.is_ascii() {
        let string = unsafe {
            let ptr = ffi::PyUnicode_New(data.len() as ffi::Py_ssize_t, 127);
            if ptr.is_null() {
                return Err(PyErr::fetch(py));
            }
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                ffi::PyUnicode_DATA(ptr).cast(),
                data.len(),
            );
            Bound::from_owned_ptr(py, ptr)
        };
        Ok(unsafe { string.cast_into_unchecked::<PyString>() })
    } else {
        let text = std::str::from_utf8(data)
            .map_err(|_| pyo3::exceptions::PyValueError::new_err("invalid UTF-8"))?;
        Ok(PyString::new(py, text))
    }
}

#[pymethods]
impl Encoder {
    fn encode_str<'py>(
        &self,
        py: Python<'py>,
        obj: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyString>> {
        let (result, encoded) = encode_partial_cached::<structures::JsonWriter>(
            py,
            obj,
            &self.hook,
            &self.decimal_format,
            self.order,
            self.uuid_format,
            &self.layouts,
        );
        let string = result.and_then(|()| json_string(py, &encoded));
        <structures::JsonWriter as Writer>::recycle_output(encoded);
        string
    }
}
