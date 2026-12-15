#[allow(dead_code)]
mod tables;

#[allow(unused_macros)]
macro_rules! validator {
    ($feature:literal, $width:literal) => {
        use super::tables::*;

        const LIMIT: [u8; $width] = {
            let mut bytes = [255; $width];
            bytes[$width - 3] = 0xef;
            bytes[$width - 2] = 0xdf;
            bytes[$width - 1] = 0xbf;
            bytes
        };

        #[inline]
        fn load(block: &[u8; 64]) -> [V; 64 / $width] {
            unsafe { block.as_ptr().cast::<[V; 64 / $width]>().read_unaligned() }
        }

        #[inline]
        #[target_feature(enable = $feature)]
        fn ascii(vectors: [V; 64 / $width]) -> bool {
            let mut combined = vectors[0];
            for v in &vectors[1..] {
                combined = combined.or(*v);
            }
            combined.is_ascii()
        }

        #[target_feature(enable = $feature)]
        pub(super) fn valid(input: &[u8]) -> bool {
            let limit = unsafe { std::mem::transmute::<[u8; $width], V>(LIMIT) };
            let mut previous = V::splat0();
            let mut pending = V::splat0();
            let (mut blocks, rest) = input.as_chunks::<64>();

            while let Some((block, remaining)) = blocks.split_first() {
                if !ascii(load(block)) {
                    break;
                }
                blocks = remaining;
            }
            if blocks.is_empty() && rest.is_ascii() {
                return true;
            }

            let mut tail = [0u8; 64];
            tail[..rest.len()].copy_from_slice(rest);
            for block in blocks.iter().chain((!rest.is_empty()).then_some(&tail)) {
                let vectors = load(block);
                if ascii(vectors) {
                    if pending.any_bit_set() {
                        return false;
                    }
                    previous = V::splat0();
                    continue;
                }

                let mut errors = V::splat0();
                for current in vectors {
                    let prev1 = current.prev1(previous);
                    let pairs = prev1
                        .shr4()
                        .lookup(PREV_HIGH)
                        .and(prev1.and(V::splat(15)).lookup(PREV_LOW))
                        .and(current.shr4().lookup(CURRENT_HIGH));
                    let third = current.prev2(previous).saturating_sub(V::splat(0xdf));
                    let fourth = current.prev3(previous).saturating_sub(V::splat(0xef));
                    let required = third.or(fourth).continuation_mask().and(V::splat(128));
                    errors = errors.or(required.xor(pairs));
                    previous = current;
                }
                if errors.any_bit_set() {
                    return false;
                }
                pending = previous.saturating_sub(limit);
            }
            !pending.any_bit_set()
        }
    };
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod avx2;
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
mod neon;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod simd128;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod sse42;

#[inline]
fn validated(input: &[u8]) -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if is_x86_feature_detected!("avx2") {
            return unsafe { avx2::valid(input) };
        }
        if is_x86_feature_detected!("sse4.2") {
            return unsafe { sse42::valid(input) };
        }
    }
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        neon::valid(input)
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        simd128::valid(input)
    }
    #[cfg(not(any(
        all(target_arch = "aarch64", target_feature = "neon"),
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        let _ = input;
        false
    }
}

#[inline]
pub(crate) fn from_utf8(input: &[u8]) -> Result<&str, std::str::Utf8Error> {
    if input.len() < 64 || !validated(input) {
        return std::str::from_utf8(input);
    }
    Ok(unsafe { std::str::from_utf8_unchecked(input) })
}
