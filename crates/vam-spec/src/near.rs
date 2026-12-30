//! Names close to one that was not found, for the words of a fault. No feature: the page check and
//! the reader of an app's files (FA-R4) measure with the same rule.

/// Up to `n` of `options` closest to `word` (similarity at least 0.6), best first.
pub fn nearest<'a, I>(word: &str, options: I, n: usize) -> Vec<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let w: Vec<char> = word.chars().collect();
    let mut scored: Vec<(f64, String)> = options
        .into_iter()
        .filter_map(|o| {
            let a: Vec<char> = o.chars().collect();
            let total = a.len() + w.len();
            if total == 0 {
                return None;
            }
            let r = 2.0 * matching(&a, &w) as f64 / total as f64;
            (r >= 0.6).then(|| (r, o.to_string()))
        })
        .collect();
    scored.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| y.1.cmp(&x.1))
    });
    scored.into_iter().take(n).map(|(_, s)| s).collect()
}

/// Characters in the matching blocks of two strings (the `difflib.SequenceMatcher` measure).
fn matching(a: &[char], b: &[char]) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let (mut besti, mut bestj, mut bestk) = (0usize, 0usize, 0usize);
    let mut prev = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![0usize; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            if ca == cb {
                let k = prev[j] + 1;
                cur[j + 1] = k;
                if k > bestk {
                    besti = i + 1 - k;
                    bestj = j + 1 - k;
                    bestk = k;
                }
            }
        }
        prev = cur;
    }
    if bestk == 0 {
        return 0;
    }
    bestk + matching(&a[..besti], &b[..bestj]) + matching(&a[besti + bestk..], &b[bestj + bestk..])
}
