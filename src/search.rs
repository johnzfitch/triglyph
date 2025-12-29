use crate::iter::BlockPostingIter;
use crate::reader::IndexReader;
use crate::trigram_gate::{PresenceBitset, TrigramGate};
use crate::intersect::{intersect_two, filter_candidates};

/// Search for documents containing all specified trigrams.
/// Returns document IDs sorted in ascending order.
pub fn search_trigrams(
    reader: &IndexReader<'_>,
    presence: Option<&PresenceBitset>,
    trigram_ids: &[u32],
) -> Result<Vec<u32>, &'static str> {
    if trigram_ids.is_empty() {
        return Ok(Vec::new());
    }

    // CRITICAL: Dedup input trigrams to avoid redundant work
    let mut unique_trigrams = trigram_ids.to_vec();
    unique_trigrams.sort_unstable();
    unique_trigrams.dedup();

    // Tier 0: Quick reject if any trigram is absent
    if let Some(p) = presence {
        for &t in &unique_trigrams {
            if !p.contains(t) {
                return Ok(Vec::new());
            }
        }
    }

    // Collect posting lists, sorted by selectivity (smallest first)
    let mut lists: Vec<(u32, &[u8])> = Vec::with_capacity(unique_trigrams.len());
    for &t in &unique_trigrams {
        let slot = match reader.get_slot(t as usize) {
            Some(s) if s.count > 0 => s,
            _ => return Ok(Vec::new()), // Trigram not in index
        };
        
        let data = reader.get_data_slice(slot)?;
        if data.is_empty() {
            return Ok(Vec::new());
        }
        lists.push((slot.count, data));
    }
    
    // Optimize intersection order: smallest count first
    lists.sort_by_key(|(count, _)| *count);

    // Create iterators
    let mut iters: Vec<BlockPostingIter<'_>> = lists
        .into_iter()
        .map(|(count, data)| BlockPostingIter::new(data, count))
        .collect();

    if iters.is_empty() {
        return Ok(Vec::new());
    }

    if iters.len() == 1 {
        // Single trigram: materialize all
        let mut out = Vec::new();
        let iter = &mut iters[0];
        while let Some(id) = iter.current() {
            out.push(id);
            // CRITICAL: saturating_add to prevent overflow on u32::MAX
            if iter.advance_to(id.saturating_add(1)).is_none() {
                break;
            }
        }
        return Ok(out);
    }

    // Intersect first two (smallest)
    let mut candidates = Vec::new();
    {
        let (first, rest) = iters.split_at_mut(1);
        intersect_two(&mut first[0], &mut rest[0], &mut candidates);
    }

    // Filter through remaining lists
    for iter in iters.iter_mut().skip(2) {
        if candidates.is_empty() {
            break;
        }
        filter_candidates(&mut candidates, iter);
    }

    Ok(candidates)
}
