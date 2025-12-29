pub const HEADER_SIZE: usize = 16;
pub const SLOT_SIZE: usize = 16;
pub const SLOT_COUNT: usize = 17_576; // 26^3

// Header (16) + Directory (17576 * 16)
pub const DATA_REGION_START: u64 = (HEADER_SIZE + (SLOT_COUNT * SLOT_SIZE)) as u64;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrigramSlot {
    pub offset: u64,      // Relative to DATA_REGION_START
    pub len_bytes: u32,   // Length of payload
    pub count: u32,       // Document count (selectivity)
}
