use memmap2::Mmap;
use std::convert::TryFrom;

const DIR_HEADER_SIZE: usize = 16;
const DIR_ENTRY_SIZE: usize = 28;

pub struct FileListReader<'a> {
    str_mmap: &'a Mmap,
    dir_mmap: &'a Mmap,
    file_count: u32,
}

pub struct FileEntry<'a> {
    pub path: &'a str,
    pub mtime: u64,
    pub size: u64,
}

impl<'a> FileListReader<'a> {
    pub fn open(str_mmap: &'a Mmap, dir_mmap: &'a Mmap) -> Result<Self, &'static str> {
        if dir_mmap.len() < DIR_HEADER_SIZE {
            return Err("Directory file too short");
        }
        if &dir_mmap[0..8] != b"FILEDIR\0" {
            return Err("Invalid directory magic");
        }
        let version = u32::from_le_bytes([dir_mmap[8], dir_mmap[9], dir_mmap[10], dir_mmap[11]]);
        if version != 1 {
            return Err("Unsupported directory version");
        }
        let file_count = u32::from_le_bytes([dir_mmap[12], dir_mmap[13], dir_mmap[14], dir_mmap[15]]);

        let expected_size = DIR_HEADER_SIZE
            .checked_add((file_count as usize).checked_mul(DIR_ENTRY_SIZE).ok_or("Size overflow")?)
            .ok_or("Size overflow")?;
        if dir_mmap.len() < expected_size {
            return Err("Directory truncated");
        }

        Ok(Self { str_mmap, dir_mmap, file_count })
    }

    pub fn len(&self) -> usize {
        self.file_count as usize
    }

    pub fn is_empty(&self) -> bool {
        self.file_count == 0
    }

    /// Get a file entry by ID. Returns Err on out-of-bounds or corruption.
    pub fn get(&self, id: u32) -> Result<FileEntry<'a>, &'static str> {
        if id >= self.file_count {
            return Err("File ID out of range");
        }

        let entry_off = DIR_HEADER_SIZE + (id as usize) * DIR_ENTRY_SIZE;
        let e = &self.dir_mmap[entry_off..entry_off + DIR_ENTRY_SIZE];

        let str_offset = u64::from_le_bytes([e[0], e[1], e[2], e[3], e[4], e[5], e[6], e[7]]);
        let str_len = u32::from_le_bytes([e[8], e[9], e[10], e[11]]);
        let mtime = u64::from_le_bytes([e[12], e[13], e[14], e[15], e[16], e[17], e[18], e[19]]);
        let size = u64::from_le_bytes([e[20], e[21], e[22], e[23], e[24], e[25], e[26], e[27]]);

        let start = usize::try_from(str_offset).map_err(|_| "String offset overflow")?;
        let end = start.checked_add(str_len as usize).ok_or("String end overflow")?;
        if end > self.str_mmap.len() {
            return Err("String data out of bounds");
        }

        let path = std::str::from_utf8(&self.str_mmap[start..end])
            .map_err(|_| "Invalid UTF-8 in path")?;

        Ok(FileEntry { path, mtime, size })
    }
}
