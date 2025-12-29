pub struct BlockPostingIter<'a> {
    raw: &'a [u8],
    block_end: usize,
    block_max: u32,
    items_in_block: u16,
    payload_cur: usize,
    last_doc: u32,
    current: Option<u32>,
    total_left: u32,
}

impl<'a> BlockPostingIter<'a> {
    pub fn new(raw: &'a [u8], total_count: u32) -> Self {
        let mut it = Self {
            raw,
            block_end: 0,
            block_max: 0,
            items_in_block: 0,
            payload_cur: 0,
            last_doc: 0,
            current: None,
            total_left: total_count,
        };
        if it.load_next_block() {
            it.decode_next_micro();
        }
        it
    }

    fn load_next_block(&mut self) -> bool {
        let start = self.block_end;

        if start.checked_add(8).map_or(true, |x| x > self.raw.len()) {
            self.current = None;
            return false;
        }

        let max_doc = u32::from_le_bytes([
            self.raw[start],
            self.raw[start + 1],
            self.raw[start + 2],
            self.raw[start + 3],
        ]);
        let len = u16::from_le_bytes([self.raw[start + 4], self.raw[start + 5]]) as usize;
        let count = u16::from_le_bytes([self.raw[start + 6], self.raw[start + 7]]);

        // Validate block header
        if count == 0 || count > 128 {
            self.current = None;
            return false;
        }
        if len == 0 {
            self.current = None;
            return false;
        }

        let payload_start = start + 8;
        let payload_end = match payload_start.checked_add(len) {
            Some(e) if e <= self.raw.len() => e,
            _ => {
                self.current = None;
                return false;
            }
        };

        self.block_max = max_doc;
        self.items_in_block = count;
        self.payload_cur = payload_start;
        self.block_end = payload_end;
        self.last_doc = 0;
        self.current = None;
        true
    }

    /// Decode the next value.
    /// CRITICAL: Sets self.current = None on ALL failure paths to prevent livelock.
    fn decode_next_micro(&mut self) -> Option<u32> {
        if self.items_in_block == 0 {
            if !self.load_next_block() {
                self.current = None;
                return None;
            }
        }

        if self.payload_cur >= self.block_end {
            self.current = None;
            return None;
        }

        let (delta, len) = match decode_varint_u32_limited(self.raw, self.payload_cur, self.block_end) {
            Some(v) => v,
            None => {
                self.current = None;
                return None;
            }
        };
        
        self.payload_cur = match self.payload_cur.checked_add(len) {
            Some(v) => v,
            None => {
                self.current = None;
                return None;
            }
        };
        
        let val = match self.last_doc.checked_add(delta) {
            Some(v) => v,
            None => {
                self.current = None;
                return None;
            }
        };

        // Integrity: values must not exceed the block max
        if val > self.block_max {
            self.current = None;
            return None;
        }

        self.last_doc = val;
        self.items_in_block -= 1;
        self.total_left = self.total_left.saturating_sub(1);
        self.current = Some(val);
        Some(val)
    }

    pub fn current(&self) -> Option<u32> {
        self.current
    }

    pub fn estimate_remaining(&self) -> u32 {
        self.total_left
    }

    /// Advance to first doc >= target. Returns that doc or None if exhausted.
    pub fn advance_to(&mut self, target: u32) -> Option<u32> {
        if let Some(cur) = self.current {
            if cur >= target {
                return Some(cur);
            }
        }

        // Skip entire blocks where block_max < target
        while self.block_max < target {
            self.total_left = self.total_left.saturating_sub(self.items_in_block as u32);
            if !self.load_next_block() {
                return None;
            }
        }

        // Decode first doc in this block, then scan
        let mut cur = self.decode_next_micro()?;
        while cur < target {
            cur = self.decode_next_micro()?;
        }
        Some(cur)
    }
}

/// Decode a u32 varint with overflow protection.
/// Rejects values > u32::MAX via the shift==28 guard.
#[inline(always)]
fn decode_varint_u32_limited(data: &[u8], mut cur: usize, end: usize) -> Option<(u32, usize)> {
    let start = cur;
    let mut x: u32 = 0;
    let mut shift: u32 = 0;

    // u32 varints are at most 5 bytes
    for _ in 0..5 {
        if cur >= end { return None; }
        let b = data[cur];
        cur += 1;

        // Overflow guard: on the last possible chunk (shift 28), only 4 bits are allowed
        if shift == 28 && (b & 0xF0) != 0 {
            return None;
        }

        x |= ((b & 0x7F) as u32) << shift;

        if (b & 0x80) == 0 {
            return Some((x, cur - start));
        }
        shift += 7;
    }

    None
}
