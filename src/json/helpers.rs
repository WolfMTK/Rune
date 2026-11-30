use crate::constants::{
    JSON_WORD_HIGH_BITS as HIGH_BITS, JSON_WORD_ONES as ONES, JSON_WORD_SIZE as WORD,
};

#[inline(always)]
pub(crate) fn special_byte_mask(word: u64) -> u64 {
    let zero_bytes = |v: u64| v.wrapping_sub(ONES) & !v & HIGH_BITS;
    let quotes = zero_bytes(word ^ (ONES * u64::from(b'"')));
    let backslashes = zero_bytes(word ^ (ONES * u64::from(b'\\')));
    let controls = word.wrapping_sub(ONES * 0x20) & !word & HIGH_BITS;
    quotes | backslashes | controls
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
#[allow(clippy::undocumented_unsafe_blocks)]
fn scan_plain_16(chunk: &[u8; 16]) -> (usize, bool) {
    use std::arch::x86_64::{
        _mm_cmpeq_epi8, _mm_loadu_si128, _mm_max_epu8, _mm_movemask_epi8, _mm_or_si128,
        _mm_set1_epi8,
    };
    unsafe {
        let value = _mm_loadu_si128(chunk.as_ptr().cast());
        let quotes = _mm_cmpeq_epi8(value, _mm_set1_epi8(b'\x22' as i8));
        let backslashes = _mm_cmpeq_epi8(value, _mm_set1_epi8(b'\\' as i8));
        let floor = _mm_set1_epi8(0x1f);
        let controls = _mm_cmpeq_epi8(_mm_max_epu8(value, floor), floor);
        let special = _mm_or_si128(_mm_or_si128(quotes, backslashes), controls);
        let mask = _mm_movemask_epi8(special) as u32;
        let index = if mask == 0 {
            16
        } else {
            mask.trailing_zeros() as usize
        };
        (index, _mm_movemask_epi8(value) == 0)
    }
}

#[cfg(not(target_arch = "x86_64"))]
#[inline(always)]
fn scan_plain_16(chunk: &[u8; 16]) -> (usize, bool) {
    let word = u128::from_le_bytes(*chunk);
    let first = word as u64;
    let second = (word >> 64) as u64;
    let ascii = (first | second) & HIGH_BITS == 0;
    let first_mask = special_byte_mask(first);
    if first_mask != 0 {
        return (first_mask.trailing_zeros() as usize / WORD, ascii);
    }
    let second_mask = special_byte_mask(second);
    if second_mask != 0 {
        return (WORD + second_mask.trailing_zeros() as usize / WORD, ascii);
    }
    (16, ascii)
}

#[inline(always)]
pub(crate) fn is_special_byte(byte: u8) -> bool {
    byte == b'"' || byte == b'\\' || byte < 0x20
}

#[inline(always)]
pub(crate) fn plain_prefix(bytes: &[u8]) -> (usize, bool) {
    let mut len = 0;
    let mut ascii = true;
    while let Some(chunk) = bytes[len..].first_chunk::<{ 2 * WORD }>() {
        let (index, chunk_ascii) = scan_plain_16(chunk);
        ascii &= chunk_ascii;
        if index < 2 * WORD {
            return (len + index, ascii);
        }
        len += 2 * WORD;
    }
    while let Some(chunk) = bytes[len..].first_chunk::<WORD>() {
        let word = u64::from_le_bytes(*chunk);
        ascii &= word & HIGH_BITS == 0;
        let mask = special_byte_mask(word);
        if mask != 0 {
            return (len + mask.trailing_zeros() as usize / WORD, ascii);
        }
        len += WORD;
    }
    let tail = &bytes[len..];
    ascii &= tail.is_ascii();
    (
        tail.iter()
            .position(|&byte| is_special_byte(byte))
            .map_or(bytes.len(), |offset| len + offset),
        ascii,
    )
}
