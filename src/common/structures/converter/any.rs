use pyo3::{
    Bound, Py, PyResult, Python,
    prelude::{PyAnyMethods, PyBytesMethods},
    types::{
        PyBool, PyBytes, PyDict, PyDictMethods, PyInt, PyList, PyListMethods, PyMemoryView,
        PySlice, PyTuple,
    },
};

use crate::{
    common::{
        reader::{Reader, kind},
        structures::{
            converter::{collections::ListBuilder, decode::Converter},
            enums::{Scalar, Value},
            errors::{Fail, number_out_of_range},
            temporal::datetime_from_timestamp,
            values::{string_from_parts, string_from_read_text},
        },
        types::Decoded,
    },
    constants::TIMESTAMP_EXT_CODE,
    msgpack::ext::Ext,
};

struct ObjectSpan {
    start: usize,
    end: usize,
    depth: usize,
    copy_kind: CopyKind,
    value: Py<pyo3::PyAny>,
}

enum CopyKind {
    Unknown,
    Flat,
    EmptyList(Py<pyo3::PyAny>),
    Nested,
    RebuildKeys,
}

impl ObjectSpan {
    fn duplicate<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, pyo3::PyAny>> {
        let value = self.value.bind(py);
        let dict = value.cast_exact::<PyDict>()?;
        if matches!(self.copy_kind, CopyKind::Unknown) {
            self.copy_kind = CopyKind::Flat;
            for (key, child) in dict.iter() {
                if let Ok(list) = child.cast_exact::<PyList>() {
                    if list.is_empty() && matches!(self.copy_kind, CopyKind::Flat) {
                        self.copy_kind = CopyKind::EmptyList(key.unbind());
                        continue;
                    }
                } else if !child.is_exact_instance_of::<PyDict>() {
                    continue;
                }
                self.copy_kind = CopyKind::Nested;
                break;
            }
        }
        match &self.copy_kind {
            CopyKind::Flat => Ok(dict.copy()?.into_any()),
            CopyKind::EmptyList(key) => {
                let copy = dict.copy()?;
                copy.set_item(key.bind(py), PyList::empty(py))?;
                Ok(copy.into_any())
            }
            CopyKind::RebuildKeys => copy_json::<true>(value),
            _ => copy_json::<false>(value),
        }
    }
}

fn copy_json<'py, const REBUILD_KEYS: bool>(
    value: &Bound<'py, pyo3::PyAny>,
) -> PyResult<Bound<'py, pyo3::PyAny>> {
    if let Ok(dict) = value.cast_exact::<PyDict>() {
        if REBUILD_KEYS {
            let copy = super::collections::json_dict(value.py(), dict.len())?;
            for (key, child) in dict.iter() {
                let text = crate::common::structures::values::py_string_value(
                    key.cast::<pyo3::types::PyString>()?,
                )?;
                let key = if text.len() > crate::constants::MAX_CACHED_KEY_LEN || !text.is_ascii() {
                    pyo3::types::PyString::new(value.py(), text).into_any()
                } else {
                    key
                };
                if child.is_exact_instance_of::<PyDict>() || child.is_exact_instance_of::<PyList>()
                {
                    copy.set_item(key, copy_json::<true>(&child)?)?;
                } else {
                    copy.set_item(key, child)?;
                }
            }
            return Ok(copy.into_any());
        }
        let copy = dict.copy()?;
        for (key, child) in dict.iter() {
            if child.is_exact_instance_of::<PyDict>() || child.is_exact_instance_of::<PyList>() {
                copy.set_item(key, copy_json::<REBUILD_KEYS>(&child)?)?;
            }
        }
        Ok(copy.into_any())
    } else if let Ok(list) = value.cast_exact::<PyList>() {
        let copy = ListBuilder::new(value.py(), list.len())?;
        for child in list.iter() {
            copy.push(copy_json::<REBUILD_KEYS>(&child)?)?;
        }
        Ok(copy.finish())
    } else {
        Ok(value.clone())
    }
}

struct StringSpan {
    start: usize,
    end: usize,
    value: Py<pyo3::types::PyString>,
}

thread_local! {
    static OBJECTS: std::cell::Cell<Vec<Option<ObjectSpan>>> = const { std::cell::Cell::new(Vec::new()) };
    static STRINGS: std::cell::Cell<Vec<Option<StringSpan>>> = const { std::cell::Cell::new(Vec::new()) };
}

#[derive(Default)]
pub(super) struct SpanTables {
    objects: Vec<Option<ObjectSpan>>,
    strings: Vec<Option<StringSpan>>,
}

impl Drop for SpanTables {
    fn drop(&mut self) {
        if !self.objects.is_empty() {
            self.objects.clear();
            let _ = OBJECTS.try_with(|pool| pool.set(std::mem::take(&mut self.objects)));
        }
        if !self.strings.is_empty() {
            self.strings.clear();
            let _ = STRINGS.try_with(|pool| pool.set(std::mem::take(&mut self.strings)));
        }
    }
}

impl<'p, 'py, 'a, W: Reader<'a>> Converter<'p, 'py, W> {
    #[inline(always)]
    pub(crate) fn decode_any(&mut self) -> Decoded<'py> {
        if self.float_hook.is_some() && self.wire.peek_kind()? == kind::FLOAT {
            return self.decode_hooked_float();
        }
        let py = self.py;
        if !W::BINARY {
            match self.wire.rest() {
                [b'[', b']', ..] => {
                    self.wire.position += 1;
                    self.wire.enter()?;
                    self.wire.leave();
                    self.wire.position += 1;
                    return Ok(PyList::empty(py).into_any());
                }
                [b'{', ..] => {
                    self.wire.position += 1;
                    return self.decode_untyped_map(None);
                }
                [b'[', ..] => {
                    self.wire.position += 1;
                    return self.decode_untyped_array(None);
                }
                [b'"', ..] => {
                    if let Some((value, ascii)) = self.wire.plain_string() {
                        self.wire.position += value.len() + 2;
                        return Ok(string_from_parts(py, value, ascii)?.into_any());
                    }
                    if self.wire.bytes.len() >= 16384
                        && (self.string_misses < 48 || self.wire.bytes.len() >= 131072)
                    {
                        return self.decode_json_string();
                    }
                    return Ok(string_from_read_text(py, &self.wire.read_string()?)?.into_any());
                }
                [b'n', b'u', b'l', b'l', ..] => {
                    self.wire.position += 4;
                    return Ok(py.None().into_bound(py));
                }
                [b't', b'r', b'u', b'e', ..] => {
                    self.wire.position += 4;
                    return Ok(PyBool::new(py, true).to_owned().into_any());
                }
                [b'f', b'a', b'l', b's', b'e', ..] => {
                    self.wire.position += 5;
                    return Ok(PyBool::new(py, false).to_owned().into_any());
                }
                #[cfg(target_arch = "x86_64")]
                [b'0'..=b'9', ..] if self.float_hook.is_none() => {
                    if let Some((size, n)) = crate::json::decimal::short_integer(self.wire.rest()) {
                        self.wire.position += size;
                        return Ok(PyInt::new(py, n).into_any());
                    }
                }
                _ => {}
            }
        }
        match self.wire.read_value() {
            Ok(Value::Scalar(Scalar::Int(value))) => Ok(PyInt::new(py, value).into_any()),
            Ok(Value::Scalar(Scalar::Str(value))) => {
                Ok(string_from_read_text(py, &value)?.into_any())
            }
            Ok(Value::Scalar(Scalar::Float(value))) if value.is_infinite() && !W::BINARY => {
                Err(number_out_of_range())
            }
            Ok(Value::Scalar(Scalar::Ext { code, data })) => self.decode_untyped_ext(code, data),
            Ok(Value::Scalar(scalar)) => Ok(scalar.to_py_checked(py)?),
            Ok(Value::Array(len)) => self.decode_untyped_array(len),
            Ok(Value::Map(len)) => self.decode_untyped_map(len),
            Err(err) => Err(err.into()),
        }
    }

    #[inline(never)]
    fn decode_json_string(&mut self) -> Decoded<'py> {
        let start = self.wire.position;
        let bytes = self.wire.rest();
        if let Some(head) = bytes[1..].first_chunk::<16>() {
            let word = u128::from_le_bytes(*head);
            let hash = (word as u64 ^ (word >> 64) as u64).wrapping_mul(0x9e3779b97f4a7c15);
            if self.spans.strings.is_empty() {
                let count = if self.wire.bytes.len() < 131072 {
                    128
                } else {
                    1024
                };
                self.spans.strings = STRINGS.take();
                self.spans.strings.resize_with(count, || None);
            }
            let slot = (hash >> 54) as usize & (self.spans.strings.len() - 1);
            if let Some(span) = &self.spans.strings[slot]
                && bytes.starts_with(&self.wire.bytes[span.start..span.end])
            {
                self.wire.position += span.end - span.start;
                self.string_misses = 0;
                return Ok(span.value.bind(self.py).clone().into_any());
            }
            self.string_misses = self.string_misses.saturating_add(1);
            let text = self.wire.read_string()?;
            let value = string_from_read_text(self.py, &text)?;
            if self.wire.position - start >= 18 {
                self.spans.strings[slot] = Some(StringSpan {
                    start,
                    end: self.wire.position,
                    value: value.clone().unbind(),
                });
            }
            return Ok(value.into_any());
        }
        Ok(string_from_read_text(self.py, &self.wire.read_string()?)?.into_any())
    }

    fn owner_memoryview(&mut self) -> PyResult<&Bound<'py, PyMemoryView>> {
        if self.owner_view.is_none() {
            let view = {
                let owner = self.owner.as_ref().expect("owner is missing");
                PyMemoryView::from(owner.as_any())?
            };
            self.owner_view = Some(view);
        }
        Ok(self.owner_view.as_ref().expect("owner view is missing"))
    }

    #[inline(never)]
    fn decode_untyped_ext(&mut self, code: i8, data: &[u8]) -> Decoded<'py> {
        let py = self.py;
        if code == TIMESTAMP_EXT_CODE {
            return datetime_from_timestamp(py, data);
        }
        if self.ext_hook.is_none() {
            return Ok(Ext::create(py, code, data)?);
        }
        let view = match &self.owner {
            Some(owner) => {
                let start = data.as_ptr() as usize - owner.as_bytes().as_ptr() as usize;
                let slice = PySlice::new(py, start as isize, (start + data.len()) as isize, 1);
                self.owner_memoryview()?.get_item(slice)?
            }
            None => PyMemoryView::from(PyBytes::new(py, data).as_any())?.into_any(),
        };
        let hook = self.ext_hook.as_ref().expect("ext hook is missing");
        Ok(hook.call1((code, view))?)
    }

    #[inline(never)]
    fn decode_hooked_float(&mut self) -> Decoded<'py> {
        let Some(text) = self.wire.read_number_text()? else {
            unreachable!("kind is checked as float above")
        };
        let Some(hook) = self.float_hook.as_ref() else {
            unreachable!("float hook is checked above")
        };
        hook.call1((text,))
            .map_err(|err| Fail::from_hook(self.py, err))
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "ssse3")]
    fn number_pair(&mut self) -> PyResult<Option<Bound<'py, pyo3::PyAny>>> {
        use crate::json::decimal::decimal;
        use pyo3::types::PyFloat;
        let bytes = self.wire.rest();
        let Some((first, x)) = decimal(&bytes[1..]) else {
            return Ok(None);
        };
        if bytes.get(first + 1) != Some(&b',') {
            return Ok(None);
        }
        let next = first + 2 + usize::from(bytes.get(first + 2) == Some(&b' '));
        let tail = &bytes[next..];
        let (end, y) = if let Some((n, y)) = decimal(tail) {
            if tail.get(n) != Some(&b']') {
                return Ok(None);
            }
            (next + n, PyFloat::new(self.py, y).into_any())
        } else if let Some((n, y)) = crate::json::decimal::short_integer(tail) {
            if tail.get(n) != Some(&b']') {
                return Ok(None);
            }
            (next + n, PyInt::new(self.py, y).into_any())
        } else {
            return Ok(None);
        };
        self.wire.enter().map_err(pyo3::PyErr::from)?;
        self.wire.position += end + 1;
        self.wire.leave();
        let pair = PyList::new(self.py, [PyFloat::new(self.py, x).into_any(), y])?;
        Ok(Some(pair.into_any()))
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "ssse3")]
    fn number_run(&mut self, list: &ListBuilder<'py>) -> PyResult<usize> {
        use crate::json::decimal::{decimal, short_integer};
        use pyo3::types::PyFloat;
        let mut count = 0;
        let mut offset = 0;
        loop {
            let bytes = &self.wire.rest()[offset..];
            let size = if matches!(
                bytes,
                [b'1'..=b'9', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9', b',', ..]
            ) {
                let a = u32::from_le_bytes(*bytes.first_chunk().unwrap()) & 0x0f0f0f0f;
                let pairs = (a.wrapping_mul(2561) >> 8) & 0x00ff00ff;
                let n = pairs.wrapping_mul(6553601) >> 16;
                list.push(PyInt::new(self.py, n).into_any())?;
                4
            } else if let Some((size, value)) = decimal(bytes) {
                list.push(PyFloat::new(self.py, value).into_any())?;
                size
            } else if let Some((size, value)) = short_integer(bytes) {
                list.push(PyInt::new(self.py, value).into_any())?;
                size
            } else {
                break;
            };
            count += 1;
            self.wire.position += offset + size;
            offset = match self.wire.rest() {
                [b',', b' ', b'\n', rest @ ..] | [b',', b'\n', b' ', rest @ ..] => {
                    3 + rest
                        .first_chunk::<16>()
                        .map(crate::json::helpers::leading_spaces)
                        .unwrap_or(0)
                }
                [b',', b' ', ..] => 2,
                [b',', ..] => 1,
                _ => break,
            };
        }
        Ok(count)
    }

    fn decode_untyped_array(&mut self, len: Option<usize>) -> Decoded<'py> {
        self.wire.enter()?;
        if !self.in_key {
            if !W::BINARY {
                self.wire.skip_leading_whitespace();
            }
            let numeric = !W::BINARY
                && self.float_hook.is_none()
                && matches!(self.wire.peek(), Some(b'-' | b'0'..=b'9'));
            let list = ListBuilder::new(self.py, len.unwrap_or(if numeric { 2 } else { 0 }))?;
            let mut index = 0;
            while self.wire.has_next_item(len, index)? {
                if !W::BINARY && self.wire.peek() == Some(b'{') {
                    self.wire.position += 1;
                    list.push(self.decode_untyped_map(None)?)?;
                    index += 1;
                    continue;
                }
                #[cfg(target_arch = "x86_64")]
                if !W::BINARY && self.float_hook.is_none() && is_x86_feature_detected!("ssse3") {
                    match self.wire.peek() {
                        Some(b'[') => {
                            if let Some(pair) = unsafe { self.number_pair()? } {
                                list.push(pair)?;
                                index += 1;
                                continue;
                            }
                        }
                        Some(b'-' | b'0'..=b'9') => {
                            let n = unsafe { self.number_run(&list)? };
                            if n != 0 {
                                index += n;
                                continue;
                            }
                        }
                        _ => {}
                    }
                }
                list.push(self.decode_any()?)?;
                index += 1;
            }
            self.wire.leave();
            return Ok(list.finish());
        }
        let start = self.items.len();
        if let Some(len) = len {
            self.items.reserve(len);
        }
        self.each_item(len, 0, |this, _| {
            let item = this.decode_any()?;
            this.items.push(item);
            Ok(())
        })?;
        self.wire.leave();
        Ok(PyTuple::new(self.py, self.items.drain(start..))?.into_any())
    }

    fn decode_untyped_map(&mut self, len: Option<usize>) -> Decoded<'py> {
        self.wire.enter()?;
        if !W::BINARY
            && (self.object_misses < 64 || self.wire.bytes.len() >= 131072)
            && self.wire.bytes.len() >= 4096
            && (self.wire.bytes.len() >= 131072 || self.wire.depth >= 3)
            && self.float_hook.is_none()
            && self.hook.is_none()
            && !self.plan.root_calls_user_code()
            && let Some(head) = self.wire.rest().first_chunk::<128>()
        {
            let start = self.wire.position;
            let depth = self.wire.depth;
            let hash = u64::from_le_bytes(*head[16..].first_chunk().unwrap())
                ^ u64::from_le_bytes(*head[40..].first_chunk().unwrap()).rotate_left(13)
                ^ u64::from_le_bytes(*head[80..].first_chunk().unwrap()).rotate_left(29);
            if self.spans.objects.is_empty() {
                let slots = (self.wire.bytes.len() / 512)
                    .clamp(32, 256)
                    .next_power_of_two();
                self.spans.objects = OBJECTS.take();
                self.spans.objects.resize_with(slots, || None);
            }
            let slot = (hash.wrapping_mul(0x9e3779b97f4a7c15) >> 56) as usize
                & (self.spans.objects.len() - 1);
            if let Some(span) = &mut self.spans.objects[slot]
                && span.depth == depth
                && self
                    .wire
                    .rest()
                    .starts_with(&self.wire.bytes[span.start..span.end])
            {
                self.wire.position += span.end - span.start;
                self.wire.leave();
                self.object_misses = 0;
                if matches!(span.copy_kind, CopyKind::RebuildKeys) {
                    self.keys.mark_uncached();
                }
                return Ok(span.duplicate(self.py)?);
            }
            self.object_misses = self.object_misses.saturating_add(1);
            let before = self.keys.uncached_keys();
            let value = self.decode_entries(len, None, None)?;
            if self.wire.position - start
                >= if self.wire.bytes.len() >= 131072 {
                    96
                } else {
                    384
                }
            {
                self.spans.objects[slot] = Some(ObjectSpan {
                    copy_kind: if self.keys.uncached_keys() == before {
                        CopyKind::Unknown
                    } else {
                        CopyKind::RebuildKeys
                    },
                    start,
                    end: self.wire.position,
                    depth,
                    value: value.clone().unbind(),
                });
            }
            return Ok(value);
        }
        self.decode_entries(len, None, None)
    }
}
