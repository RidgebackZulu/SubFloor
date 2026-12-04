//! The C interface to the vendored ft8_lib (Sources/CFT8/include/cft8.h).

use std::os::raw::{c_char, c_float, c_int};

pub const TONE_COUNT: usize = 79;
pub const CODEWORD_BITS: usize = 174;
pub const TEXT_CAPACITY: usize = 35;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Message {
    pub tones: [u8; TONE_COUNT],
    pub text: [c_char; TEXT_CAPACITY],
}

impl Default for Message {
    fn default() -> Self {
        Self { tones: [0; TONE_COUNT], text: [0; TEXT_CAPACITY] }
    }
}

impl Message {
    pub fn text(&self) -> String {
        let bytes: Vec<u8> = self.text.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
        String::from_utf8_lossy(&bytes).trim().to_string()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Candidate {
    pub frequency_hz: c_float,
    pub start_seconds: c_float,
    pub score: c_int,
}

#[repr(C)]
pub struct Slot {
    _private: [u8; 0],
}

unsafe extern "C" {
    pub fn cft8_slot_analyse(
        samples: *const c_float,
        num_samples: c_int,
        sample_rate: c_int,
        f_min_hz: c_float,
        f_max_hz: c_float,
        max_candidates: c_int,
        min_score: c_int,
    ) -> *mut Slot;
    pub fn cft8_slot_free(slot: *mut Slot);
    pub fn cft8_slot_candidate_count(slot: *const Slot) -> c_int;
    pub fn cft8_slot_candidate(slot: *const Slot, index: c_int) -> Candidate;
    pub fn cft8_slot_decode(slot: *const Slot, index: c_int, max_iterations: c_int, message: *mut Message) -> c_int;
    pub fn cft8_decode_soft_bits(soft_bits: *const c_float, max_iterations: c_int, message: *mut Message) -> c_int;
    pub fn cft8_encode(text: *const c_char, tones: *mut u8) -> c_int;
}

/// ft8_lib's analysis of one slot, freed when dropped.
pub struct SlotAnalysis(*mut Slot);

impl SlotAnalysis {
    pub fn new(samples: &[f32], rate: i32, f_min: f32, f_max: f32, max_candidates: i32, min_score: i32) -> Option<Self> {
        // SAFETY: the pointer and length describe `samples`; ft8_lib only reads them.
        let p = unsafe { cft8_slot_analyse(samples.as_ptr(), samples.len() as c_int, rate, f_min, f_max, max_candidates, min_score) };
        (!p.is_null()).then_some(Self(p))
    }

    pub fn candidates(&self) -> usize {
        // SAFETY: self.0 is a live slot.
        unsafe { cft8_slot_candidate_count(self.0) as usize }
    }

    pub fn candidate(&self, i: usize) -> Candidate {
        // SAFETY: out-of-range indices return a zero candidate.
        unsafe { cft8_slot_candidate(self.0, i as c_int) }
    }

    /// ft8_lib's own decode of candidate `i`.
    pub fn decode(&self, i: usize, iterations: i32) -> Option<Message> {
        let mut m = Message::default();
        // SAFETY: `m` is a valid out-parameter.
        (unsafe { cft8_slot_decode(self.0, i as c_int, iterations, &mut m) } == 1).then_some(m)
    }
}

impl Drop for SlotAnalysis {
    fn drop(&mut self) {
        // SAFETY: allocated by cft8_slot_analyse, freed once.
        unsafe { cft8_slot_free(self.0) }
    }
}

// SAFETY: the slot is owned and not shared; ft8_lib's calls on it are reentrant.
unsafe impl Send for SlotAnalysis {}

/// Belief-propagation decode of 174 soft bits (log p(1)/p(0)).
pub fn decode_soft_bits(bits: &[f32; CODEWORD_BITS], iterations: i32) -> Option<Message> {
    let mut m = Message::default();
    // SAFETY: 174 floats in, a valid out-parameter.
    (unsafe { cft8_decode_soft_bits(bits.as_ptr(), iterations, &mut m) } == 1).then_some(m)
}

/// The 79 channel tones of `text`, if ft8_lib can pack it.
pub fn encode(text: &str) -> Option<[u8; TONE_COUNT]> {
    if text.len() >= TEXT_CAPACITY {
        return None;
    }
    let c = std::ffi::CString::new(text).ok()?;
    let mut tones = [0u8; TONE_COUNT];
    // SAFETY: a NUL-terminated string and 79 bytes out.
    (unsafe { cft8_encode(c.as_ptr(), tones.as_mut_ptr()) } == 1).then_some(tones)
}
