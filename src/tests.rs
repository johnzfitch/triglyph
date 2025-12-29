use crate::*;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use memmap2::Mmap;

fn tmp_path(name: &str) -> PathBuf {
    let mut p = std::env::temp_dir();
    let pid = std::process::id();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    p.push(format!("{}_{}_{}.tri", name, pid, ts & 0xFFFF));
    p
}

fn mmap_file(path: &std::path::Path) -> Mmap {
    let file = File::open(path).unwrap();
    unsafe { Mmap::map(&file).unwrap() }
}

fn cleanup_files(paths: &[&std::path::Path]) {
    for p in paths {
        let _ = fs::remove_file(p);
    }
}

// ==================== Encoding Tests ====================

#[test]
fn test_trigram_encoding() {
    assert_eq!(trigram_id(b'a', b'a', b'a'), 0);
    assert_eq!(trigram_id(b'a', b'a', b'b'), 1);
    assert_eq!(trigram_id(b'a', b'b', b'a'), 26);
    assert_eq!(trigram_id(b'b', b'a', b'a'), 26 * 26);
    assert_eq!(trigram_id(b'z', b'z', b'z'), 17575);
}

#[test]
fn test_extract_trigrams() {
    let ids = extract_trigrams("Hello");
    // "hello" -> "hel", "ell", "llo"
    assert_eq!(ids.len(), 3);
    assert!(ids.contains(&trigram_id(b'h', b'e', b'l')));
    assert!(ids.contains(&trigram_id(b'e', b'l', b'l')));
    assert!(ids.contains(&trigram_id(b'l', b'l', b'o')));
}

#[test]
fn test_extract_trigrams_short() {
    assert!(extract_trigrams("").is_empty());
    assert!(extract_trigrams("a").is_empty());
    assert!(extract_trigrams("ab").is_empty());
    assert_eq!(extract_trigrams("abc").len(), 1);
}

#[test]
fn test_extract_trigrams_filters_nonalpha() {
    let ids = extract_trigrams("a1b2c3d");
    // Filters to "abcd" -> "abc", "bcd"
    assert_eq!(ids.len(), 2);
}

// ==================== Round-trip Tests ====================

#[test]
fn test_round_trip_and_skips() {
    let path = tmp_path("round_trip");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(trigram_id(b'f', b'o', b'o'), vec![10, 20, 30]);
    map.insert(trigram_id(b'b', b'a', b'r'), (1u32..=300u32).collect());

    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mmap = mmap_file(&path);
    let reader = IndexReader::open(&mmap).unwrap();

    // Optional deep validation
    reader.validate_deep().unwrap();

    // Test "foo" trigram
    let foo_id = trigram_id(b'f', b'o', b'o');
    let s1 = reader.get_slot(foo_id as usize).unwrap();
    let slice1 = reader.get_data_slice(s1).unwrap();
    let mut it1 = BlockPostingIter::new(slice1, s1.count);
    assert_eq!(it1.current(), Some(10));
    assert_eq!(it1.advance_to(20), Some(20));
    assert_eq!(it1.advance_to(30), Some(30));
    assert_eq!(it1.advance_to(31), None);

    // Test "bar" trigram with block skipping
    let bar_id = trigram_id(b'b', b'a', b'r');
    let s2 = reader.get_slot(bar_id as usize).unwrap();
    let slice2 = reader.get_data_slice(s2).unwrap();
    let mut it2 = BlockPostingIter::new(slice2, s2.count);
    assert_eq!(it2.current(), Some(1));
    assert_eq!(it2.advance_to(10), Some(10));
    assert_eq!(it2.advance_to(150), Some(150)); // crosses block boundary
    assert_eq!(it2.advance_to(300), Some(300));
    assert_eq!(it2.advance_to(301), None);

    cleanup_files(&[&path, &presence_path]);
}

// ==================== CRITICAL: Iterator Livelock Prevention ====================

#[test]
fn test_iterator_terminates_on_corruption() {
    // Craft a payload where varint decode fails after first value
    let mut bad_payload = vec![0u8; 32];
    // Valid block header
    bad_payload[0..4].copy_from_slice(&100u32.to_le_bytes()); // max_doc
    bad_payload[4..6].copy_from_slice(&20u16.to_le_bytes());  // payload_len
    bad_payload[6..8].copy_from_slice(&5u16.to_le_bytes());   // doc_count = 5
    // First varint: valid (value 10)
    bad_payload[8] = 10;
    // Remaining bytes: all 0xFF (invalid continuation bytes - never terminate)
    for i in 9..28 { bad_payload[i] = 0xFF; }
    
    let mut iter = BlockPostingIter::new(&bad_payload, 5);
    assert_eq!(iter.current(), Some(10)); // First value decoded
    
    // CRITICAL: This must not infinite loop
    let result = iter.advance_to(50);
    assert_eq!(result, None);
    assert_eq!(iter.current(), None); // current MUST be cleared
}

#[test]
fn test_iterator_clears_current_on_all_failures() {
    // Empty payload
    let empty: &[u8] = &[];
    let mut iter = BlockPostingIter::new(empty, 0);
    assert_eq!(iter.current(), None);
    assert_eq!(iter.advance_to(10), None);
    assert_eq!(iter.current(), None);

    // Truncated block header (less than 8 bytes)
    let truncated = vec![0u8; 4];
    let mut iter = BlockPostingIter::new(&truncated, 10);
    assert_eq!(iter.current(), None);
}

#[test]
fn test_iterator_handles_zero_count_block() {
    // Block with count=0 is invalid and should fail
    let mut bad_payload = vec![0u8; 16];
    bad_payload[0..4].copy_from_slice(&100u32.to_le_bytes()); // max_doc
    bad_payload[4..6].copy_from_slice(&4u16.to_le_bytes());   // payload_len
    bad_payload[6..8].copy_from_slice(&0u16.to_le_bytes());   // doc_count = 0 (INVALID)
    
    let mut iter = BlockPostingIter::new(&bad_payload, 5);
    assert_eq!(iter.current(), None); // Should fail to load block
}

#[test]
fn test_iterator_handles_count_over_128() {
    // Block with count > 128 is invalid
    let mut bad_payload = vec![0u8; 16];
    bad_payload[0..4].copy_from_slice(&100u32.to_le_bytes()); // max_doc
    bad_payload[4..6].copy_from_slice(&4u16.to_le_bytes());   // payload_len
    bad_payload[6..8].copy_from_slice(&200u16.to_le_bytes()); // doc_count = 200 (INVALID)
    
    let mut iter = BlockPostingIter::new(&bad_payload, 200);
    assert_eq!(iter.current(), None); // Should fail to load block
}

// ==================== CRITICAL: Slot Collision Detection ====================

#[test]
fn test_slot_collision_rejected() {
    let path = tmp_path("collision");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(100, vec![1, 2, 3]);
    map.insert(200, vec![4, 5, 6]);
    
    // Both keys map to slot 0 - collision
    let result = build_atomic_index(&path, &map, |_| Some(0));
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(err.to_string().contains("collision"), "Expected collision error, got: {}", err);

    let _ = fs::remove_file(&path);
}

// ==================== CRITICAL: u32::MAX Overflow Handling ====================

#[test]
fn test_u32_max_no_overflow() {
    let path = tmp_path("overflow");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(0, vec![u32::MAX - 1, u32::MAX]);
    map.insert(1, vec![u32::MAX]);

    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mmap = mmap_file(&path);
    let reader = IndexReader::open(&mmap).unwrap();
    let presence = PresenceBitset::load(&presence_path).ok();

    // Intersection should work without wrapping
    let results = search_trigrams(&reader, presence.as_ref(), &[0, 1]).unwrap();
    assert_eq!(results, vec![u32::MAX]);

    // Single-trigram materialization with u32::MAX
    let results = search_trigrams(&reader, presence.as_ref(), &[0]).unwrap();
    assert_eq!(results, vec![u32::MAX - 1, u32::MAX]);

    cleanup_files(&[&path, &presence_path]);
}

// ==================== CRITICAL: Presence False Positive Prevention ====================

#[test]
fn test_presence_not_set_for_empty_posting_list() {
    let path = tmp_path("presence_empty");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(0, vec![1, 2, 3]);  // Non-empty
    map.insert(1, vec![]);          // Empty - should NOT set presence

    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let presence = PresenceBitset::load(&presence_path).unwrap();
    
    assert!(presence.contains(0));   // Non-empty slot
    assert!(!presence.contains(1));  // Empty slot - CRITICAL: must be false

    cleanup_files(&[&path, &presence_path]);
}

// ==================== Presence Bitset Tests ====================

#[test]
fn test_presence_bitset() {
    let path = tmp_path("presence");
    
    let mut p = PresenceBitset::new(SLOT_COUNT as u32);
    p.set(0);
    p.set(100);
    p.set(17575);
    
    p.save(&path).unwrap();
    let loaded = PresenceBitset::load(&path).unwrap();
    
    assert!(loaded.contains(0));
    assert!(loaded.contains(100));
    assert!(loaded.contains(17575));
    assert!(!loaded.contains(1));
    assert!(!loaded.contains(17574));

    let _ = fs::remove_file(&path);
}

#[test]
fn test_presence_bitset_bounds() {
    let mut p = PresenceBitset::new(100);
    
    // Setting beyond space should be no-op
    p.set(100);
    p.set(1000);
    
    // Checking beyond space should return false
    assert!(!p.contains(100));
    assert!(!p.contains(1000));
}

// ==================== Search Integration Tests ====================

#[test]
fn test_search_integration() {
    let path = tmp_path("search_int");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(trigram_id(b'f', b'o', b'o'), vec![1, 5, 10, 15, 20]);
    map.insert(trigram_id(b'b', b'a', b'r'), vec![5, 10, 25, 30]);

    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mmap = mmap_file(&path);
    let reader = IndexReader::open(&mmap).unwrap();
    let presence = PresenceBitset::load(&presence_path).ok();

    let results = search_trigrams(
        &reader,
        presence.as_ref(),
        &[trigram_id(b'f', b'o', b'o'), trigram_id(b'b', b'a', b'r')],
    ).unwrap();

    assert_eq!(results, vec![5, 10]);

    cleanup_files(&[&path, &presence_path]);
}

#[test]
fn test_search_deduplicates_input_trigrams() {
    let path = tmp_path("search_dedup");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(0, vec![1, 2, 3, 4, 5]);

    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mmap = mmap_file(&path);
    let reader = IndexReader::open(&mmap).unwrap();
    let presence = PresenceBitset::load(&presence_path).ok();

    // Pass duplicate trigram IDs - should still work correctly
    let results = search_trigrams(&reader, presence.as_ref(), &[0, 0, 0]).unwrap();
    assert_eq!(results, vec![1, 2, 3, 4, 5]);

    cleanup_files(&[&path, &presence_path]);
}

#[test]
fn test_search_empty_trigrams() {
    let path = tmp_path("search_empty");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(0, vec![1, 2, 3]);

    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mmap = mmap_file(&path);
    let reader = IndexReader::open(&mmap).unwrap();

    // Empty input returns empty result
    let results = search_trigrams(&reader, None, &[]).unwrap();
    assert!(results.is_empty());

    cleanup_files(&[&path, &presence_path]);
}

#[test]
fn test_search_missing_trigram() {
    let path = tmp_path("search_missing");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(0, vec![1, 2, 3]);

    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mmap = mmap_file(&path);
    let reader = IndexReader::open(&mmap).unwrap();
    let presence = PresenceBitset::load(&presence_path).ok();

    // Search for trigram that doesn't exist
    let results = search_trigrams(&reader, presence.as_ref(), &[0, 999]).unwrap();
    assert!(results.is_empty());

    cleanup_files(&[&path, &presence_path]);
}

// ==================== Corruption Detection Tests ====================

#[test]
fn test_reader_rejects_corrupt_slot() {
    let path = tmp_path("corrupt");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(1, vec![10, 20]);
    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mut data = fs::read(&path).unwrap();

    // Corrupt slot 1: set len_bytes to 4 (invalid for count > 0)
    let slot_base = 16 + 1 * 16;
    data[slot_base + 8] = 4;
    data[slot_base + 9] = 0;
    data[slot_base + 10] = 0;
    data[slot_base + 11] = 0;

    let bad_path = tmp_path("corrupt_written");
    let mut f = File::create(&bad_path).unwrap();
    f.write_all(&data).unwrap();
    f.sync_all().unwrap();

    let mmap = mmap_file(&bad_path);
    assert!(IndexReader::open(&mmap).is_err());

    cleanup_files(&[&path, &bad_path, &presence_path]);
}

#[test]
fn test_deep_validate_catches_block_corruption() {
    let path = tmp_path("deep_corrupt");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(1, (1u32..=200u32).collect());
    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mut data = fs::read(&path).unwrap();

    // Find slot 1's data offset and corrupt the first block's doc_count to 0
    let slot_base = 16 + 1 * 16;
    let offset = u64::from_le_bytes(data[slot_base..slot_base + 8].try_into().unwrap());
    let abs_start = (DATA_REGION_START + offset) as usize;
    
    // Set block doc_count to 0 (invalid)
    data[abs_start + 6] = 0;
    data[abs_start + 7] = 0;

    let bad_path = tmp_path("deep_corrupt_written");
    let mut f = File::create(&bad_path).unwrap();
    f.write_all(&data).unwrap();
    f.sync_all().unwrap();

    let mmap = mmap_file(&bad_path);
    let reader = IndexReader::open(&mmap).unwrap(); // Basic open succeeds
    assert!(reader.validate_deep().is_err());       // Deep validation fails

    cleanup_files(&[&path, &bad_path, &presence_path]);
}

#[test]
fn test_reader_rejects_slot_beyond_eof() {
    let path = tmp_path("beyond_eof");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(1, vec![10, 20]);
    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mut data = fs::read(&path).unwrap();

    // Corrupt slot 1: set offset to point beyond EOF
    let slot_base = 16 + 1 * 16;
    let huge_offset: u64 = 0xFFFF_FFFF;
    data[slot_base..slot_base + 8].copy_from_slice(&huge_offset.to_le_bytes());

    let bad_path = tmp_path("beyond_eof_written");
    let mut f = File::create(&bad_path).unwrap();
    f.write_all(&data).unwrap();
    f.sync_all().unwrap();

    let mmap = mmap_file(&bad_path);
    assert!(IndexReader::open(&mmap).is_err());

    cleanup_files(&[&path, &bad_path, &presence_path]);
}

// ==================== File List Tests ====================

#[test]
fn test_file_list_round_trip() {
    let str_path = tmp_path("files_str");
    let dir_path = tmp_path("files_dir");

    let files = vec![
        IndexedFile { path: "/home/user/foo.rs".to_string(), mtime: 1000, size: 500 },
        IndexedFile { path: "/home/user/bar.rs".to_string(), mtime: 2000, size: 1000 },
    ];

    build_file_list(&str_path, &dir_path, &files).unwrap();

    let str_mmap = mmap_file(&str_path);
    let dir_mmap = mmap_file(&dir_path);
    let reader = FileListReader::open(&str_mmap, &dir_mmap).unwrap();

    assert_eq!(reader.len(), 2);
    assert!(!reader.is_empty());

    let f0 = reader.get(0).unwrap();
    assert_eq!(f0.path, "/home/user/foo.rs");
    assert_eq!(f0.mtime, 1000);
    assert_eq!(f0.size, 500);

    let f1 = reader.get(1).unwrap();
    assert_eq!(f1.path, "/home/user/bar.rs");
    assert_eq!(f1.mtime, 2000);
    assert_eq!(f1.size, 1000);

    assert!(reader.get(2).is_err());

    cleanup_files(&[&str_path, &dir_path]);
}

#[test]
fn test_file_list_empty() {
    let str_path = tmp_path("files_empty_str");
    let dir_path = tmp_path("files_empty_dir");

    let files: Vec<IndexedFile> = vec![];
    build_file_list(&str_path, &dir_path, &files).unwrap();

    let str_mmap = mmap_file(&str_path);
    let dir_mmap = mmap_file(&dir_path);
    let reader = FileListReader::open(&str_mmap, &dir_mmap).unwrap();

    assert_eq!(reader.len(), 0);
    assert!(reader.is_empty());

    cleanup_files(&[&str_path, &dir_path]);
}

#[test]
fn test_file_list_rejects_truncated() {
    let str_path = tmp_path("files_str_trunc");
    let dir_path = tmp_path("files_dir_trunc");

    let files = vec![
        IndexedFile { path: "/test".to_string(), mtime: 1000, size: 500 },
    ];

    build_file_list(&str_path, &dir_path, &files).unwrap();

    // Truncate directory file
    let mut data = fs::read(&dir_path).unwrap();
    data.truncate(20); // Less than header + one entry
    fs::write(&dir_path, &data).unwrap();

    let str_mmap = mmap_file(&str_path);
    let dir_mmap = mmap_file(&dir_path);
    assert!(FileListReader::open(&str_mmap, &dir_mmap).is_err());

    cleanup_files(&[&str_path, &dir_path]);
}

// ==================== Builder Edge Cases ====================

#[test]
fn test_builder_handles_unsorted_input() {
    let path = tmp_path("unsorted");
    let presence_path = path.with_extension("tri.presence");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    // Unsorted, with duplicates
    map.insert(0, vec![30, 10, 20, 10, 30, 5]);

    build_atomic_index(&path, &map, |k| Some(k as usize)).unwrap();

    let mmap = mmap_file(&path);
    let reader = IndexReader::open(&mmap).unwrap();
    
    let slot = reader.get_slot(0).unwrap();
    assert_eq!(slot.count, 4); // 5, 10, 20, 30 after sort+dedup

    cleanup_files(&[&path, &presence_path]);
}

#[test]
fn test_builder_slot_out_of_range() {
    let path = tmp_path("out_of_range");
    
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    map.insert(0, vec![1, 2, 3]);

    // Slot function returns out-of-range index
    let result = build_atomic_index(&path, &map, |_| Some(SLOT_COUNT + 1));
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("out-of-range"));

    let _ = fs::remove_file(&path);
}
