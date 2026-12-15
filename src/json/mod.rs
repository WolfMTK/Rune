#[cfg(target_arch = "x86_64")]
pub(crate) mod decimal;
use crate::common::macros::format_bindings;

mod formatting;
pub(crate) mod helpers;
mod reader;
mod structures;
pub(crate) mod utf8;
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

use pyo3::{exceptions::PyUnicodeDecodeError, types::PyString};

fn json_string<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyString>> {
    if data.is_ascii() {
        let text = unsafe { std::str::from_utf8_unchecked(data) };
        return crate::common::structures::values::string_from_parts(py, text, true);
    }
    PyString::from_bytes(py, data).map_err(|error| {
        if error.is_instance_of::<PyUnicodeDecodeError>(py) {
            PyValueError::new_err("invalid UTF-8")
        } else {
            error
        }
    })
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
