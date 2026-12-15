use base64::{Engine as _, engine::general_purpose::STANDARD};
use json::writer::{write_float, write_integer};

use crate::{
    common::{
        reader::{Key, PooledString, Reader, RecordKey, Text, kind, owned_string},
        structures::{
            cursor::Cursor,
            enums::{Scalar, Token, Value},
            layout::JsonKey,
        },
        writer::{Writer, recycle_buffer, take_buffer},
    },
    exceptions::ParseError,
    json,
    json::{
        helpers::plain_prefix,
        writer::{write_escaped, write_escaped_reserved},
    },
};

pub(crate) struct JsonWriter {
    out: Vec<u8>,
    needs_separator: bool,
}

impl Default for JsonWriter {
    fn default() -> Self {
        Self {
            out: take_buffer(),
            needs_separator: false,
        }
    }
}

impl JsonKey {
    #[inline(always)]
    fn matches_prefix(&self, input: &[u8]) -> bool {
        #[cfg(target_arch = "x86_64")]
        if self.len <= 16
            && let (Some(a), Some(b)) = (input.first_chunk::<16>(), self.padded.first_chunk::<16>())
        {
            use std::arch::x86_64::*;
            unsafe {
                let mask = _mm_movemask_epi8(_mm_cmpeq_epi8(
                    _mm_loadu_si128(a.as_ptr().cast()),
                    _mm_loadu_si128(b.as_ptr().cast()),
                )) as u32;
                return mask.trailing_ones() as usize >= self.len;
            }
        }
        input.starts_with(&self.padded[..self.len])
    }
}

impl JsonWriter {
    #[inline(always)]
    fn begin_field(&mut self, key: &JsonKey, extra: usize) {
        self.out.reserve(key.padded.len() + extra + 1);
        if self.needs_separator {
            json::writer::push_byte_reserved(&mut self.out, b',');
        }
        let end = self.out.len() + key.len;
        if let Ok(block) = <&[u8; 16]>::try_from(&*key.padded) {
            self.out.extend_from_slice(block);
            self.out.truncate(end);
        } else {
            self.out.extend_from_slice(&key.padded);
        }
    }

    #[inline(always)]
    fn begin_value(&mut self) {
        if self.needs_separator {
            self.out.push(b',');
        }
        self.needs_separator = true;
    }

    #[inline(always)]
    pub(crate) fn write_token(&mut self, token: Token<'_>) {
        match token {
            Token::Float(value) if value.is_finite() => write_float(&mut self.out, value),
            Token::Null | Token::Float(_) => self.out.extend_from_slice(b"null"),
            Token::Bool(value) => {
                self.out
                    .extend_from_slice(if value { b"true" } else { b"false" })
            }
            Token::Int(value) => write_integer(&mut self.out, value),
            Token::UInt(value) => write_integer(&mut self.out, value),
            Token::Str(value) => write_escaped(&mut self.out, value),
            Token::Bytes(_) => unreachable!("JSON has no binary tokens"),
            Token::ArrayStart(_) => self.out.push(b'['),
            Token::MapStart(_) => self.out.push(b'{'),
            Token::ArrayEnd => self.out.push(b']'),
            Token::MapEnd => self.out.push(b'}'),
        }
    }
}

impl Writer for JsonWriter {
    const BINARY: bool = false;
    const BIG_INTEGERS: bool = true;
    const STREAMING: bool = true;

    #[inline(always)]
    fn write_str(&mut self, value: &str) {
        self.begin_value();
        write_escaped(&mut self.out, value);
    }

    #[inline(always)]
    fn write_int(&mut self, value: i64) {
        self.begin_value();
        write_integer(&mut self.out, value);
    }

    #[inline(always)]
    fn write_uint(&mut self, value: u64) {
        self.begin_value();
        write_integer(&mut self.out, value);
    }

    fn write_bool(&mut self, value: bool) {
        self.begin_value();
        self.out
            .extend_from_slice(if value { b"true" } else { b"false" });
    }

    fn write_float(&mut self, value: f64) {
        self.begin_value();
        if value.is_finite() {
            write_float(&mut self.out, value);
        } else {
            self.out.extend_from_slice(b"null");
        }
    }

    fn write_null(&mut self) {
        self.begin_value();
        self.out.extend_from_slice(b"null");
    }

    #[inline(always)]
    fn write_temporal(&mut self, text: &str) {
        self.out.reserve(text.len() + 3);
        if self.needs_separator {
            json::writer::push_byte_reserved(&mut self.out, b',');
        }
        self.needs_separator = true;
        json::writer::push_byte_reserved(&mut self.out, b'"');
        json::writer::push_bytes_reserved(&mut self.out, text.as_bytes());
        json::writer::push_byte_reserved(&mut self.out, b'"');
    }

    #[inline(always)]
    fn write(&mut self, token: Token<'_>) {
        if self.needs_separator && !matches!(token, Token::ArrayEnd | Token::MapEnd) {
            self.out.push(b',');
        }
        self.needs_separator = !matches!(token, Token::ArrayStart(_) | Token::MapStart(_));
        self.write_token(token);
    }

    fn write_key(&mut self, token: Token<'_>) {
        if self.needs_separator {
            self.out.push(b',');
        }
        let needs_quotes = !matches!(token, Token::Str(_));
        if needs_quotes {
            self.out.push(b'"');
        }
        self.write_token(token);
        if needs_quotes {
            self.out.push(b'"');
        }
        self.out.push(b':');
        self.needs_separator = false;
    }

    #[inline(always)]
    fn write_str_key(&mut self, value: &str) {
        if self.needs_separator {
            self.out.push(b',');
        }
        write_escaped(&mut self.out, value);
        self.out.push(b':');
        self.needs_separator = false;
    }

    fn write_base64_key(&mut self, data: &[u8]) {
        if self.needs_separator {
            self.out.push(b',');
        }
        self.needs_separator = false;
        self.out.push(b'"');
        let start = self.out.len();
        let encoded_len = data.len().div_ceil(3) * 4;
        self.out.resize(start + encoded_len, 0);
        if STANDARD.encode_slice(data, &mut self.out[start..]).is_err() {
            self.out.truncate(start);
            self.out.extend_from_slice(STANDARD.encode(data).as_bytes());
        }
        self.out.push(b'"');
        self.out.push(b':');
    }

    fn write_key_unescaped(&mut self, name: &str) {
        let bytes = name.as_bytes();
        self.out.reserve(bytes.len() + 4);
        if self.needs_separator {
            self.out.push(b',');
        }
        self.out.push(b'"');
        self.out.extend_from_slice(bytes);
        self.out.push(b'"');
        self.out.push(b':');
        self.needs_separator = false;
    }

    #[inline(always)]
    fn write_key_bytes(&mut self, name: &str, encoded: Option<&JsonKey>) {
        let Some(bytes) = encoded else {
            self.write_key_unescaped(name);
            return;
        };
        self.begin_field(bytes, 0);
        self.needs_separator = false;
    }

    #[inline(always)]
    fn write_string_field(&mut self, _name: &str, key: &JsonKey, value: &str) {
        self.begin_field(key, value.len() + 2);
        write_escaped_reserved(&mut self.out, value);
        self.needs_separator = true;
    }

    #[inline(always)]
    fn write_struct_prefix(&mut self, prefix: &[u8]) {
        self.out.reserve(prefix.len() + 1);
        if self.needs_separator {
            json::writer::push_byte_reserved(&mut self.out, b',');
        }
        json::writer::push_bytes_reserved(&mut self.out, prefix);
        self.needs_separator = true;
    }

    fn write_decimal(&mut self, text: &str, as_key: bool) {
        let is_finite = text.ends_with(|c: char| c.is_ascii_digit());
        if as_key {
            self.write_key(Token::Str(if is_finite { text } else { "null" }));
        } else if is_finite {
            if self.needs_separator {
                self.out.push(b',');
            }
            self.needs_separator = true;
            self.out.extend_from_slice(text.as_bytes());
        } else {
            self.write(Token::Null);
        }
    }

    #[inline(never)]
    fn write_bytes(&mut self, data: &[u8]) {
        if self.needs_separator {
            self.out.push(b',');
        }
        self.needs_separator = true;
        self.out.push(b'"');
        let start = self.out.len();
        let encoded_len = data.len().div_ceil(3) * 4;
        self.out.resize(start + encoded_len, 0);
        if STANDARD.encode_slice(data, &mut self.out[start..]).is_err() {
            self.out.truncate(start);
            self.out.extend_from_slice(STANDARD.encode(data).as_bytes());
        }
        self.out.push(b'"');
    }

    #[inline(never)]
    fn write_raw(&mut self, data: &[u8]) {
        if self.needs_separator {
            self.out.push(b',');
        }
        self.needs_separator = true;
        self.out.extend_from_slice(data);
    }

    fn write_big_integer(&mut self, digits: &str, as_key: bool) {
        self.write_decimal(digits, as_key);
    }

    fn finish(self) -> Vec<u8> {
        self.out
    }

    fn recycle_output(output: Vec<u8>) {
        recycle_buffer(output);
    }
}

#[derive(Clone, Copy)]
struct ScannedNumber {
    start: usize,
    end: usize,
    negative: bool,
    magnitude: Option<u64>,
    is_float: bool,
}

pub(crate) struct Parser<'a> {
    pub(crate) text: &'a str,
    pub(crate) cursor: Cursor<'a>,
    number: Option<ScannedNumber>,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(input: &'a [u8], max_depth: usize) -> Result<Self, ParseError> {
        let text = super::utf8::from_utf8(input)
            .map_err(|err| ParseError::syntax("Invalid UTF-8", err.valid_up_to()))?;
        Ok(Self {
            text,
            cursor: Cursor::new(input, max_depth),
            number: None,
        })
    }

    #[cold]
    #[inline(never)]
    pub(super) fn error(&self, message: &str) -> ParseError {
        ParseError::syntax(&format!("JSON is malformed: {message}"), self.position)
    }

    #[inline(always)]
    pub(super) fn skip_whitespace(&mut self) {
        if matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.position += 1;
            if matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                #[cfg(target_arch = "x86_64")]
                if let Some(block) = self.rest().first_chunk::<16>() {
                    let mut spaces = super::helpers::leading_spaces(block);
                    self.position += spaces;
                    if spaces == 16
                        && let Some(next) = self.rest().first_chunk::<16>()
                    {
                        spaces = super::helpers::leading_spaces(next);
                        self.position += spaces;
                    }
                    if spaces < 16 && !matches!(self.peek(), Some(b'\t' | b'\n' | b'\r')) {
                        return;
                    }
                }
                self.skip_whitespace_run();
            }
        }
    }

    #[inline(never)]
    fn skip_whitespace_run(&mut self) {
        #[cfg(target_arch = "x86_64")]
        if self.rest().len() >= 32 && is_x86_feature_detected!("avx2") {
            self.position += unsafe { super::helpers::whitespace_prefix(self.rest()) };
        }
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.peek() {
            self.position += 1;
        }
    }

    pub(super) fn consume(&mut self, expected: u8) -> bool {
        let matched = self.peek() == Some(expected);
        self.position += usize::from(matched);
        matched
    }

    pub(super) fn expect(&mut self, expected: u8, message: &str) -> Result<(), ParseError> {
        if self.consume(expected) {
            Ok(())
        } else if self.peek().is_none() {
            Err(self.error("truncated"))
        } else {
            Err(self.error(message))
        }
    }

    #[inline(always)]
    pub(super) fn next_element(
        &mut self,
        index: usize,
        close: u8,
        message: &str,
        trailing: &str,
    ) -> Result<bool, ParseError> {
        self.skip_whitespace();
        match self.peek() {
            Some(byte) if byte == close => {
                self.position += 1;
                Ok(false)
            }
            Some(b',') if index > 0 => {
                self.position += 1;
                self.skip_whitespace();
                if self.peek() == Some(close) {
                    return Err(self.error(trailing));
                }
                Ok(true)
            }
            _ if index == 0 => Ok(true),
            None => Err(self.error("truncated")),
            _ => Err(self.error(message)),
        }
    }

    #[inline(always)]
    pub(super) fn parse_scalar(&mut self) -> Result<Scalar<'a>, ParseError> {
        match self.peek() {
            None => Err(self.error("truncated")),
            Some(b'n') => self.parse_keyword("null", Scalar::Null),
            Some(b't') => self.parse_keyword("true", Scalar::Bool(true)),
            Some(b'f') => self.parse_keyword("false", Scalar::Bool(false)),
            Some(b'"') => self.parse_string().map(Scalar::Str),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(_) => Err(self.error("invalid character")),
        }
    }

    fn parse_keyword<T>(&mut self, word: &str, value: T) -> Result<T, ParseError> {
        let rest = self.rest();
        if rest.starts_with(word.as_bytes()) {
            self.position += word.len();
            return Ok(value);
        }
        let offset = word
            .bytes()
            .zip(rest)
            .position(|(expected, &actual)| expected != actual)
            .unwrap_or(rest.len());
        self.position += offset;
        Err(self.error(if offset < rest.len() {
            "invalid character"
        } else {
            "truncated"
        }))
    }

    fn parse_number(&mut self) -> Result<Scalar<'a>, ParseError> {
        let start = self.position;
        let number = match self.number.take() {
            Some(number) if number.start == start => {
                self.position = number.end;
                number
            }
            _ => self.scan_number()?,
        };
        if number.is_float {
            return self.text[number.start..number.end]
                .parse()
                .map(Scalar::Float)
                .map_err(|_| self.error("invalid number"));
        }
        if let Some(magnitude) = number.magnitude {
            let value = if number.negative {
                0i64.checked_sub_unsigned(magnitude)
            } else {
                i64::try_from(magnitude).ok()
            };
            if let Some(value) = value {
                return Ok(Scalar::Int(value));
            }
            if !number.negative {
                return Ok(Scalar::UInt(magnitude));
            }
        }
        Ok(Scalar::BigInt(&self.text[number.start..number.end]))
    }

    #[inline(always)]
    fn scan_number(&mut self) -> Result<ScannedNumber, ParseError> {
        self.scan_number_with_magnitude::<true>()
    }

    #[inline(always)]
    fn scan_number_with_magnitude<const MAGNITUDE: bool>(
        &mut self,
    ) -> Result<ScannedNumber, ParseError> {
        let start = self.position;
        let negative = self.consume(b'-');
        if negative && !matches!(self.peek(), Some(b'0'..=b'9')) {
            return Err(match self.peek() {
                None => self.error("truncated"),
                Some(_) => self.error("invalid character"),
            });
        }
        let digits_start = self.position;
        let magnitude = if MAGNITUDE {
            self.parse_integer_digits()?
        } else {
            self.skip_digits()?;
            None
        };
        if self.bytes[digits_start] == b'0' && self.position - digits_start > 1 {
            return Err(self.error("invalid number"));
        }
        let has_fraction = self.consume(b'.');
        if has_fraction {
            self.skip_digits()?;
        }
        let has_exponent = self.consume(b'e') || self.consume(b'E');
        if has_exponent {
            let _ = self.consume(b'+') || self.consume(b'-');
            self.skip_digits()?;
        }
        Ok(ScannedNumber {
            start,
            end: self.position,
            negative,
            magnitude,
            is_float: has_fraction || has_exponent,
        })
    }

    fn parse_integer_digits(&mut self) -> Result<Option<u64>, ParseError> {
        let rest = self.rest();
        let safe = rest.len().min(19);
        let mut digits = 0;
        let mut value = 0u64;
        if rest.get(1).is_some_and(u8::is_ascii_digit)
            && let Some(first) = rest
                .first_chunk::<8>()
                .and_then(super::helpers::eight_digits)
        {
            value = first;
            digits = 8;
            if let Some(second) = rest[8..]
                .first_chunk::<8>()
                .and_then(super::helpers::eight_digits)
            {
                value = value * 100_000_000 + second;
                digits = 16;
            }
        }
        while digits < safe && rest[digits].is_ascii_digit() {
            value = value * 10 + u64::from(rest[digits] - b'0');
            digits += 1;
        }
        if digits == 0 {
            return Err(self.error("invalid number"));
        }
        if digits < safe || safe == rest.len() || !rest[digits].is_ascii_digit() {
            self.position += digits;
            return Ok(Some(value));
        }
        let remaining = rest[digits..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let magnitude = rest[digits..digits + remaining]
            .iter()
            .try_fold(value, |value, byte| {
                value.checked_mul(10)?.checked_add(u64::from(byte - b'0'))
            });
        self.position += digits + remaining;
        Ok(magnitude)
    }

    fn skip_digits(&mut self) -> Result<(), ParseError> {
        let digits = self
            .rest()
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 {
            return Err(self.error("invalid number"));
        }
        self.position += digits;
        Ok(())
    }

    #[inline(always)]
    fn next_object_key(&mut self, index: usize) -> Result<bool, ParseError> {
        match self.rest() {
            [b',', b'"', ..] if index != 0 => self.position += 1,
            [b',', b' ', b'"', ..] if index != 0 => self.position += 2,
            [b'}', ..] => {
                self.position += 1;
                return Ok(false);
            }
            [b'"', ..] if index == 0 => {}
            #[cfg(target_arch = "x86_64")]
            [b',', b'\n', rest @ ..] if index != 0 && rest.len() >= 16 => {
                let spaces = super::helpers::leading_spaces(rest.first_chunk().unwrap());
                self.position += 2 + spaces;
                if self.peek() != Some(b'"') {
                    self.skip_whitespace();
                    if self.peek() == Some(b'}') {
                        return Err(self.error("trailing comma in object"));
                    }
                }
            }
            _ => {
                if !self.next_element(
                    index,
                    b'}',
                    "expected ',' or '}'",
                    "trailing comma in object",
                )? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    #[inline(always)]
    fn parse_key(&mut self) -> Result<Text<'a>, ParseError> {
        match self.peek() {
            Some(b'"') => {}
            None => return Err(self.error("truncated")),
            Some(_) => return Err(self.error("object keys must be strings")),
        }
        let key = if let Some((value, ascii)) = self.plain_string() {
            self.position += value.len() + 2;
            if ascii {
                Text::BorrowedAscii(value)
            } else {
                Text::Borrowed(value)
            }
        } else {
            self.parse_string()?
        };
        if !self.consume(b':') {
            self.skip_whitespace();
            self.expect(b':', "expected ':'")?;
        }
        self.position += usize::from(self.peek() == Some(b' '));
        Ok(key)
    }

    #[inline(always)]
    fn parse_string(&mut self) -> Result<Text<'a>, ParseError> {
        self.position += 1;
        let start = self.position;
        let (prefix, ascii) = plain_prefix(self.rest());
        self.position += prefix;
        let first = &self.text[start..self.position];
        match self.peek() {
            Some(b'"') => {
                self.position += 1;
                return Ok(if ascii {
                    Text::BorrowedAscii(first)
                } else {
                    Text::Borrowed(first)
                });
            }
            None => return Err(self.error("truncated")),
            Some(b'\\') => {}
            Some(_) => return Err(self.error("invalid character")),
        }
        self.parse_escaped(first, ascii)
    }

    #[inline(never)]
    fn parse_escaped(&mut self, first: &'a str, mut ascii: bool) -> Result<Text<'a>, ParseError> {
        let mut out = owned_string(first.len() + 64);
        out.push_str(first);
        loop {
            self.position += 1;
            let escaped = self.parse_escape()?;
            ascii &= escaped.is_ascii();
            out.push(escaped);
            if self.peek() == Some(b'\\') {
                continue;
            }
            let start = self.position;
            if let Some(block) = self.rest().first_chunk::<16>()
                && let (prefix @ 0..=15, plain_ascii) = super::helpers::scan_plain_16(block)
            {
                out.reserve(16);
                let len = out.len();
                unsafe {
                    let dst = out.as_mut_vec();
                    std::ptr::copy_nonoverlapping(block.as_ptr(), dst.as_mut_ptr().add(len), 16);
                    dst.set_len(len + prefix);
                }
                self.position += prefix;
                ascii &= plain_ascii;
            } else {
                let (prefix, plain_ascii) = plain_prefix(self.rest());
                ascii &= plain_ascii;
                self.position += prefix;
                out.push_str(&self.text[start..self.position]);
            }
            match self.peek() {
                None => return Err(self.error("truncated")),
                Some(b'"') => {
                    self.position += 1;
                    return Ok(if ascii {
                        Text::OwnedAscii(PooledString(Some(out)))
                    } else {
                        Text::Owned(PooledString(Some(out)))
                    });
                }
                Some(b'\\') => {}
                Some(_) => return Err(self.error("invalid character")),
            }
        }
    }

    #[inline(always)]
    fn parse_escape(&mut self) -> Result<char, ParseError> {
        let Some(byte) = self.peek() else {
            return Err(self.error("truncated"));
        };
        self.position += 1;
        Ok(match byte {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => return self.parse_unicode_escape(),
            _ => return Err(self.error("invalid escape character in string")),
        })
    }

    #[inline(always)]
    fn parse_unicode_escape(&mut self) -> Result<char, ParseError> {
        let high = self.parse_hex_quad()?;
        let code = match high {
            0xD800..=0xDBFF => self.parse_low_surrogate(high)?,
            0xDC00..=0xDFFF => return Err(self.error("invalid utf-16 surrogate pair")),
            _ => high,
        };
        char::from_u32(code).ok_or_else(|| self.error("invalid utf-16 surrogate pair"))
    }

    fn parse_low_surrogate(&mut self, high: u32) -> Result<u32, ParseError> {
        let rest = self.rest();
        if rest.is_empty() || rest.first() == Some(&b'"') {
            return Err(self.error("truncated"));
        }
        if !rest.starts_with(b"\\u") {
            return Err(self.error("unexpected end of escaped utf-16 surrogate pair"));
        }
        self.position += 2;
        let low = self.parse_hex_quad()?;
        if !(0xDC00..=0xDFFF).contains(&low) {
            return Err(self.error("invalid utf-16 surrogate pair"));
        }
        Ok(0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00))
    }

    #[inline(always)]
    fn parse_hex_quad(&mut self) -> Result<u32, ParseError> {
        const HEX: [u32; 256] = {
            let mut table = [u32::MAX; 256];
            let mut n = 0;
            while n < 16 {
                if n < 10 {
                    table[48 + n] = n as u32;
                } else {
                    table[55 + n] = n as u32;
                    table[87 + n] = n as u32;
                }
                n += 1;
            }
            table
        };
        let invalid = || self.error("invalid character in unicode escape");
        let bytes = self.rest().first_chunk::<4>().ok_or_else(invalid)?;
        let value = (HEX[bytes[0] as usize] << 12)
            | (HEX[bytes[1] as usize] << 8)
            | (HEX[bytes[2] as usize] << 4)
            | HEX[bytes[3] as usize];
        if value > 0xffff {
            return Err(invalid());
        }
        self.position += 4;
        Ok(value)
    }

    #[inline(always)]
    fn skip_string(&mut self) -> Result<(), ParseError> {
        self.position += 1;
        loop {
            while let Some(block) = self.rest().first_chunk::<16>() {
                let count = super::helpers::scan_plain_16(block).0;
                self.position += count;
                if count < 16 {
                    break;
                }
            }
            if self.rest().len() < 16 {
                self.position += plain_prefix(self.rest()).0;
            }
            match self.peek() {
                Some(b'"') => {
                    self.position += 1;
                    return Ok(());
                }
                Some(b'\\') => {
                    self.position += 1;
                    self.parse_escape()?;
                }
                None => return Err(self.error("truncated")),
                Some(_) => return Err(self.error("invalid character")),
            }
        }
    }

    fn skip_container<const MAP: bool>(&mut self) -> Result<(), ParseError> {
        self.position += 1;
        self.enter()?;
        let (close, separator, trailing) = if MAP {
            (b'}', "expected ',' or '}'", "trailing comma in object")
        } else {
            (b']', "expected ',' or ']'", "trailing comma in array")
        };
        let mut index = 0;
        loop {
            match self.rest() {
                [b',', b'"', ..] if index != 0 => self.position += 1,
                [byte, ..] if *byte == close => {
                    self.position += 1;
                    break;
                }
                [b'"', ..] if index == 0 => {}
                _ if !self.next_element(index, close, separator, trailing)? => break,
                _ => {}
            }
            if MAP {
                match self.peek() {
                    Some(b'"') => self.skip_string()?,
                    None => return Err(self.error("truncated")),
                    Some(_) => return Err(self.error("object keys must be strings")),
                }
                if !self.consume(b':') {
                    self.skip_whitespace();
                    self.expect(b':', "expected ':'")?;
                }
                self.skip_whitespace();
            }
            self.skip_payload()?;
            index += 1;
        }
        self.leave();
        Ok(())
    }

    #[inline(always)]
    fn skip_payload(&mut self) -> Result<(), ParseError> {
        match self.peek() {
            Some(b'{') => self.skip_container::<true>(),
            Some(b'[') => self.skip_container::<false>(),
            Some(b'"') => self.skip_string(),
            Some(b'n') => self.parse_keyword("null", ()),
            Some(b't') => self.parse_keyword("true", ()),
            Some(b'f') => self.parse_keyword("false", ()),
            Some(b'-' | b'0'..=b'9') => {
                #[cfg(target_arch = "x86_64")]
                if let Some(block) = self.rest().first_chunk::<16>()
                    && block[0].is_ascii_digit()
                {
                    let count = super::helpers::digit_prefix(block);
                    if count < 16
                        && (block[0] != b'0' || count == 1)
                        && matches!(block[count], b',' | b'}' | b']')
                    {
                        self.position += count;
                        return Ok(());
                    }
                }
                match self.number.take() {
                    Some(number) if number.start == self.position => self.position = number.end,
                    _ => {
                        self.scan_number_with_magnitude::<false>()?;
                    }
                }
                Ok(())
            }
            None => Err(self.error("truncated")),
            Some(_) => Err(self.error("invalid character")),
        }
    }
}
impl<'a> Reader<'a> for Parser<'a> {
    const BINARY: bool = false;

    fn error(&self, message: &str) -> ParseError {
        Parser::error(self, message)
    }

    #[inline(always)]
    fn peek_kind(&mut self) -> Result<u16, ParseError> {
        self.skip_whitespace();
        match self.peek() {
            Some(b'[') => Ok(kind::ARRAY),
            Some(b'{') => Ok(kind::MAP),
            Some(b'"') => Ok(kind::STR),
            Some(b'n') => Ok(kind::NULL),
            Some(b't' | b'f') => Ok(kind::BOOL),
            Some(b'-' | b'0'..=b'9') => {
                let start = self.position;
                let number = match self.number {
                    Some(number) if number.start == start => number,
                    _ => {
                        let number = self.scan_number()?;
                        self.number = Some(number);
                        self.position = start;
                        number
                    }
                };
                Ok(if number.is_float {
                    kind::FLOAT
                } else {
                    kind::INT
                })
            }
            None => Err(self.error("truncated")),
            Some(_) => Err(self.error("invalid character")),
        }
    }

    #[inline(always)]
    fn plain_string(&self) -> Option<(&'a str, bool)> {
        let [b'"', bytes @ ..] = self.rest() else {
            return None;
        };
        let (mut len, mut ascii) = super::helpers::scan_plain_16(bytes.first_chunk()?);
        if len == 16 {
            let (next, plain) = super::helpers::scan_plain_16(bytes[16..].first_chunk()?);
            len += next;
            ascii &= plain;
        }
        if len == 32 || bytes[len] != b'"' {
            return None;
        }
        let start = self.position + 1;
        Some((&self.text[start..start + len], ascii))
    }

    fn read_scalar(&mut self) -> Result<Scalar<'a>, ParseError> {
        self.parse_scalar()
    }

    #[inline(always)]
    fn read_string(&mut self) -> Result<Text<'a>, ParseError> {
        self.parse_string()
    }

    #[inline(always)]
    fn read_integer(&mut self) -> Result<Option<Scalar<'a>>, ParseError> {
        self.skip_whitespace();
        if let [first @ b'1'..=b'9', rest @ ..] = self.rest()
            && !rest.get(6).is_some_and(u8::is_ascii_digit)
        {
            let mut n = i64::from(*first - b'0');
            for (index, &b) in rest.iter().take(9).enumerate() {
                match b {
                    b'0'..=b'9' => n = n * 10 + i64::from(b - b'0'),
                    b',' | b'}' | b']' => {
                        self.position += index + 1;
                        return Ok(Some(Scalar::Int(n)));
                    }
                    _ => break,
                }
            }
        }
        if matches!(self.peek(), Some(b'-' | b'0'..=b'9')) {
            return self.parse_number().map(Some);
        }
        Ok(None)
    }

    fn read_number_text(&mut self) -> Result<Option<&'a str>, ParseError> {
        self.skip_whitespace();
        if !matches!(self.peek(), Some(b'-' | b'0'..=b'9')) {
            return Ok(None);
        }
        let start = self.position;
        let end = match self.number.take() {
            Some(number) if number.start == start => number.end,
            _ => self.scan_number()?.end,
        };
        self.position = end;
        Ok(Some(&self.text[start..end]))
    }

    fn skip_leading_whitespace(&mut self) {
        self.skip_whitespace();
    }

    fn skip_trailing_whitespace(&mut self) {
        self.skip_whitespace();
    }

    #[inline(always)]
    fn read_value(&mut self) -> Result<Value<'a>, ParseError> {
        self.skip_whitespace();
        match self.peek() {
            Some(b'[') => {
                self.position += 1;
                Ok(Value::Array(None))
            }
            Some(b'{') => {
                self.position += 1;
                Ok(Value::Map(None))
            }
            _ => self.parse_scalar().map(Value::Scalar),
        }
    }

    #[inline(always)]
    fn skip_value(&mut self) -> Result<(), ParseError> {
        self.skip_whitespace();
        self.skip_payload()
    }

    fn open_array(&mut self) -> Result<Option<usize>, ParseError> {
        self.expect(b'[', "Expected `[`").map(|()| None)
    }

    fn open_map(&mut self) -> Result<Option<usize>, ParseError> {
        self.expect(b'{', "Expected `{`").map(|()| None)
    }

    #[inline(always)]
    fn has_next_item(&mut self, _len: Option<usize>, index: usize) -> Result<bool, ParseError> {
        self.next_element(
            index,
            b']',
            "expected ',' or ']'",
            "trailing comma in array",
        )
    }

    #[inline(always)]
    fn start_json_key(&mut self, index: usize) -> Result<bool, ParseError> {
        self.next_object_key(index)
    }

    fn read_json_key(&mut self) -> Result<Text<'a>, ParseError> {
        self.parse_key()
    }

    #[inline(always)]
    fn next_key(
        &mut self,
        _len: Option<usize>,
        index: usize,
    ) -> Result<Option<Key<'a>>, ParseError> {
        if self.next_object_key(index)? {
            self.parse_key().map(|key| Some(Key::Text(key)))
        } else {
            Ok(None)
        }
    }

    #[inline(always)]
    fn next_record_key(
        &mut self,
        _len: Option<usize>,
        index: usize,
        expected_json_key: Option<&JsonKey>,
        next_required: Option<(usize, &JsonKey)>,
    ) -> Result<Option<RecordKey<'a>>, ParseError> {
        if !self.next_object_key(index)? {
            return Ok(None);
        }
        if let Some(expected) = expected_json_key
            && expected.matches_prefix(self.rest())
        {
            self.position += expected.len;
            self.position += usize::from(self.peek() == Some(b' '));
            return Ok(Some(RecordKey::Expected));
        }
        if let Some((slot, required)) = next_required
            && required.matches_prefix(self.rest())
        {
            self.position += required.len;
            self.position += usize::from(self.peek() == Some(b' '));
            return Ok(Some(RecordKey::Required(slot)));
        }
        Ok(Some(RecordKey::Other(Key::Text(self.parse_key()?))))
    }
}
