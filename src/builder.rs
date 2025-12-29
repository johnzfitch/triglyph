use crate::layout::*;
use crate::trigram_gate::PresenceBitset;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

struct IndexTransaction {
    tmp: PathBuf,
    committed: bool,
}

impl IndexTransaction {
    fn new(dest: &Path) -> Self {
        Self {
            tmp: dest.with_extension("tmp"),
            committed: false,
        }
    }

    fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for IndexTransaction {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.tmp);
        }
    }
}

fn persist(tmp: &Path, dest: &Path) -> io::Result<()> {
    if cfg!(target_os = "windows") && dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(tmp, dest)
}

pub fn build_atomic_index(
    dest: &Path,
    map: &HashMap<u32, Vec<u32>>,
    to_slot_fn: impl Fn(u32) -> Option<usize>,
) -> io::Result<()> {
    let mut txn = IndexTransaction::new(dest);

    // Presence bitset - will be populated only for non-empty slots
    let mut presence = PresenceBitset::new(SLOT_COUNT as u32);

    {
        let mut f = File::create(&txn.tmp)?;
        f.set_len(DATA_REGION_START)?;
        f.seek(SeekFrom::Start(DATA_REGION_START))?;

        let mut w = BufWriter::new(f);
        
        // Empty slot invariant: reader requires { offset: 0, len_bytes: 0, count: 0 }
        let mut slots = vec![TrigramSlot::default(); SLOT_COUNT];

        let mut pos = DATA_REGION_START;

        let mut keys: Vec<u32> = map.keys().cloned().collect();
        keys.sort_unstable();

        for key in keys {
            let Some(idx) = to_slot_fn(key) else { continue; };
            
            // Bounds check
            if idx >= SLOT_COUNT {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "slot_fn returned out-of-range index",
                ));
            }
            
            // CRITICAL: Collision detection - prevents silent corruption
            if slots[idx].count != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "slot collision: multiple trigrams mapped to same index",
                ));
            }

            let docs = &map[&key];
            if docs.is_empty() {
                continue;
            }

            // CRITICAL: Set presence only for non-empty slots (after empty check)
            presence.set(idx as u32);

            let mut sorted = docs.clone();
            sorted.sort_unstable();
            sorted.dedup();

            let start = pos;
            let mut total: u32 = 0;

            for chunk in sorted.chunks(128) {
                let max = *chunk.last().unwrap();
                let cnt = chunk.len() as u16;

                let mut buf = Vec::with_capacity(chunk.len() * 4);
                let mut last: u32 = 0;

                for &id in chunk {
                    let delta = id.checked_sub(last).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "Unsorted input")
                    })?;
                    encode_varint(delta, &mut buf);
                    last = id;
                }

                if buf.len() > u16::MAX as usize {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Block payload overflow",
                    ));
                }

                // Block header [max:4][len:2][count:2]
                w.write_all(&max.to_le_bytes())?;
                w.write_all(&(buf.len() as u16).to_le_bytes())?;
                w.write_all(&cnt.to_le_bytes())?;
                w.write_all(&buf)?;

                let inc = 8u64
                    .checked_add(buf.len() as u64)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "File size overflow"))?;
                pos = pos.checked_add(inc).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "File size overflow")
                })?;

                total = total
                    .checked_add(cnt as u32)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Count overflow"))?;
            }

            let len64 = pos - start;
            if len64 > u32::MAX as u64 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "Slot overflow"));
            }

            slots[idx] = TrigramSlot {
                offset: start - DATA_REGION_START,
                len_bytes: len64 as u32,
                count: total,
            };
        }

        w.flush()?;
        let mut f = w.into_inner()?;

        f.seek(SeekFrom::Start(0))?;
        let mut w = BufWriter::new(f);

        // Header (16 bytes)
        w.write_all(b"TRIG")?;
        w.write_all(&1u32.to_le_bytes())?;
        w.write_all(&(SLOT_COUNT as u32).to_le_bytes())?;
        w.write_all(&(DATA_REGION_START as u32).to_le_bytes())?;

        // Slots (16 bytes each)
        for s in &slots {
            w.write_all(&s.offset.to_le_bytes())?;
            w.write_all(&s.len_bytes.to_le_bytes())?;
            w.write_all(&s.count.to_le_bytes())?;
        }

        w.flush()?;
        w.into_inner()?.sync_all()?;
    }

    persist(&txn.tmp, dest)?;
    txn.commit();

    // Save presence bitset sidecar - propagate errors
    let presence_path = dest.with_extension("tri.presence");
    presence.save(&presence_path)?;

    // Unix durability: sync parent directory
    #[cfg(target_family = "unix")]
    if let Some(parent) = dest.parent() {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }

    Ok(())
}

fn encode_varint(mut x: u32, out: &mut Vec<u8>) {
    while x >= 0x80 {
        out.push(((x as u8) & 0x7F) | 0x80);
        x >>= 7;
    }
    out.push(x as u8);
}
