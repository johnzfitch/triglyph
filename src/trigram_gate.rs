use std::fs::{self, File};
use std::io;
use std::path::Path;

pub trait TrigramGate: Send + Sync {
    fn contains(&self, t: u32) -> bool;
}

#[derive(Clone)]
pub struct PresenceBitset {
    bits: Vec<u64>,
    space: u32,
}

impl PresenceBitset {
    pub fn new(space: u32) -> Self {
        let words = ((space as usize) + 63) / 64;
        Self { bits: vec![0u64; words], space }
    }

    pub fn set(&mut self, t: u32) {
        if t >= self.space { return; }
        let idx = t as usize;
        self.bits[idx / 64] |= 1u64 << (idx % 64);
    }

    pub fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let mut out = Vec::with_capacity(16 + self.bits.len() * 8);
        out.extend_from_slice(b"TRIPRES\0");
        out.extend_from_slice(&self.space.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // reserved
        for &w in &self.bits {
            out.extend_from_slice(&w.to_le_bytes());
        }
        
        fs::write(path.as_ref(), &out)?;
        
        // FIX: Sync the sidecar for durability
        let file = File::open(path)?;
        file.sync_all()?;
        
        Ok(())
    }

    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        let data = fs::read(path)?;
        if data.len() < 16 || &data[0..8] != b"TRIPRES\0" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad presence magic"));
        }
        let space = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
        let bits_bytes = data.len() - 16;
        if bits_bytes % 8 != 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "presence bits misaligned"));
        }
        let words = bits_bytes / 8;
        let mut bits = Vec::with_capacity(words);
        for i in 0..words {
            let off = 16 + i * 8;
            bits.push(u64::from_le_bytes([
                data[off], data[off + 1], data[off + 2], data[off + 3],
                data[off + 4], data[off + 5], data[off + 6], data[off + 7],
            ]));
        }
        Ok(Self { bits, space })
    }
}

impl TrigramGate for PresenceBitset {
    #[inline]
    fn contains(&self, t: u32) -> bool {
        if t >= self.space { return false; }
        let idx = t as usize;
        ((self.bits[idx / 64] >> (idx % 64)) & 1) != 0
    }
}
