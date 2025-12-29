use crate::layout::*;
use memmap2::Mmap;
use std::convert::TryFrom;

pub struct IndexReader<'a> {
    mmap: &'a Mmap,
}

impl<'a> IndexReader<'a> {
    /// Open and validate the index. Only validates directory bounds, not data region.
    /// Call `validate_deep()` for full integrity check (tests/debug only).
    pub fn open(mmap: &'a Mmap) -> Result<Self, &'static str> {
        if mmap.len() < DATA_REGION_START as usize {
            return Err("File too short for header+directory");
        }

        if &mmap[0..4] != b"TRIG" {
            return Err("Invalid Magic");
        }
        let version = u32::from_le_bytes([mmap[4], mmap[5], mmap[6], mmap[7]]);
        if version != 1 {
            return Err("Unsupported Version");
        }
        let slots = u32::from_le_bytes([mmap[8], mmap[9], mmap[10], mmap[11]]);
        if slots != SLOT_COUNT as u32 {
            return Err("Slot count mismatch");
        }
        let d_start = u32::from_le_bytes([mmap[12], mmap[13], mmap[14], mmap[15]]) as u64;
        if d_start != DATA_REGION_START {
            return Err("Corrupt Data Offset");
        }

        // Directory-only validation: bounds checks without touching data region
        let total_len_u64 = mmap.len() as u64;
        let mut cursor = HEADER_SIZE;

        for _ in 0..SLOT_COUNT {
            if cursor.checked_add(SLOT_SIZE).map_or(true, |c| c > mmap.len()) {
                return Err("Truncated Directory");
            }

            let offset = u64::from_le_bytes(mmap[cursor..cursor + 8].try_into().unwrap());
            let len_u64 = u32::from_le_bytes(mmap[cursor + 8..cursor + 12].try_into().unwrap()) as u64;
            let count = u32::from_le_bytes(mmap[cursor + 12..cursor + 16].try_into().unwrap());
            cursor += SLOT_SIZE;

            if count == 0 {
                // Empty slots must be fully zeroed
                if offset != 0 || len_u64 != 0 {
                    return Err("Non-zero data in empty slot");
                }
                continue;
            }

            // Minimum: 8-byte block header + at least 1 byte payload
            if len_u64 < 9 {
                return Err("Invalid Slot: len < 9 with count > 0");
            }

            // Bounds check only - NO data region access
            let end = DATA_REGION_START
                .checked_add(offset)
                .and_then(|x| x.checked_add(len_u64))
                .ok_or("Slot offset arithmetic overflow")?;

            if end > total_len_u64 {
                return Err("Slot points beyond EOF");
            }
        }

        Ok(Self { mmap })
    }

    /// Optional deep validation to verify block headers.
    /// This pages in the start of every non-empty slot.
    /// Use in tests, debug builds, or CLI "check index" commands.
    pub fn validate_deep(&self) -> Result<(), &'static str> {
        for idx in 0..SLOT_COUNT {
            let slot = self.get_slot(idx).ok_or("Invalid slot index")?;
            if slot.count == 0 { continue; }

            let abs_start_u64 = DATA_REGION_START + slot.offset;
            let abs_start = usize::try_from(abs_start_u64).map_err(|_| "Address overflow")?;
            let slot_len = slot.len_bytes as usize;

            if abs_start.checked_add(8).map_or(true, |x| x > self.mmap.len()) {
                return Err("Slot start exceeds file bounds");
            }

            let h = &self.mmap[abs_start..abs_start + 8];
            let _max_doc = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
            let block_len = u16::from_le_bytes([h[4], h[5]]) as usize;
            let block_count = u16::from_le_bytes([h[6], h[7]]);

            if block_count == 0 || block_count > 128 {
                return Err("Invalid first block count");
            }
            if block_len == 0 {
                return Err("Invalid first block len");
            }
            if 8usize.checked_add(block_len).map_or(true, |need| need > slot_len) {
                return Err("First block header claims payload beyond slot length");
            }
        }
        Ok(())
    }

    pub fn get_slot(&self, idx: usize) -> Option<TrigramSlot> {
        if idx >= SLOT_COUNT {
            return None;
        }
        let start = HEADER_SIZE + idx * SLOT_SIZE;
        let slice = &self.mmap[start..start + 16];
        Some(TrigramSlot {
            offset: u64::from_le_bytes(slice[0..8].try_into().unwrap()),
            len_bytes: u32::from_le_bytes(slice[8..12].try_into().unwrap()),
            count: u32::from_le_bytes(slice[12..16].try_into().unwrap()),
        })
    }

    /// Get the data slice for a slot. Returns Err on corruption/overflow.
    pub fn get_data_slice(&self, slot: TrigramSlot) -> Result<&[u8], &'static str> {
        if slot.count == 0 {
            return Ok(&[]);
        }

        let start_u64 = DATA_REGION_START.checked_add(slot.offset).ok_or("Offset overflow")?;
        let end_u64 = start_u64.checked_add(slot.len_bytes as u64).ok_or("Len overflow")?;

        let start = usize::try_from(start_u64).map_err(|_| "Offset exceeds addr space")?;
        let end = usize::try_from(end_u64).map_err(|_| "End exceeds addr space")?;

        if end > self.mmap.len() || start > end {
            return Err("Slice out of bounds");
        }
        Ok(&self.mmap[start..end])
    }
}
