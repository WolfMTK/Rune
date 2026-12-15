use std::arch::wasm32::*;
#[derive(Clone, Copy)]
#[repr(transparent)]
struct V(v128);
impl V {
    #[inline]
    #[target_feature(enable = "simd128")]
    fn lookup(self, bytes: [u8; 16]) -> Self {
        let table = unsafe { std::mem::transmute::<[u8; 16], v128>(bytes) };
        Self(u8x16_swizzle(table, self.0))
    }
    #[inline]
    #[target_feature(enable = "simd128")]
    fn splat(val: u8) -> Self {
        Self(u8x16_splat(val))
    }

    #[inline]
    #[allow(clippy::cast_possible_wrap)]
    #[target_feature(enable = "simd128")]
    fn splat0() -> Self {
        Self(u8x16(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn or(self, b: Self) -> Self {
        Self(v128_or(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn and(self, b: Self) -> Self {
        Self(v128_and(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn xor(self, b: Self) -> Self {
        Self(v128_xor(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn saturating_sub(self, b: Self) -> Self {
        Self(u8x16_sub_sat(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn shr4(self) -> Self {
        Self(u8x16_shr(self.0, 4))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn prev1(self, prev: Self) -> Self {
        Self(u8x16_shuffle::<
            15,
            16,
            17,
            18,
            19,
            20,
            21,
            22,
            23,
            24,
            25,
            26,
            27,
            28,
            29,
            30,
        >(prev.0, self.0))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn prev2(self, prev: Self) -> Self {
        Self(u8x16_shuffle::<
            14,
            15,
            16,
            17,
            18,
            19,
            20,
            21,
            22,
            23,
            24,
            25,
            26,
            27,
            28,
            29,
        >(prev.0, self.0))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn prev3(self, prev: Self) -> Self {
        Self(u8x16_shuffle::<
            13,
            14,
            15,
            16,
            17,
            18,
            19,
            20,
            21,
            22,
            23,
            24,
            25,
            26,
            27,
            28,
        >(prev.0, self.0))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn continuation_mask(self) -> Self {
        let other = Self::splat0();
        Self(u8x16_gt(self.0, other.0))
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn any_bit_set(self) -> bool {
        v128_any_true(self.0)
    }

    #[inline]
    #[target_feature(enable = "simd128")]
    fn is_ascii(self) -> bool {
        u8x16_all_true(u8x16_lt(self.0, u8x16_splat(0b1000_0000_u8)))
    }
}

validator!("simd128", 16);
