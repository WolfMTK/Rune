use std::{cell::Cell, hash::Hasher};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use pyo3::{
    Bound, Py, PyAny, PyResult, Python,
    exceptions::PyValueError,
    intern,
    prelude::PyAnyMethods,
    types::{PyDict, PyDictMethods, PyString},
};
use uuid::Uuid;

use crate::{
    common::{
        lax,
        naming::invalid_enum_value,
        py_typing::uuid,
        reader::{Reader, Text, kind},
        structures::{
            converter::decode::Converter,
            enums::{BytesType, Primitive, Scalar, Shape},
            errors::Fail,
            plan::{EnumPlan, LiteralPlan, UnionPlan, short_str_eq},
            temporal::{date_from_text, datetime_from_text, time_from_text, timedelta_from_text},
            values::{
                decimal_from_text, decode_base64_bytes, py_string_value, string_from_read_text,
                string_from_text,
            },
        },
        types::{NodeId, Outcome},
    },
    constants::{INVALID_BASE64, MAX_CACHED_KEY_LEN, MAX_CACHED_KEYS},
};

#[inline(always)]
fn wire_hash(block: &[u8; 32]) -> usize {
    let head = u64::from_le_bytes(*block.first_chunk().unwrap());
    #[cfg(target_arch = "x86_64")]
    let head = {
        use std::arch::x86_64::*;
        let quotes = unsafe {
            let quote = _mm_set1_epi8(b'"' as i8);
            let low = _mm_loadu_si128(block.as_ptr().cast());
            let high = _mm_loadu_si128(block.as_ptr().add(16).cast());
            let a = _mm_movemask_epi8(_mm_cmpeq_epi8(low, quote)) as u32;
            let b = _mm_movemask_epi8(_mm_cmpeq_epi8(high, quote)) as u32;
            (a | (b << 16)) & !1
        };
        let end = (quotes.trailing_zeros() as usize).max(8);
        let tail = u64::from_le_bytes(*block[..end].last_chunk().unwrap());
        head ^ tail.rotate_left(21)
    };
    (head.wrapping_mul(0x9e3779b97f4a7c15) >> (64 - MAX_CACHED_KEYS.ilog2())) as usize
}

struct WireKey {
    bytes: [u8; 32],
    len: usize,
    value: Py<PyString>,
}

struct CachedKey {
    hash: u64,
    value: Py<PyString>,
}

impl WireKey {
    #[inline(always)]
    fn matches(&self, block: &[u8; 32]) -> bool {
        #[cfg(target_arch = "x86_64")]
        {
            use std::arch::x86_64::*;
            unsafe {
                let a = block.as_ptr();
                let b = self.bytes.as_ptr();
                let equal = _mm_cmpeq_epi8(_mm_loadu_si128(a.cast()), _mm_loadu_si128(b.cast()));
                let low = _mm_movemask_epi8(equal) as u32;
                let equal = _mm_cmpeq_epi8(
                    _mm_loadu_si128(a.add(16).cast()),
                    _mm_loadu_si128(b.add(16).cast()),
                );
                let high = _mm_movemask_epi8(equal) as u32;
                (low | high << 16).trailing_ones() as usize >= self.len
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            block[..self.len] == self.bytes[..self.len]
        }
    }
}

struct OrderedKey {
    key: WireKey,
    suffix: [u8; 32],
    consumed: usize,
}

#[derive(Default)]
struct Layout {
    fields: Vec<Option<OrderedKey>>,
    epoch: u64,
}

struct KeySlots {
    epoch: u64,
    keys: Box<[Option<CachedKey>]>,
    wire: Box<[Option<WireKey>]>,
    layouts: Box<[Layout]>,
}

thread_local! {
    static CACHE: Cell<Option<KeySlots>> = const { Cell::new(None) };
}

#[derive(Default)]
pub(crate) struct KeyCache(Option<KeySlots>, usize);

impl Drop for KeyCache {
    fn drop(&mut self) {
        if let Some(slots) = self.0.take() {
            let _ = CACHE.try_with(|pool| pool.set(Some(slots)));
        }
    }
}

#[inline(never)]
fn take_slots() -> KeySlots {
    let mut slots = CACHE.with(Cell::take).unwrap_or_else(|| KeySlots {
        epoch: 0,
        keys: std::iter::repeat_with(|| None)
            .take(MAX_CACHED_KEYS)
            .collect(),
        layouts: std::iter::repeat_with(Layout::default).take(1024).collect(),
        wire: std::iter::repeat_with(|| None)
            .take(MAX_CACHED_KEYS)
            .collect(),
    });
    slots.epoch = slots.epoch.wrapping_add(1);
    slots
}

impl KeyCache {
    pub(super) fn mark_uncached(&mut self) {
        self.1 += 1;
    }

    pub(super) fn uncached_keys(&self) -> usize {
        self.1
    }

    pub(super) fn layout_len(&self, layout: usize) -> usize {
        self.0
            .as_ref()
            .map_or(0, |slots| slots.layouts[layout].fields.len())
    }

    #[inline(always)]
    pub(super) fn object_layout<'a, W: Reader<'a>>(&mut self, wire: &W) -> usize {
        let bytes = wire.rest();
        let Some(block) = bytes.first_chunk::<32>() else {
            return 0;
        };
        #[cfg(target_arch = "x86_64")]
        {
            let spaces = crate::json::helpers::leading_spaces(block[1..].first_chunk().unwrap());
            let first = if block[0] == b'\n' { 1 + spaces } else { 0 };
            let word = u64::from_le_bytes(*block[first..].first_chunk().unwrap());
            let quote = word ^ 0x2222_2222_2222_2222;
            let mask = quote.wrapping_sub(0x0101_0101_0101_0101) & !quote & 0x8080_8080_8080_8000;
            let word = word & (mask & mask.wrapping_neg()).wrapping_sub(1);
            ((word ^ (first as u64) ^ ((wire.depth as u64) << 10)).wrapping_mul(0x9e3779b97f4a7c15)
                >> 54) as usize
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            wire_hash(block) & 1023
        }
    }

    #[inline(always)]
    pub(super) fn ordered_key<'a, 'py, W: Reader<'a>>(
        &mut self,
        py: Python<'py>,
        wire: &mut W,
        layout: usize,
        index: usize,
    ) -> Outcome<Option<Bound<'py, PyString>>> {
        if index != 0 && wire.peek() != Some(b',') {
            wire.skip_leading_whitespace();
            if wire.peek() == Some(b'}') {
                wire.position += 1;
                return Ok(None);
            }
        }
        if let Some(slots) = &self.0
            && let Some(Some(hit)) = slots.layouts[layout].fields.get(index)
            && let Some(bytes) = wire.rest().first_chunk::<32>()
            && hit.key.matches(bytes)
            && (hit.consumed <= 32
                || wire.rest()[32..].starts_with(&hit.suffix[..hit.consumed - 32]))
        {
            wire.position += hit.consumed;
            return Ok(Some(hit.key.value.bind(py).clone()));
        }
        self.missed_key(py, wire, layout, index)
    }

    #[inline(never)]
    fn missed_key<'a, 'py, W: Reader<'a>>(
        &mut self,
        py: Python<'py>,
        wire: &mut W,
        layout: usize,
        index: usize,
    ) -> Outcome<Option<Bound<'py, PyString>>> {
        let start = wire.position;
        if !wire.start_json_key(index)? {
            return Ok(None);
        }
        let key = self.json_key(py, wire)?;
        let len = wire.position - start;
        if index < 64
            && let Some(slots) = &mut self.0
        {
            let layout = &mut slots.layouts[layout];
            let fields = &mut layout.fields;
            if layout.epoch != slots.epoch && !matches!(fields.get(index), Some(None)) {
                fields.truncate(index);
                layout.epoch = slots.epoch;
            }
            if index == fields.len() {
                let name = py_string_value(&key)?;
                if len > 64 || name.len() > MAX_CACHED_KEY_LEN || !name.is_ascii() {
                    fields.push(None);
                    return Ok(Some(key));
                }
                let mut bytes = [0; 32];
                let prefix = len.min(32);
                bytes[..prefix].copy_from_slice(&wire.bytes[start..start + prefix]);
                let mut suffix = [0; 32];
                if len > 32 {
                    suffix[..len - 32].copy_from_slice(&wire.bytes[start + 32..wire.position]);
                }
                fields.push(Some(OrderedKey {
                    key: WireKey {
                        bytes,
                        len: prefix,
                        value: key.clone().unbind(),
                    },
                    suffix,
                    consumed: len,
                }));
            }
        }
        Ok(Some(key))
    }

    #[inline(always)]
    pub(super) fn json_key<'a, 'py, W: Reader<'a>>(
        &mut self,
        py: Python<'py>,
        wire: &mut W,
    ) -> Outcome<Bound<'py, PyString>> {
        let bytes = wire.rest();
        if let Some(block) = bytes.first_chunk::<32>() {
            let slot = wire_hash(block);
            let cache = &mut self.0.get_or_insert_with(take_slots).wire;
            if let Some(hit) = &cache[slot]
                && hit.matches(block)
            {
                wire.position += hit.len;
                return Ok(hit.value.bind(py).clone());
            }
            let start = wire.position;
            let text = wire.read_json_key()?;
            let len = wire.position - start;
            if len <= 32 && text.is_ascii() {
                let value = string_from_read_text(py, &text)?;
                let mut saved = [0; 32];
                saved[..len].copy_from_slice(&block[..len]);
                cache[slot] = Some(WireKey {
                    bytes: saved,
                    len,
                    value: value.clone().unbind(),
                });
                return Ok(value);
            }
            return Ok(self.get(py, &text)?);
        }
        Ok(self.get(py, &wire.read_json_key()?)?)
    }

    #[inline(always)]
    pub(crate) fn get<'py>(
        &mut self,
        py: Python<'py>,
        key: &Text<'_>,
    ) -> PyResult<Bound<'py, PyString>> {
        if key.len() < 2 || key.len() > MAX_CACHED_KEY_LEN || !key.is_ascii() {
            self.1 += 1;
            return string_from_read_text(py, key);
        }
        let hash = key_hash(key);
        let cache = &mut self.0.get_or_insert_with(take_slots).keys;
        let slot = hash as usize & (MAX_CACHED_KEYS - 1);
        if let Some(found) = &cache[slot]
            && found.hash == hash
            && short_str_eq(py_string_value(found.value.bind(py))?, key)
        {
            return Ok(found.value.bind(py).clone());
        }
        let created = string_from_read_text(py, key)?;
        cache[slot] = Some(CachedKey {
            hash,
            value: created.clone().unbind(),
        });
        Ok(created)
    }
}

fn key_hash(key: &str) -> u64 {
    let mut hasher = rustc_hash::FxHasher::default();
    hasher.write(key.as_bytes());
    hasher.finish()
}

fn decode_base64<'py>(py: Python<'py>, key: &str, output: BytesType) -> Outcome<Bound<'py, PyAny>> {
    if matches!(output, BytesType::Bytes) {
        return decode_base64_bytes(py, key).map_err(Fail::from);
    }
    output
        .create(
            py,
            &STANDARD
                .decode(key.as_bytes())
                .map_err(|_| Fail::invalid(INVALID_BASE64.to_owned()))?,
        )
        .map_err(Fail::from)
}

impl<'p, 'py, 'a, W: Reader<'a>> Converter<'p, 'py, W> {
    pub(crate) fn decode_key(&mut self, id: NodeId, key: &str) -> Outcome<Bound<'py, PyAny>> {
        let py = self.py;
        let plan = self.plan;
        let node = plan.node(id);
        let value = match &node.shape {
            Shape::Constrained {
                inner, constraints, ..
            } => {
                let value = self.decode_key(*inner, key)?;
                plan.constraint_set(*constraints).check(&value)?;
                value
            }
            Shape::Any | Shape::Primitive(Primitive::Str) => string_from_text(py, key)?.into_any(),
            Shape::Primitive(Primitive::Int) => {
                if !lax::is_json_integer_text(key) {
                    return Err(Fail::mismatch("int", "str"));
                }
                lax::integer(py, key)?
            }
            Shape::Primitive(primitive) => {
                lax::primitive(py, *primitive, &Scalar::Str(Text::Borrowed(key)))?
                    .ok_or_else(|| Fail::mismatch(primitive.name(), "str"))?
            }
            Shape::Literal(literal) => return self.decode_literal_key(literal, key),
            Shape::Enum(members) => return self.decode_enum_key(node.ty.bind(py), members, key),
            Shape::Union(union) => return self.decode_union_key(union, key),
            Shape::Uuid => {
                let value =
                    Uuid::try_parse(key).map_err(|_| Fail::invalid("Invalid UUID".to_owned()))?;
                let kwargs = PyDict::new(py);
                kwargs.set_item(intern!(py, "int"), value.as_u128())?;
                uuid(py)?.call((), Some(&kwargs))?
            }
            Shape::Date => date_from_text(py, key)?,
            Shape::Time => time_from_text(py, key)?,
            Shape::DateTime => datetime_from_text(py, key)?,
            Shape::TimeDelta => timedelta_from_text(py, key)?,
            Shape::Decimal => decimal_from_text(py, key)?,
            Shape::Bytes(output) => decode_base64(py, key, *output)?,
            Shape::Custom(base) => {
                let raw = string_from_text(py, key)?.into_any();
                return self.finish_custom(node.ty.bind(py), base.bind(py), raw);
            }
            _ => {
                return Err(Fail::mismatch(
                    kind::container_name(node.accepted_kinds),
                    kind::name(kind::STR),
                ));
            }
        };
        Ok(value)
    }

    fn decode_literal_key(
        &mut self,
        literal: &LiteralPlan,
        key: &str,
    ) -> Outcome<Bound<'py, PyAny>> {
        let py = self.py;
        if let Some(value) = literal.find(py, &Scalar::Str(Text::Borrowed(key))) {
            return Ok(value);
        }
        let raw = if literal.values.has_ints() && lax::is_json_integer_text(key) {
            let number = lax::integer(py, key)?;
            if let Some(value) = number
                .extract::<i64>()
                .ok()
                .and_then(|flag| literal.find(py, &Scalar::Int(flag)))
            {
                return Ok(value);
            }
            number
        } else {
            string_from_text(py, key)?.into_any()
        };
        Err(invalid_enum_value(&raw)?)
    }

    fn decode_enum_key(
        &mut self,
        ty: &Bound<'py, PyAny>,
        members: &EnumPlan,
        key: &str,
    ) -> Outcome<Bound<'py, PyAny>> {
        let py = self.py;
        let raw = if members.is_int_valued() && lax::is_json_integer_text(key) {
            lax::integer(py, key)?
        } else {
            string_from_text(py, key)?.into_any()
        };
        if let Some(member) = members.by_value.bind(py).get_item(&raw)? {
            return Ok(member);
        }
        match ty.call1((&raw,)) {
            Ok(member) => Ok(member),
            Err(err) if err.is_instance_of::<PyValueError>(py) => Err(invalid_enum_value(&raw)?),
            Err(err) => Err(err.into()),
        }
    }

    fn decode_union_key(&mut self, union: &UnionPlan, key: &str) -> Outcome<Bound<'py, PyAny>> {
        let py = self.py;
        let mut last = Fail::mismatch("union", "str");
        for member in &union.plain {
            match self.decode_key(member.node, key) {
                Ok(value) => return Ok(value),
                Err(fail) if fail.is_validation(py) => last = fail,
                Err(fail) => return Err(fail),
            }
        }
        Err(last)
    }
}
