use super::helpers::digit_prefix;

const POWERS: [(u64, u64, i32); 20] = {
    let mut table = [(0, 0, 0); 20];
    let mut i = 1;
    let mut divisor = 1u64;
    while i < 20 {
        divisor *= 10;
        let shift = 63 + divisor.ilog2() + 1;
        let reciprocal = ((1u128 << shift) / divisor as u128) as u64;
        table[i] = (divisor, reciprocal, shift as i32);
        i += 1;
    }
    table
};

#[inline(always)]
fn convert(m: u64, (divisor, reciprocal, shift): (u64, u64, i32)) -> Option<f64> {
    if m <= (1 << 53) {
        return Some(m as f64 / divisor as f64);
    }
    let zeros = m.leading_zeros();
    let product = ((m << zeros) as u128 * reciprocal as u128) >> 64;
    let high = product as u64;
    let normalize = high.leading_zeros();
    let normalized = high << normalize;
    if (1024..1028).contains(&((normalized & 2047) + 4)) {
        return None;
    }
    let exponent = 127 - shift - zeros as i32 - normalize as i32;
    let significand = (normalized >> 11) + ((normalized >> 10) & 1);
    Some(f64::from_bits(
        (((exponent + 1022) as u64) << 52) + significand,
    ))
}

#[inline(always)]
fn eight(word: u64) -> u64 {
    let digits = word & 0x0f0f_0f0f_0f0f_0f0f;
    let pairs = (digits.wrapping_mul(256 * 10 + 1) >> 8) & 0x00ff_00ff_00ff_00ff;
    let quads = (pairs.wrapping_mul(65536 * 100 + 1) >> 16) & 0x0000_ffff_0000_ffff;
    quads.wrapping_mul((10000 << 32) + 1) >> 32
}

#[inline(always)]
pub(crate) fn short_integer(bytes: &[u8]) -> Option<(usize, i64)> {
    let negative = *bytes.first()? == b'-';
    let start = usize::from(negative);
    let block = bytes[start..].first_chunk::<16>()?;
    let count = digit_prefix(block);
    if count == 0 || (block[0] == b'0' && count > 1) {
        return None;
    }
    if count == 16 {
        let mut n = eight(u64::from_le_bytes(*block.first_chunk().unwrap())) * 100_000_000
            + eight(u64::from_le_bytes(*block.last_chunk().unwrap()));
        let mut end = start + 16;
        while end < start + 18 && bytes.get(end)?.is_ascii_digit() {
            n = n * 10 + u64::from(bytes[end] - b'0');
            end += 1;
        }
        if !matches!(
            bytes.get(end)?,
            b',' | b']' | b'}' | b' ' | b'\n' | b'\r' | b'\t'
        ) {
            return None;
        }
        return Some((end, if negative { -(n as i64) } else { n as i64 }));
    }
    let integer = if count > 8 {
        let first = u64::from_le_bytes(*block.first_chunk().unwrap());
        let last = u64::from_le_bytes(*block[..count].last_chunk().unwrap());
        eight(first << (8 * (16 - count))) * 100_000_000 + eight(last)
    } else if count == 1 {
        u64::from(block[0] - b'0')
    } else if count == 2 {
        u64::from((block[0] - b'0') * 10 + block[1] - b'0')
    } else {
        eight(u64::from_le_bytes(*block.first_chunk().unwrap()) << (8 * (8 - count)))
    };
    if !matches!(
        block[count],
        b',' | b']' | b'}' | b' ' | b'\n' | b'\r' | b'\t'
    ) {
        return None;
    }
    let value = integer as i64;
    Some((start + count, if negative { -value } else { value }))
}

#[inline]
#[target_feature(enable = "ssse3")]
pub(crate) fn decimal(bytes: &[u8]) -> Option<(usize, f64)> {
    use std::arch::x86_64::*;
    const SHUFFLE: [u8; 32] = [
        128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 128, 0, 1, 2, 3,
        4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    ];
    let negative = *bytes.first()? == b'-';
    let start = usize::from(negative);
    let head = bytes[start..].first_chunk::<4>()?;
    let first = head[0].wrapping_sub(b'0');
    if first > 9 {
        return None;
    }
    let (integer, offset) = if head[1] == b'.' {
        (first as u64, start + 2)
    } else {
        if first == 0 || !head[1].is_ascii_digit() {
            return None;
        }
        let two = u64::from(first * 10 + head[1] - b'0');
        if head[2] == b'.' {
            (two, start + 3)
        } else if head[2].is_ascii_digit() && head[3] == b'.' {
            (two * 10 + u64::from(head[2] - b'0'), start + 4)
        } else {
            return None;
        }
    };
    let block = bytes[offset..].first_chunk::<16>()?;
    let (size, digits) = unsafe {
        let raw = _mm_loadu_si128(block.as_ptr().cast());
        let ascii = _mm_sub_epi8(raw, _mm_set1_epi8(48));
        let valid = _mm_cmpeq_epi8(ascii, _mm_min_epu8(ascii, _mm_set1_epi8(9)));
        let size = _mm_movemask_epi8(valid).trailing_ones() as usize;
        if size == 0 || (size < 16 && matches!(block[size], b'e' | b'E')) {
            return None;
        }
        let indices = _mm_loadu_si128(SHUFFLE.as_ptr().add(size).cast());
        let aligned = _mm_shuffle_epi8(ascii, indices);
        let pairs = _mm_maddubs_epi16(aligned, _mm_set1_epi16(0x010a));
        let quads = _mm_madd_epi16(pairs, _mm_set1_epi32(0x00010064));
        let groups = _mm_madd_epi16(_mm_packs_epi32(quads, quads), _mm_set1_epi32(0x00012710));
        let packed = _mm_cvtsi128_si64(groups) as u64;
        (size, (packed & 0xffffffff) * 100_000_000 + (packed >> 32))
    };
    if size == 16 {
        let mut end = offset + size;
        let mut mantissa = integer * POWERS[16].0 + digits;
        while bytes.get(end)?.is_ascii_digit() {
            if end - offset >= 19 || (integer != 0 && end - start >= 20) {
                return None;
            }
            mantissa = mantissa * 10 + u64::from(bytes[end] - b'0');
            end += 1;
        }
        if matches!(bytes[end], b'e' | b'E') {
            return None;
        }
        let value = convert(mantissa, POWERS[end - offset])?;
        return Some((end, if negative { -value } else { value }));
    }
    let power = POWERS[size];
    let value = convert(integer * power.0 + digits, power)?;
    Some((offset + size, if negative { -value } else { value }))
}
