/// Convert three lowercase ASCII letters to a trigram ID.
/// Caller must ensure all bytes are in range b'a'..=b'z'.
#[inline]
pub fn trigram_id(b0: u8, b1: u8, b2: u8) -> u32 {
    debug_assert!(b0 >= b'a' && b0 <= b'z');
    debug_assert!(b1 >= b'a' && b1 <= b'z');
    debug_assert!(b2 >= b'a' && b2 <= b'z');
    let c0 = (b0 - b'a') as u32;
    let c1 = (b1 - b'a') as u32;
    let c2 = (b2 - b'a') as u32;
    c0 * 26 * 26 + c1 * 26 + c2
}

/// Extract trigrams from text, normalizing to lowercase ASCII.
/// Returns sorted, deduplicated trigram IDs.
pub fn extract_trigrams(text: &str) -> Vec<u32> {
    let bytes: Vec<u8> = text
        .bytes()
        .filter_map(|b| {
            if b.is_ascii_alphabetic() {
                Some(b.to_ascii_lowercase())
            } else {
                None
            }
        })
        .collect();

    if bytes.len() < 3 {
        return Vec::new();
    }

    let mut ids: Vec<u32> = bytes
        .windows(3)
        .map(|w| trigram_id(w[0], w[1], w[2]))
        .collect();

    ids.sort_unstable();
    ids.dedup();
    ids
}
