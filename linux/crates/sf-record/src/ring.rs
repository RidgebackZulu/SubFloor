//! The pre-roll: a ring of the newest frames, addressed by absolute frame number, so a recording
//! can start back in time and the writer can trail behind the producer.

pub struct Ring {
    buf: Vec<u8>,
    frame_bytes: usize,
    capacity: u64,
    /// Frames pushed since the ring was made.
    head: u64,
}

impl Ring {
    /// `capacity` frames of `frame_bytes`. The memory is only touched as frames arrive.
    pub fn new(capacity: u64, frame_bytes: usize) -> Self {
        let capacity = capacity.max(1);
        Self { buf: vec![0; capacity as usize * frame_bytes], frame_bytes, capacity, head: 0 }
    }

    pub fn head(&self) -> u64 {
        self.head
    }

    pub fn capacity(&self) -> u64 {
        self.capacity
    }

    pub fn frame_bytes(&self) -> usize {
        self.frame_bytes
    }

    /// The oldest frame still held.
    pub fn oldest(&self) -> u64 {
        self.head.saturating_sub(self.capacity)
    }

    /// Appends whole frames.
    pub fn push(&mut self, bytes: &[u8]) {
        let fb = self.frame_bytes;
        let frames = (bytes.len() / fb) as u64;
        // Only the newest `capacity` frames can be kept.
        let skip = frames.saturating_sub(self.capacity);
        let mut src = &bytes[(skip as usize) * fb..(frames as usize) * fb];
        self.head += skip;
        while !src.is_empty() {
            let at = (self.head % self.capacity) as usize;
            let n = (self.capacity as usize - at).min(src.len() / fb);
            self.buf[at * fb..(at + n) * fb].copy_from_slice(&src[..n * fb]);
            src = &src[n * fb..];
            self.head += n as u64;
        }
    }

    /// Appends frames `from..from + n` to `out`. They must be held.
    pub fn copy(&self, from: u64, n: u64, out: &mut Vec<u8>) {
        assert!(from >= self.oldest() && from + n <= self.head, "frames {from}+{n} not held");
        let fb = self.frame_bytes;
        let mut f = from;
        let end = from + n;
        while f < end {
            let at = (f % self.capacity) as usize;
            let k = ((self.capacity as usize - at) as u64).min(end - f) as usize;
            out.extend_from_slice(&self.buf[at * fb..(at + k) * fb]);
            f += k as u64;
        }
    }

    /// Calls `edit(frame, bytes)` for each held frame in `from..to`.
    pub fn edit(&mut self, from: u64, to: u64, mut edit: impl FnMut(u64, &mut [u8])) {
        let fb = self.frame_bytes;
        for f in from.max(self.oldest())..to.min(self.head) {
            let at = (f % self.capacity) as usize;
            edit(f, &mut self.buf[at * fb..(at + 1) * fb]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_frames_across_the_wrap() {
        let mut r = Ring::new(5, 2);
        let frames = |a: u8, b: u8| (a..b).flat_map(|v| [v, v]).collect::<Vec<u8>>();
        r.push(&frames(0, 3));
        r.push(&frames(3, 8));
        assert_eq!((r.head(), r.oldest()), (8, 3));
        let mut out = Vec::new();
        r.copy(3, 5, &mut out);
        assert_eq!(out, frames(3, 8));
        r.push(&frames(8, 20));
        assert_eq!((r.head(), r.oldest()), (20, 15));
        out.clear();
        r.copy(16, 4, &mut out);
        assert_eq!(out, frames(16, 20));
        r.edit(17, 19, |_, b| b.fill(0));
        out.clear();
        r.copy(16, 4, &mut out);
        assert_eq!(out, [16, 16, 0, 0, 0, 0, 19, 19]);
    }
}
