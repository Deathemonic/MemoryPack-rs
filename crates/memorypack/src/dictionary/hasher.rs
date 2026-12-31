use std::hash::{BuildHasher, Hasher};
use std::ops::BitXor;

const FIB64: u64 = 0x9e37_79b9_7f4a_7c15;
const MIX64: u64 = 0x517c_c1b7_2722_0a95;

/// # Safety
/// For trusted keys only. Use `RandomState` for hash flooding resistance.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FastBuildHasher;

#[derive(Debug, Default, Clone, Copy)]
pub struct FastHasher(u64);

impl FastHasher {
    #[inline(always)]
    fn mix_word(&mut self, word: u64) {
        self.0 = self.0.rotate_left(5).bitxor(word).wrapping_mul(FIB64);
    }
}

impl BuildHasher for FastBuildHasher {
    type Hasher = FastHasher;

    #[inline(always)]
    fn build_hasher(&self) -> Self::Hasher { FastHasher(0) }
}

impl Hasher for FastHasher {
    #[inline(always)]
    fn finish(&self) -> u64 { self.0 >> 32 }

    #[inline(always)]
    fn write_u8(&mut self, value: u8) { self.mix_word(u64::from(value)); }

    #[inline(always)]
    fn write_u16(&mut self, value: u16) { self.mix_word(u64::from(value)); }

    #[inline(always)]
    fn write_u32(&mut self, value: u32) { self.mix_word(u64::from(value)); }

    #[inline(always)]
    fn write_u64(&mut self, value: u64) { self.mix_word(value); }

    #[inline(always)]
    fn write_u128(&mut self, value: u128) {
        self.mix_word(value as u64);
        self.mix_word((value >> 64) as u64);
    }

    #[inline(always)]
    fn write_usize(&mut self, value: usize) { self.mix_word(value as u64); }

    #[inline(always)]
    fn write_i8(&mut self, value: i8) { self.mix_word(u64::from(value as u8)); }

    #[inline(always)]
    fn write_i16(&mut self, value: i16) { self.mix_word(u64::from(value as u16)); }

    #[inline(always)]
    fn write_i32(&mut self, value: i32) { self.mix_word(u64::from(value as u32)); }

    #[inline(always)]
    fn write_i64(&mut self, value: i64) { self.mix_word(value as u64); }

    #[inline(always)]
    fn write_i128(&mut self, value: i128) { self.write_u128(value as u128); }

    #[inline(always)]
    fn write_isize(&mut self, value: isize) { self.mix_word(value as u64); }

    #[inline(always)]
    fn write(&mut self, bytes: &[u8]) {
        let mut state = self.0 ^ (bytes.len() as u64).wrapping_mul(MIX64);
        let (words, mut tail) = bytes.as_chunks::<8>();
        for &word in words {
            state = (state.rotate_left(5) ^ u64::from_ne_bytes(word)).wrapping_mul(MIX64);
        }

        if let Some((word, rest)) = tail.split_first_chunk() {
            state =
                (state.rotate_left(5) ^ u64::from(u32::from_ne_bytes(*word))).wrapping_mul(MIX64);
            tail = rest;
        }
        if let Some((word, rest)) = tail.split_first_chunk() {
            state =
                (state.rotate_left(5) ^ u64::from(u16::from_ne_bytes(*word))).wrapping_mul(MIX64);
            tail = rest;
        }
        if let [byte] = tail {
            state = (state.rotate_left(5) ^ u64::from(*byte)).wrapping_mul(MIX64);
        }

        self.0 = state;
    }
}
