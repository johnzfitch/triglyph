pub mod layout;
pub mod trigram;
pub mod trigram_gate;
pub mod reader;
pub mod iter;
pub mod builder;
pub mod intersect;
pub mod search;
pub mod file_list_builder;
pub mod file_list_reader;

#[cfg(test)]
mod tests;

pub use layout::{TrigramSlot, HEADER_SIZE, SLOT_SIZE, SLOT_COUNT, DATA_REGION_START};
pub use trigram::{trigram_id, extract_trigrams};
pub use trigram_gate::{TrigramGate, PresenceBitset};
pub use reader::IndexReader;
pub use iter::BlockPostingIter;
pub use builder::build_atomic_index;
pub use search::search_trigrams;
pub use file_list_builder::{IndexedFile, build_file_list};
pub use file_list_reader::{FileListReader, FileEntry};
