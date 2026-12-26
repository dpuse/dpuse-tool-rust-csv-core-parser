//! An estimate of how many distinct values have been seen, as `distinctSketch.ts` keeps it, in a fixed 4 KB however
//! many there are (HyperLogLog). Each value's hash picks one register, and the register keeps the longest run of
//! leading zero bits any of its values' hashes had. Long runs are rare, so the registers together show how many
//! distinct values there must have been, to within about 2%. A value seen again changes nothing, and two sketches join
//! by taking the larger of each register. The hashes are the TypeScript's, so both give the same estimate.

use super::javascript::{code_points_by_place, round};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

pub(super) struct DistinctSketch {
    registers: Box<[u8; REGISTER_COUNT]>,
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

const REGISTER_BIT_COUNT: u32 = 12;
const REGISTER_COUNT: usize = 1 << REGISTER_BIT_COUNT;
const RANK_BIT_COUNT: u32 = 32 - REGISTER_BIT_COUNT; // The bits of a hash left over once its register is chosen.
const BIAS_CORRECTION: f64 = 0.7213 / (1.0 + 1.079 / REGISTER_COUNT as f64); // The constant the method gives for this many registers.
const SMALL_ESTIMATE_LIMIT: f64 = 2.5 * REGISTER_COUNT as f64; // Below this the count of empty registers gives a closer estimate.

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

impl DistinctSketch {
    pub(super) fn new() -> DistinctSketch {
        DistinctSketch { registers: Box::new([0; REGISTER_COUNT]) }
    }

    /// A number is added by its value, not its text, which counts a number written two ways, such as '1' and '1.0',
    /// once.
    pub(super) fn add_number(&mut self, value: f64) {
        self.add_hash(hash_number(value));
    }

    pub(super) fn add_text(&mut self, value: &str) {
        self.add_hash(hash_text(value));
    }

    fn add_hash(&mut self, hash: u32) {
        let register = (hash >> RANK_BIT_COUNT) as usize;
        let rank = ((hash << REGISTER_BIT_COUNT) | (1 << (REGISTER_BIT_COUNT - 1))).leading_zeros() as u8 + 1; // The set bit ends the run when every left-over bit is zero.
        if rank > self.registers[register] {
            self.registers[register] = rank;
        }
    }
}

/// The distinct values of several sketches together, counting a value in more than one of them once.
pub(super) fn estimate_distinct_count(sketches: &[&DistinctSketch]) -> u64 {
    if sketches.is_empty() {
        return 0;
    }
    let mut inverse_sum = 0.0;
    let mut empty_register_count = 0;
    for register in 0..REGISTER_COUNT {
        let rank = sketches.iter().map(|sketch| sketch.registers[register]).max().unwrap_or(0);
        inverse_sum += 2.0_f64.powi(-i32::from(rank));
        if rank == 0 {
            empty_register_count += 1;
        }
    }
    let estimate = (BIAS_CORRECTION * REGISTER_COUNT as f64 * REGISTER_COUNT as f64) / inverse_sum;
    let is_small = estimate <= SMALL_ESTIMATE_LIMIT && empty_register_count > 0;
    round(if is_small { REGISTER_COUNT as f64 * (REGISTER_COUNT as f64 / f64::from(empty_register_count)).ln() } else { estimate }) as u64
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// A 32-bit hash (FNV-1a, then the last step of MurmurHash3), whose bits are spread evenly enough for the estimate.
fn hash_text(text: &str) -> u32 {
    mix_hash(code_points_by_place(text).fold(0x811C_9DC5, |hash: u32, code_point| (hash ^ code_point).wrapping_mul(0x0100_0193)))
}

// The two halves of the number's 64 bits, mixed the same way.
fn hash_number(value: f64) -> u32 {
    let bits = value.to_bits();
    mix_hash(((bits as u32) ^ 0x811C_9DC5).wrapping_mul(0x0100_0193) ^ (bits >> 32) as u32)
}

fn mix_hash(start_hash: u32) -> u32 {
    let mut hash = start_hash;
    hash ^= hash >> 16;
    hash = hash.wrapping_mul(0x85EB_CA6B);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(0xC2B2_AE35);
    hash ^ (hash >> 16)
}
