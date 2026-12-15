#[cfg(target_arch = "x86")]
use std::arch::x86::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;
#[derive(Clone, Copy)]
#[repr(transparent)]
struct V(__m128i);
impl V {
    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn lookup(self, bytes: [u8; 16]) -> Self {
        let table = unsafe { std::mem::transmute::<[u8; 16], __m128i>(bytes) };
        Self(_mm_shuffle_epi8(table, self.0))
    }
    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn splat(val: u8) -> Self {
        #[allow(clippy::cast_possible_wrap)]
        Self(_mm_set1_epi8(val as i8))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn splat0() -> Self {
        Self(_mm_setzero_si128())
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn or(self, b: Self) -> Self {
        Self(_mm_or_si128(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn and(self, b: Self) -> Self {
        Self(_mm_and_si128(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn xor(self, b: Self) -> Self {
        Self(_mm_xor_si128(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn saturating_sub(self, b: Self) -> Self {
        Self(_mm_subs_epu8(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn shr4(self) -> Self {
        Self(_mm_srli_epi16(self.0, 4)).and(Self::splat(0xFF >> 4))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn prev1(self, prev: Self) -> Self {
        Self(_mm_alignr_epi8(self.0, prev.0, 16 - 1))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn prev2(self, prev: Self) -> Self {
        Self(_mm_alignr_epi8(self.0, prev.0, 16 - 2))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn prev3(self, prev: Self) -> Self {
        Self(_mm_alignr_epi8(self.0, prev.0, 16 - 3))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn continuation_mask(self) -> Self {
        let other = Self::splat0();
        Self(_mm_cmpgt_epi8(self.0, other.0))
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn any_bit_set(self) -> bool {
        _mm_testz_si128(self.0, self.0) != 1
    }

    #[inline]
    #[target_feature(enable = "sse4.2")]
    fn is_ascii(self) -> bool {
        _mm_movemask_epi8(self.0) == 0
    }
}

validator!("sse4.2", 16);
