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
pub(super) fn scan_plain_16(chunk: &[u8; 16]) -> (usize, bool) {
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
pub(super) fn scan_plain_16(chunk: &[u8; 16]) -> (usize, bool) {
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
        #[cfg(target_arch = "x86_64")]
        if len == 32 && bytes.len() >= 96 && is_x86_feature_detected!("avx2") {
            let (offset, block_ascii) = unsafe { scan_blocks(&bytes[len..]) };
            ascii &= block_ascii;
            len += offset;
            if offset < (bytes.len() - 32) / 32 * 32 {
                return (len, ascii);
            }
        }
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

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn scan_blocks(bytes: &[u8]) -> (usize, bool) {
    use std::arch::x86_64::*;

    let mut ascii = true;
    let mut len = 0;
    while let Some(chunk) = bytes[len..].first_chunk::<32>() {
        let v = unsafe { _mm256_loadu_si256(chunk.as_ptr().cast()) };
        let quote = _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b'"' as i8));
        let slash = _mm256_cmpeq_epi8(v, _mm256_set1_epi8(b'\\' as i8));
        let floor = _mm256_set1_epi8(0x1f);
        let control = _mm256_cmpeq_epi8(_mm256_max_epu8(v, floor), floor);
        let special = _mm256_or_si256(control, _mm256_or_si256(quote, slash));
        let mask = _mm256_movemask_epi8(special) as u32;
        let high = _mm256_movemask_epi8(v) as u32;
        if mask != 0 {
            ascii &= high & (mask & mask.wrapping_neg()).wrapping_sub(1) == 0;
            return (len + mask.trailing_zeros() as usize, ascii);
        }
        ascii &= high == 0;
        len += 32;
    }
    (len, ascii)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub(super) fn whitespace_prefix(bytes: &[u8]) -> usize {
    use std::arch::x86_64::*;

    let table = _mm256_broadcastsi128_si256(_mm_setr_epi8(
        32, -1, -1, -1, -1, -1, -1, -1, -1, 9, 10, -1, -1, 13, -1, -1,
    ));
    let mut len = 0;
    while let Some(block) = bytes[len..].first_chunk::<32>() {
        let input = unsafe { _mm256_loadu_si256(block.as_ptr().cast()) };
        let expected = _mm256_shuffle_epi8(table, input);
        let mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(input, expected)) as u32;
        if mask != u32::MAX {
            return len + mask.trailing_ones() as usize;
        }
        len += 32;
    }
    len
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub(crate) fn leading_spaces(block: &[u8; 16]) -> usize {
    use std::arch::x86_64::*;
    unsafe {
        let bytes = _mm_loadu_si128(block.as_ptr().cast());
        let mask = _mm_movemask_epi8(_mm_cmpeq_epi8(bytes, _mm_set1_epi8(32)));
        mask.trailing_ones() as usize
    }
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub(super) fn digit_prefix(block: &[u8; 16]) -> usize {
    use std::arch::x86_64::*;
    unsafe {
        let bytes = _mm_loadu_si128(block.as_ptr().cast());
        let digits = _mm_sub_epi8(bytes, _mm_set1_epi8(b'0' as i8));
        let mask = _mm_cmpeq_epi8(digits, _mm_min_epu8(digits, _mm_set1_epi8(9)));
        _mm_movemask_epi8(mask).trailing_ones() as usize
    }
}

#[inline(always)]
pub(super) fn eight_digits(block: &[u8; 8]) -> Option<u64> {
    let word = u64::from_le_bytes(*block);
    let digits = word.wrapping_sub(0x3030_3030_3030_3030);
    if (digits | word.wrapping_add(0x4646_4646_4646_4646)) & 0x8080_8080_8080_8080 != 0 {
        return None;
    }
    let pairs = (digits.wrapping_mul(256 * 10 + 1) >> 8) & 0x00ff_00ff_00ff_00ff;
    let quads = (pairs.wrapping_mul(65536 * 100 + 1) >> 16) & 0x0000_ffff_0000_ffff;
    Some(quads.wrapping_mul((10000 << 32) + 1) >> 32)
}
