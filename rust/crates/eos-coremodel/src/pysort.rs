//! `list.sort` of CPython 3.13 (`Objects/listobject.c`): the adaptive merge sort, with
//! the comparisons it makes in the order it makes them.
//!
//! Callers that compare values which Python may refuse to compare (`'<' not supported
//! between instances of ...`) need the same comparisons as Python, with the same operands
//! on the left, to raise the same error: `json.dumps(..., sort_keys=True)` sorts the items
//! of a dict with it. [`sort`] makes exactly the calls of `ISLT` the C code makes:
//! `count_run`, `binarysort`, `gallop_left`, `gallop_right`, `merge_lo`, `merge_hi`,
//! `merge_at` and the run stack of `found_new_run` (`powerloop`) and
//! `merge_force_collapse`. It sorts a permutation of indices and moves the items once at
//! the end, also when a comparison raised: the list is then left as CPython leaves it.

use crate::error::{PyError, PyResult};

/// `MIN_GALLOP`.
const MIN_GALLOP: usize = 7;

/// `MAX_MINRUN`.
const MAX_MINRUN: usize = 64;

/// A pending run: `s_slice` of `MergeState`.
#[derive(Clone, Copy)]
struct Run {
    base: usize,
    len: usize,
    power: u32,
}

/// How a merge ends: everything is in place (`Succeed`), the last item of the run it
/// holds in the temporary array goes after (`CopyB`) or before (`CopyA`) the rest
/// (`Copy`), or a comparison raised (`Fail`: the temporary run is copied back, as for
/// `Succeed`, before the error is passed on).
enum End {
    Succeed,
    Copy,
    Fail(PyError),
}

/// The result of a comparison inside a merge: on an error, the merge ends with
/// [`End::Fail`].
macro_rules! compared {
    ($merge:lifetime, $comparison:expr) => {
        match $comparison {
            Ok(value) => value,
            Err(error) => break $merge End::Fail(error),
        }
    };
}

/// `MergeState` over the indices `keys`, with `lt` the `ISLT` of two indices.
struct MergeState<'k, F> {
    lt: F,
    keys: &'k mut [usize],
    pending: Vec<Run>,
    min_gallop: usize,
    listlen: usize,
}

/// Sorts `items` as `list.sort()` sorts them with `lt` as `<`: stable, and with the
/// comparisons of CPython 3.13 in its order.
///
/// # Errors
///
/// The first error of `lt`. `items` is then left as `list.sort` of CPython 3.13 leaves the
/// list: the runs reversed and the items inserted before the error stay where they went,
/// and a merge that failed has copied its temporary run back into the gap it left.
pub fn sort<T>(items: &mut Vec<T>, mut lt: impl FnMut(&T, &T) -> PyResult<bool>) -> PyResult<()> {
    let n = items.len();
    if n < 2 {
        return Ok(());
    }
    let mut order: Vec<usize> = (0..n).collect();
    let sorted = {
        let lt = |a: usize, b: usize| match (items.get(a), items.get(b)) {
            (Some(a), Some(b)) => lt(a, b),
            _ => Ok(false),
        };
        let mut state = MergeState {
            lt,
            keys: &mut order,
            pending: Vec::new(),
            min_gallop: MIN_GALLOP,
            listlen: n,
        };
        state.run()
    };
    let mut taken: Vec<Option<T>> = items.drain(..).map(Some).collect();
    items.extend(
        order
            .into_iter()
            .filter_map(|index| taken.get_mut(index).and_then(Option::take)),
    );
    sorted
}

/// `merge_compute_minrun`.
fn compute_minrun(mut n: usize) -> usize {
    let mut r = 0;
    while n >= MAX_MINRUN {
        r |= n & 1;
        n >>= 1;
    }
    n + r
}

/// `powerloop`.
fn powerloop(s1: usize, n1: usize, n2: usize, n: usize) -> u32 {
    let mut result = 0;
    let mut a = 2 * s1 + n1;
    let mut b = a + n1 + n2;
    loop {
        result += 1;
        if a >= n {
            a -= n;
            b -= n;
        } else if b >= n {
            break;
        }
        a <<= 1;
        b <<= 1;
    }
    result
}

/// `gallop_left`: the `k` in `0..=a.len()` with `a[k-1] < key <= a[k]`, from `hint`.
fn gallop_left<F>(lt: &mut F, key: usize, a: &[usize], hint: usize) -> PyResult<usize>
where
    F: FnMut(usize, usize) -> PyResult<bool>,
{
    let n = a.len() as isize;
    let hint = hint as isize;
    let at = |offset: isize| a[offset as usize];
    let mut lastofs: isize = 0;
    let mut ofs: isize = 1;
    if lt(at(hint), key)? {
        let maxofs = n - hint;
        while ofs < maxofs {
            if lt(at(hint + ofs), key)? {
                lastofs = ofs;
                ofs = (ofs << 1) + 1;
            } else {
                break;
            }
        }
        ofs = ofs.min(maxofs);
        lastofs += hint;
        ofs += hint;
    } else {
        let maxofs = hint + 1;
        while ofs < maxofs {
            if lt(at(hint - ofs), key)? {
                break;
            }
            lastofs = ofs;
            ofs = (ofs << 1) + 1;
        }
        ofs = ofs.min(maxofs);
        let k = lastofs;
        lastofs = hint - ofs;
        ofs = hint - k;
    }
    lastofs += 1;
    while lastofs < ofs {
        let m = lastofs + ((ofs - lastofs) >> 1);
        if lt(at(m), key)? {
            lastofs = m + 1;
        } else {
            ofs = m;
        }
    }
    Ok(ofs as usize)
}

/// `gallop_right`: the `k` in `0..=a.len()` with `a[k-1] <= key < a[k]`, from `hint`.
fn gallop_right<F>(lt: &mut F, key: usize, a: &[usize], hint: usize) -> PyResult<usize>
where
    F: FnMut(usize, usize) -> PyResult<bool>,
{
    let n = a.len() as isize;
    let hint = hint as isize;
    let at = |offset: isize| a[offset as usize];
    let mut lastofs: isize = 0;
    let mut ofs: isize = 1;
    if lt(key, at(hint))? {
        let maxofs = hint + 1;
        while ofs < maxofs {
            if lt(key, at(hint - ofs))? {
                lastofs = ofs;
                ofs = (ofs << 1) + 1;
            } else {
                break;
            }
        }
        ofs = ofs.min(maxofs);
        let k = lastofs;
        lastofs = hint - ofs;
        ofs = hint - k;
    } else {
        let maxofs = n - hint;
        while ofs < maxofs {
            if lt(key, at(hint + ofs))? {
                break;
            }
            lastofs = ofs;
            ofs = (ofs << 1) + 1;
        }
        ofs = ofs.min(maxofs);
        lastofs += hint;
        ofs += hint;
    }
    lastofs += 1;
    while lastofs < ofs {
        let m = lastofs + ((ofs - lastofs) >> 1);
        if lt(key, at(m))? {
            ofs = m;
        } else {
            lastofs = m + 1;
        }
    }
    Ok(ofs as usize)
}

impl<F> MergeState<'_, F>
where
    F: FnMut(usize, usize) -> PyResult<bool>,
{
    /// The loop of `list_sort_impl` over the runs, then `merge_force_collapse`.
    fn run(&mut self) -> PyResult<()> {
        let mut remaining = self.listlen;
        let minrun = compute_minrun(remaining);
        let mut lo = 0;
        while remaining > 0 {
            let mut n = self.count_run(lo, remaining)?;
            if n < minrun {
                let force = remaining.min(minrun);
                self.binarysort(lo, force, n)?;
                n = force;
            }
            self.found_new_run(n)?;
            self.pending.push(Run {
                base: lo,
                len: n,
                power: 0,
            });
            lo += n;
            remaining -= n;
        }
        while self.pending.len() > 1 {
            let mut n = self.pending.len() - 2;
            if n > 0 && self.pending[n - 1].len < self.pending[n + 1].len {
                n -= 1;
            }
            self.merge_at(n)?;
        }
        Ok(())
    }

    fn lt(&mut self, a: usize, b: usize) -> PyResult<bool> {
        (self.lt)(a, b)
    }

    /// `binarysort` of `keys[lo..lo + n]`, whose first `ok` are sorted.
    fn binarysort(&mut self, lo: usize, n: usize, ok: usize) -> PyResult<()> {
        let mut ok = ok.max(1);
        while ok < n {
            let pivot = self.keys[lo + ok];
            let (mut l, mut r) = (0, ok);
            loop {
                let m = (l + r) >> 1;
                if self.lt(pivot, self.keys[lo + m])? {
                    r = m;
                } else {
                    l = m + 1;
                }
                if l >= r {
                    break;
                }
            }
            self.keys[lo + l..=lo + ok].rotate_right(1);
            ok += 1;
        }
        Ok(())
    }

    /// `count_run`: the length of the run at `lo`, made ascending.
    fn count_run(&mut self, lo: usize, remaining: usize) -> PyResult<usize> {
        let mut n = 1;
        while n < remaining {
            if self.lt(self.keys[lo + n], self.keys[lo + n - 1])? {
                break;
            }
            n += 1;
        }
        if n == remaining {
            return Ok(n);
        }
        if n > 1 {
            if self.lt(self.keys[lo], self.keys[lo + n - 1])? {
                return Ok(n);
            }
            self.keys[lo..lo + n].reverse();
        }
        n += 1;
        let mut neq = 0;
        while n < remaining {
            if self.lt(self.keys[lo + n], self.keys[lo + n - 1])? {
                self.reverse_last_neq(lo, n, &mut neq);
            } else if self.lt(self.keys[lo + n - 1], self.keys[lo + n])? {
                break;
            } else {
                neq += 1;
            }
            n += 1;
        }
        self.reverse_last_neq(lo, n, &mut neq);
        self.keys[lo..lo + n].reverse();
        while n < remaining {
            if self.lt(self.keys[lo + n], self.keys[lo + n - 1])? {
                break;
            }
            n += 1;
        }
        Ok(n)
    }

    /// `REVERSE_LAST_NEQ` of `count_run`.
    fn reverse_last_neq(&mut self, lo: usize, n: usize, neq: &mut usize) {
        if *neq > 0 {
            let count = *neq + 1;
            self.keys[lo + n - count..lo + n].reverse();
            *neq = 0;
        }
    }

    /// `found_new_run`.
    fn found_new_run(&mut self, n2: usize) -> PyResult<()> {
        let Some(last) = self.pending.last().copied() else {
            return Ok(());
        };
        let power = powerloop(last.base, last.len, n2, self.listlen);
        while self.pending.len() > 1 && self.pending[self.pending.len() - 2].power > power {
            self.merge_at(self.pending.len() - 2)?;
        }
        if let Some(last) = self.pending.last_mut() {
            last.power = power;
        }
        Ok(())
    }

    /// `merge_at`: merges the runs `i` and `i + 1`.
    fn merge_at(&mut self, i: usize) -> PyResult<()> {
        let Run {
            base: mut a,
            len: mut na,
            ..
        } = self.pending[i];
        let Run {
            base: b, len: nb, ..
        } = self.pending[i + 1];
        self.pending[i].len = na + nb;
        self.pending.remove(i + 1);
        let k = gallop_right(&mut self.lt, self.keys[b], &self.keys[a..a + na], 0)?;
        a += k;
        na -= k;
        if na == 0 {
            return Ok(());
        }
        let nb = gallop_left(
            &mut self.lt,
            self.keys[a + na - 1],
            &self.keys[b..b + nb],
            nb - 1,
        )?;
        if nb == 0 {
            return Ok(());
        }
        if na <= nb {
            self.merge_lo(a, na, b, nb)
        } else {
            self.merge_hi(a, na, b, nb)
        }
    }

    /// `merge_lo`: merges `keys[a..a + na]` and the run after it, `na <= nb`.
    fn merge_lo(&mut self, a: usize, mut na: usize, b: usize, mut nb: usize) -> PyResult<()> {
        let tmp = self.keys[a..a + na].to_vec();
        let mut dest = a;
        let mut ia = 0;
        let mut ib = b;
        self.keys[dest] = self.keys[ib];
        dest += 1;
        ib += 1;
        nb -= 1;
        let end = 'merge: {
            if nb == 0 {
                break 'merge End::Succeed;
            }
            if na == 1 {
                break 'merge End::Copy;
            }
            let mut min_gallop = self.min_gallop;
            loop {
                let mut acount = 0;
                let mut bcount = 0;
                loop {
                    if compared!('merge, self.lt(self.keys[ib], tmp[ia])) {
                        self.keys[dest] = self.keys[ib];
                        dest += 1;
                        ib += 1;
                        bcount += 1;
                        acount = 0;
                        nb -= 1;
                        if nb == 0 {
                            break 'merge End::Succeed;
                        }
                        if bcount >= min_gallop {
                            break;
                        }
                    } else {
                        self.keys[dest] = tmp[ia];
                        dest += 1;
                        ia += 1;
                        acount += 1;
                        bcount = 0;
                        na -= 1;
                        if na == 1 {
                            break 'merge End::Copy;
                        }
                        if acount >= min_gallop {
                            break;
                        }
                    }
                }
                min_gallop += 1;
                loop {
                    min_gallop -= usize::from(min_gallop > 1);
                    self.min_gallop = min_gallop;
                    let k = compared!(
                        'merge,
                        gallop_right(&mut self.lt, self.keys[ib], &tmp[ia..ia + na], 0)
                    );
                    acount = k;
                    if k > 0 {
                        self.keys[dest..dest + k].copy_from_slice(&tmp[ia..ia + k]);
                        dest += k;
                        ia += k;
                        na -= k;
                        if na == 1 {
                            break 'merge End::Copy;
                        }
                        if na == 0 {
                            break 'merge End::Succeed;
                        }
                    }
                    self.keys[dest] = self.keys[ib];
                    dest += 1;
                    ib += 1;
                    nb -= 1;
                    if nb == 0 {
                        break 'merge End::Succeed;
                    }
                    let k = compared!(
                        'merge,
                        gallop_left(&mut self.lt, tmp[ia], &self.keys[ib..ib + nb], 0)
                    );
                    bcount = k;
                    if k > 0 {
                        self.keys.copy_within(ib..ib + k, dest);
                        dest += k;
                        ib += k;
                        nb -= k;
                        if nb == 0 {
                            break 'merge End::Succeed;
                        }
                    }
                    self.keys[dest] = tmp[ia];
                    dest += 1;
                    ia += 1;
                    na -= 1;
                    if na == 1 {
                        break 'merge End::Copy;
                    }
                    if acount < MIN_GALLOP && bcount < MIN_GALLOP {
                        break;
                    }
                }
                min_gallop += 1;
                self.min_gallop = min_gallop;
            }
        };
        match end {
            End::Succeed | End::Fail(_) => {
                if na > 0 {
                    self.keys[dest..dest + na].copy_from_slice(&tmp[ia..ia + na]);
                }
            }
            End::Copy => {
                self.keys.copy_within(ib..ib + nb, dest);
                self.keys[dest + nb] = tmp[ia];
            }
        }
        match end {
            End::Fail(error) => Err(error),
            End::Succeed | End::Copy => Ok(()),
        }
    }

    /// `merge_hi`: merges `keys[a..a + na]` and the run after it, `na > nb`.
    fn merge_hi(&mut self, a: usize, mut na: usize, b: usize, mut nb: usize) -> PyResult<()> {
        let tmp = self.keys[b..b + nb].to_vec();
        // Positions as in the C code, which may step one before the start.
        let mut dest = (b + nb - 1) as isize;
        let mut ia = (a + na - 1) as isize;
        let mut ib = (nb - 1) as isize;
        let at = |index: isize| index as usize;
        self.keys[at(dest)] = self.keys[at(ia)];
        dest -= 1;
        ia -= 1;
        na -= 1;
        let end = 'merge: {
            if na == 0 {
                break 'merge End::Succeed;
            }
            if nb == 1 {
                break 'merge End::Copy;
            }
            let mut min_gallop = self.min_gallop;
            loop {
                let mut acount = 0;
                let mut bcount = 0;
                loop {
                    if compared!('merge, self.lt(tmp[at(ib)], self.keys[at(ia)])) {
                        self.keys[at(dest)] = self.keys[at(ia)];
                        dest -= 1;
                        ia -= 1;
                        acount += 1;
                        bcount = 0;
                        na -= 1;
                        if na == 0 {
                            break 'merge End::Succeed;
                        }
                        if acount >= min_gallop {
                            break;
                        }
                    } else {
                        self.keys[at(dest)] = tmp[at(ib)];
                        dest -= 1;
                        ib -= 1;
                        bcount += 1;
                        acount = 0;
                        nb -= 1;
                        if nb == 1 {
                            break 'merge End::Copy;
                        }
                        if bcount >= min_gallop {
                            break;
                        }
                    }
                }
                min_gallop += 1;
                loop {
                    min_gallop -= usize::from(min_gallop > 1);
                    self.min_gallop = min_gallop;
                    let k = compared!(
                        'merge,
                        gallop_right(&mut self.lt, tmp[at(ib)], &self.keys[a..a + na], na - 1)
                    );
                    let k = na - k;
                    acount = k;
                    if k > 0 {
                        let step = k as isize;
                        dest -= step;
                        ia -= step;
                        self.keys
                            .copy_within(at(ia + 1)..at(ia + 1) + k, at(dest + 1));
                        na -= k;
                        if na == 0 {
                            break 'merge End::Succeed;
                        }
                    }
                    self.keys[at(dest)] = tmp[at(ib)];
                    dest -= 1;
                    ib -= 1;
                    nb -= 1;
                    if nb == 1 {
                        break 'merge End::Copy;
                    }
                    let k = compared!(
                        'merge,
                        gallop_left(&mut self.lt, self.keys[at(ia)], &tmp[..nb], nb - 1)
                    );
                    let k = nb - k;
                    bcount = k;
                    if k > 0 {
                        let step = k as isize;
                        dest -= step;
                        ib -= step;
                        self.keys[at(dest + 1)..at(dest + 1) + k]
                            .copy_from_slice(&tmp[at(ib + 1)..at(ib + 1) + k]);
                        nb -= k;
                        if nb == 1 {
                            break 'merge End::Copy;
                        }
                        if nb == 0 {
                            break 'merge End::Succeed;
                        }
                    }
                    self.keys[at(dest)] = self.keys[at(ia)];
                    dest -= 1;
                    ia -= 1;
                    na -= 1;
                    if na == 0 {
                        break 'merge End::Succeed;
                    }
                    if acount < MIN_GALLOP && bcount < MIN_GALLOP {
                        break;
                    }
                }
                min_gallop += 1;
                self.min_gallop = min_gallop;
            }
        };
        match end {
            End::Succeed | End::Fail(_) => {
                if nb > 0 {
                    let start = at(dest - (nb as isize - 1));
                    self.keys[start..start + nb].copy_from_slice(&tmp[..nb]);
                }
            }
            End::Copy => {
                // `nb == 1`: the first item of the run in `tmp` goes before the rest.
                let from = at(ia + 1 - na as isize);
                let to = at(dest + 1 - na as isize);
                self.keys.copy_within(from..from + na, to);
                dest -= na as isize;
                self.keys[at(dest)] = tmp[at(ib)];
            }
        }
        match end {
            End::Fail(error) => Err(error),
            End::Succeed | End::Copy => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sort;
    use crate::error::PyResult;

    /// A small linear congruential generator, so that the test needs no dependency.
    fn numbers(count: usize, seed: u64, modulus: u64) -> Vec<u64> {
        let mut state = seed;
        (0..count)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 33) % modulus
            })
            .collect()
    }

    #[test]
    fn sorts_stably_as_a_merge_sort() -> PyResult<()> {
        for (count, modulus) in [
            (0, 5),
            (1, 5),
            (2, 5),
            (63, 10),
            (64, 3),
            (65, 1000),
            (1000, 7),
            (5000, 100_000),
        ] {
            for seed in 0..4 {
                let mut items: Vec<(u64, usize)> = numbers(count, seed, modulus)
                    .into_iter()
                    .enumerate()
                    .map(|(i, n)| (n, i))
                    .collect();
                // Runs: an ascending and a descending stretch.
                if count > 100 {
                    items[10..60].sort_unstable();
                    items[60..90].sort_unstable_by(|a, b| b.cmp(a));
                }
                let mut expected = items.clone();
                expected.sort_by_key(|item| item.0);
                sort(&mut items, |a, b| Ok(a.0 < b.0))?;
                assert_eq!(items, expected, "{count} items, seed {seed}");
            }
        }
        Ok(())
    }
}
