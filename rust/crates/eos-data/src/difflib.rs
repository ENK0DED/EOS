//! `difflib.get_close_matches` with `n=1`, the fuzzy match of `key_from_description`:
//! `SequenceMatcher` (no junk function, `autojunk=True`) on code points.

use std::collections::HashMap;

use crate::error::{DataError, Result};

/// `SequenceMatcher(None, a, b)` with `b` fixed: the index of `b`.
struct Matcher {
    b: Vec<char>,
    b2j: HashMap<char, Vec<usize>>,
    fullbcount: HashMap<char, i64>,
}

impl Matcher {
    /// `set_seq2(b)`: `__chain_b` with `autojunk`.
    fn new(b: &str) -> Self {
        let b: Vec<char> = b.chars().collect();
        let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
        for (i, c) in b.iter().enumerate() {
            b2j.entry(*c).or_default().push(i);
        }
        let n = b.len();
        if n >= 200 {
            let ntest = n / 100 + 1;
            b2j.retain(|_, idxs| idxs.len() <= ntest);
        }
        let mut fullbcount = HashMap::new();
        for c in &b {
            *fullbcount.entry(*c).or_insert(0) += 1;
        }
        Self { b, b2j, fullbcount }
    }

    /// `find_longest_match(alo, ahi, blo, bhi)` (no junk: the extension loops for junk
    /// never run).
    fn find_longest_match(
        &self,
        a: &[char],
        alo: usize,
        ahi: usize,
        blo: usize,
        bhi: usize,
    ) -> (usize, usize, usize) {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0_usize);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for (i, c) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut newj2len: HashMap<usize, usize> = HashMap::new();
            if let Some(js) = self.b2j.get(c) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let prev = if j == 0 {
                        0
                    } else {
                        j2len.get(&(j - 1)).copied().unwrap_or(0)
                    };
                    let k = prev + 1;
                    newj2len.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = newj2len;
        }
        let b = &self.b;
        while besti > alo && bestj > blo && a.get(besti - 1) == b.get(bestj - 1) {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi
            && bestj + bestsize < bhi
            && a.get(besti + bestsize) == b.get(bestj + bestsize)
        {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    }

    /// The sum of the sizes of `get_matching_blocks()`.
    fn matches(&self, a: &[char]) -> usize {
        let mut queue = vec![(0, a.len(), 0, self.b.len())];
        let mut total = 0;
        while let Some((alo, ahi, blo, bhi)) = queue.pop() {
            let (i, j, k) = self.find_longest_match(a, alo, ahi, blo, bhi);
            if k > 0 {
                total += k;
                if alo < i && blo < j {
                    queue.push((alo, i, blo, j));
                }
                if i + k < ahi && j + k < bhi {
                    queue.push((i + k, ahi, j + k, bhi));
                }
            }
        }
        total
    }

    /// `quick_ratio()` numerator.
    fn quick_matches(&self, a: &[char]) -> usize {
        let mut avail: HashMap<char, i64> = HashMap::new();
        let mut matches = 0;
        for c in a {
            let numb = match avail.get(c) {
                Some(n) => *n,
                None => self.fullbcount.get(c).copied().unwrap_or(0),
            };
            avail.insert(*c, numb - 1);
            if numb > 0 {
                matches += 1;
            }
        }
        matches
    }
}

/// `_calculate_ratio(matches, length)`.
#[allow(clippy::cast_precision_loss)]
fn ratio(matches: usize, length: usize) -> f64 {
    if length == 0 {
        return 1.0;
    }
    2.0 * matches as f64 / length as f64
}

/// `difflib.get_close_matches(word, possibilities, n=1, cutoff=cutoff)`: the best match,
/// of equal ratios the greatest text, of equal texts the first.
///
/// # Errors
///
/// `ValueError("cutoff must be in [0.0, 1.0]: <cutoff>")`.
pub fn get_close_match<'a>(
    word: &str,
    possibilities: &[&'a str],
    cutoff: f64,
) -> Result<Option<&'a str>> {
    if !(0.0..=1.0).contains(&cutoff) {
        return Err(DataError::value(format!(
            "cutoff must be in [0.0, 1.0]: {}",
            eos_time::pystr::float_repr(cutoff)
        )));
    }
    let matcher = Matcher::new(word);
    let lb = matcher.b.len();
    let mut best: Option<(f64, &'a str)> = None;
    for x in possibilities {
        let a: Vec<char> = x.chars().collect();
        let length = a.len() + lb;
        if ratio(a.len().min(lb), length) < cutoff {
            continue;
        }
        if ratio(matcher.quick_matches(&a), length) < cutoff {
            continue;
        }
        let r = ratio(matcher.matches(&a), length);
        if r < cutoff {
            continue;
        }
        let better = match best {
            None => true,
            Some((br, bx)) => r > br || (r == br && *x > bx),
        };
        if better {
            best = Some((r, x));
        }
    }
    Ok(best.map(|(_, x)| x))
}

#[cfg(test)]
mod tests {
    use super::get_close_match;

    #[test]
    fn matches_like_difflib() {
        // difflib.get_close_matches("appel", ["ape", "apple", "peach", "puppy"], n=1)
        assert_eq!(
            get_close_match("appel", &["ape", "apple", "peach", "puppy"], 0.6).ok(),
            Some(Some("apple"))
        );
        assert_eq!(get_close_match("zzz", &["apple"], 0.8).ok(), Some(None));
        assert!(get_close_match("a", &["a"], 1.5).is_err());
    }
}
