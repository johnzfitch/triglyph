use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

pub struct IndexedFile {
    pub path: String,
    pub mtime: u64,
    pub size: u64,
}

struct FileListTransaction {
    str_tmp: PathBuf,
    dir_tmp: PathBuf,
    committed: bool,
}

impl FileListTransaction {
    fn new(str_path: &Path, dir_path: &Path) -> Self {
        Self {
            str_tmp: str_path.with_extension("str.tmp"),
            dir_tmp: dir_path.with_extension("dir.tmp"),
            committed: false,
        }
    }

    fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for FileListTransaction {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.str_tmp);
            let _ = fs::remove_file(&self.dir_tmp);
        }
    }
}

fn persist(tmp: &Path, dest: &Path) -> io::Result<()> {
    if cfg!(target_os = "windows") && dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(tmp, dest)
}

/// Build the file list atomically using tmp files and rename.
/// Creates two files:
/// - str_path: concatenated UTF-8 paths (string table)
/// - dir_path: fixed-width directory entries
pub fn build_file_list(
    str_path: &Path,
    dir_path: &Path,
    files: &[IndexedFile],
) -> io::Result<()> {
    let mut txn = FileListTransaction::new(str_path, dir_path);

    {
        let str_file = File::create(&txn.str_tmp)?;
        let dir_file = File::create(&txn.dir_tmp)?;
        
        let mut str_writer = BufWriter::new(str_file);
        let mut dir_writer = BufWriter::new(dir_file);

        // Write directory header
        dir_writer.write_all(b"FILEDIR\0")?;
        dir_writer.write_all(&1u32.to_le_bytes())?;  // version
        dir_writer.write_all(&(files.len() as u32).to_le_bytes())?;

        // Stream both files together - no intermediate Vec needed
        let mut str_offset: u64 = 0;
        for f in files {
            let bytes = f.path.as_bytes();
            let str_len = bytes.len() as u32;
            
            // Write path to string table
            str_writer.write_all(bytes)?;
            
            // Write directory entry [offset:8][len:4][mtime:8][size:8]
            dir_writer.write_all(&str_offset.to_le_bytes())?;
            dir_writer.write_all(&str_len.to_le_bytes())?;
            dir_writer.write_all(&f.mtime.to_le_bytes())?;
            dir_writer.write_all(&f.size.to_le_bytes())?;
            
            str_offset = str_offset.checked_add(bytes.len() as u64)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "String table overflow"))?;
        }

        str_writer.flush()?;
        dir_writer.flush()?;
        
        str_writer.into_inner()?.sync_all()?;
        dir_writer.into_inner()?.sync_all()?;
    }

    // Atomic rename both files
    persist(&txn.str_tmp, str_path)?;
    persist(&txn.dir_tmp, dir_path)?;
    txn.commit();

    // Unix durability: sync parent directory
    #[cfg(target_family = "unix")]
    if let Some(parent) = str_path.parent() {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }

    Ok(())
}
