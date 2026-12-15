#[cfg(target_arch = "x86")]
use std::arch::x86::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;
#[derive(Clone, Copy)]
#[repr(transparent)]
struct V(__m256i);
impl V {
    #[inline]
    #[target_feature(enable = "avx2")]
    fn lookup(self, bytes: [u8; 16]) -> Self {
        let table = unsafe { std::mem::transmute::<[u8; 16], __m128i>(bytes) };
        Self(_mm256_shuffle_epi8(
            _mm256_broadcastsi128_si256(table),
            self.0,
        ))
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    fn splat(val: u8) -> Self {
        #[allow(clippy::cast_possible_wrap)]
        Self(_mm256_set1_epi8(val as i8))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn splat0() -> Self {
        Self(_mm256_setzero_si256())
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn or(self, b: Self) -> Self {
        Self(_mm256_or_si256(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn and(self, b: Self) -> Self {
        Self(_mm256_and_si256(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn xor(self, b: Self) -> Self {
        Self(_mm256_xor_si256(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn saturating_sub(self, b: Self) -> Self {
        Self(_mm256_subs_epu8(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn shr4(self) -> Self {
        Self(_mm256_srli_epi16(self.0, 4)).and(Self::splat(0xFF >> 4))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn prev1(self, prev: Self) -> Self {
        Self(_mm256_alignr_epi8(
            self.0,
            _mm256_permute2x128_si256(prev.0, self.0, 0x21),
            16 - 1,
        ))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn prev2(self, prev: Self) -> Self {
        Self(_mm256_alignr_epi8(
            self.0,
            _mm256_permute2x128_si256(prev.0, self.0, 0x21),
            16 - 2,
        ))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn prev3(self, prev: Self) -> Self {
        Self(_mm256_alignr_epi8(
            self.0,
            _mm256_permute2x128_si256(prev.0, self.0, 0x21),
            16 - 3,
        ))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn continuation_mask(self) -> Self {
        let other = Self::splat0();
        Self(_mm256_cmpgt_epi8(self.0, other.0))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn any_bit_set(self) -> bool {
        _mm256_testz_si256(self.0, self.0) != 1
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn is_ascii(self) -> bool {
        _mm256_movemask_epi8(self.0) == 0
    }
}

validator!("avx2", 32);
