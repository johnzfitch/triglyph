use crate::iter::BlockPostingIter;

/// Intersect two posting list iterators using block-skip advancement.
pub fn intersect_two(
    a: &mut BlockPostingIter<'_>,
    b: &mut BlockPostingIter<'_>,
    out: &mut Vec<u32>,
) {
    loop {
        let (av, bv) = match (a.current(), b.current()) {
            (Some(x), Some(y)) => (x, y),
            _ => break,
        };

        match av.cmp(&bv) {
            std::cmp::Ordering::Less => { a.advance_to(bv); }
            std::cmp::Ordering::Greater => { b.advance_to(av); }
            std::cmp::Ordering::Equal => {
                out.push(av);
                // CRITICAL: Use saturating_add to prevent overflow on u32::MAX
                a.advance_to(av.saturating_add(1));
                b.advance_to(bv.saturating_add(1));
            }
        }
    }
}

/// Filter candidates by membership in a posting list.
pub fn filter_candidates(
    candidates: &mut Vec<u32>,
    list: &mut BlockPostingIter<'_>,
) {
    candidates.retain(|&id| {
        list.advance_to(id) == Some(id)
    });
}
