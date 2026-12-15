use std::arch::aarch64::*;
#[derive(Clone, Copy)]
#[repr(transparent)]
struct V(uint8x16_t);
impl V {
    #[inline]
    #[target_feature(enable = "neon")]
    fn lookup(self, bytes: [u8; 16]) -> Self {
        let table = unsafe { std::mem::transmute::<[u8; 16], uint8x16_t>(bytes) };
        Self(vqtbl1q_u8(table, self.0))
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn splat(val: u8) -> Self {
        Self(vmovq_n_u8(val))
    }

    #[inline]
    #[allow(clippy::cast_possible_wrap)]
    #[target_feature(enable = "neon")]
    fn splat0() -> Self {
        Self(vdupq_n_u8(0))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn or(self, b: Self) -> Self {
        Self(vorrq_u8(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn and(self, b: Self) -> Self {
        Self(vandq_u8(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn xor(self, b: Self) -> Self {
        Self(veorq_u8(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn saturating_sub(self, b: Self) -> Self {
        Self(vqsubq_u8(self.0, b.0))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn shr4(self) -> Self {
        Self(vshrq_n_u8(self.0, 4))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn prev1(self, prev: Self) -> Self {
        Self(vextq_u8(prev.0, self.0, 16 - 1))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn prev2(self, prev: Self) -> Self {
        Self(vextq_u8(prev.0, self.0, 16 - 2))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn prev3(self, prev: Self) -> Self {
        Self(vextq_u8(prev.0, self.0, 16 - 3))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn continuation_mask(self) -> Self {
        let other = Self::splat0();
        Self(vcgtq_u8(self.0, other.0))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn any_bit_set(self) -> bool {
        vmaxvq_u8(self.0) != 0
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn is_ascii(self) -> bool {
        vmaxvq_u8(self.0) < 0b1000_0000_u8
    }
}

validator!("neon", 16);
