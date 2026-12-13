//! `list.sort` and `sorted` of CPython 3.13 (`Objects/listobject.c:list_sort_impl`).
//!
//! Timsort with the powersort merge policy, binary insertion for short runs, run
//! detection that reverses strictly descending runs and runs of equal elements inside
//! them, and galloping merges with the adaptive `min_gallop`. Only `<` is called, in the
//! order CPython calls it. For values that `<` orders totally the result is that of every
//! stable sort; for floats with NaN, where `<` is no order, it is the arrangement
//! CPython's sequence of comparisons leaves (`sorted([nan, 2.0, 1.0])` is
//! `[1.0, nan, 2.0]`, `sorted([2.0, nan, 1.0])` is `[2.0, nan, 1.0]`).
//!
//! A copy of `eos-elecprice/src/pysort.rs` of the branch `keep/leaves-a32afee`, which
//! replays its cases (`elecprice/calibration/sort`). The search sorts float keys with NaN
//! (`sorted` of totals, levels and capacities); the two copies are joined into one module
//! of a shared crate after the branches are merged.

/// `MAX_MINRUN`.
const MAX_MINRUN: usize = 64;
/// `MIN_GALLOP`.
const MIN_GALLOP: usize = 7;

/// A pending run: start, length and power.
#[derive(Clone, Copy)]
struct Run {
    base: usize,
    len: usize,
    power: u32,
}

struct MergeState<'a, T, F> {
    a: &'a mut [T],
    lt: F,
    min_gallop: usize,
    pending: Vec<Run>,
    temp: Vec<T>,
}

/// Returns `sorted(values)`: the values in CPython's order, comparing with `lt` (`<`).
#[must_use]
pub fn sorted<T: Copy>(values: &[T], lt: impl Fn(T, T) -> bool) -> Vec<T> {
    let mut items = values.to_vec();
    sort(&mut items, lt);
    items
}

/// `list.sort()` with `lt` as `<`.
pub fn sort<T: Copy>(items: &mut [T], lt: impl Fn(T, T) -> bool) {
    let n = items.len();
    if n < 2 {
        return;
    }
    let mut ms = MergeState {
        a: items,
        lt,
        min_gallop: MIN_GALLOP,
        pending: Vec::new(),
        temp: Vec::new(),
    };
    let minrun = compute_minrun(n);
    let mut lo = 0;
    let mut remaining = n;
    while remaining > 0 {
        let mut run = ms.count_run(lo, remaining);
        if run < minrun {
            let force = if remaining <= minrun {
                remaining
            } else {
                minrun
            };
            ms.binarysort(lo, force, run);
            run = force;
        }
        ms.found_new_run(run, n);
        ms.pending.push(Run {
            base: lo,
            len: run,
            power: 0,
        });
        lo += run;
        remaining -= run;
    }
    ms.force_collapse();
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

/// `powerloop`: the depth of the boundary between runs `[s1, s1 + n1)` and
/// `[s1 + n1, s1 + n1 + n2)` in the merge tree of a list of `n` elements.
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

impl<T: Copy, F: Fn(T, T) -> bool> MergeState<'_, T, F> {
    fn lt(&self, x: T, y: T) -> bool {
        (self.lt)(x, y)
    }

    /// `count_run` of 3.13: the length of the run at `lo`, made ascending in place.
    fn count_run(&mut self, lo: usize, remaining: usize) -> usize {
        let a = |ms: &Self, i: usize| ms.a[lo + i];
        // Try an ascending run first.
        let mut n = 1;
        while n < remaining {
            if self.lt(a(self, n), a(self, n - 1)) {
                break;
            }
            n += 1;
        }
        if n == remaining {
            return n;
        }
        // `a[n]` is strictly less than `a[n - 1]`.
        if n > 1 {
            if self.lt(a(self, 0), a(self, n - 1)) {
                return n;
            }
            // All n elements are equal: a descending run of equal elements.
            self.a[lo..lo + n].reverse();
        }
        n += 1;
        // Find the end of the descending run.
        let mut neq = 0;
        while n < remaining {
            if self.lt(a(self, n), a(self, n - 1)) {
                self.reverse_last_equal(lo, n, &mut neq);
            } else if self.lt(a(self, n - 1), a(self, n)) {
                break;
            } else {
                neq += 1;
            }
            n += 1;
        }
        self.reverse_last_equal(lo, n, &mut neq);
        self.a[lo..lo + n].reverse();
        // It can go on with a naturally increasing suffix.
        while n < remaining {
            if self.lt(a(self, n), a(self, n - 1)) {
                break;
            }
            n += 1;
        }
        n
    }

    /// `REVERSE_LAST_NEQ`: reverses the last `neq + 1` of the first `n` elements.
    fn reverse_last_equal(&mut self, lo: usize, n: usize, neq: &mut usize) {
        if *neq > 0 {
            let count = *neq + 1;
            let start = lo + n - count;
            self.a[start..start + count].reverse();
            *neq = 0;
        }
    }

    /// `binarysort`: sorts `a[lo..lo + n]` whose first `ok` elements are sorted.
    fn binarysort(&mut self, lo: usize, n: usize, ok: usize) {
        let mut ok = if ok == 0 { 1 } else { ok };
        while ok < n {
            let pivot = self.a[lo + ok];
            let (mut left, mut right) = (0, ok);
            while left < right {
                let middle = (left + right) >> 1;
                if self.lt(pivot, self.a[lo + middle]) {
                    right = middle;
                } else {
                    left = middle + 1;
                }
            }
            let mut m = ok;
            while m > left {
                self.a[lo + m] = self.a[lo + m - 1];
                m -= 1;
            }
            self.a[lo + left] = pivot;
            ok += 1;
        }
    }

    /// `found_new_run`: merges pending runs of greater power than the new boundary.
    fn found_new_run(&mut self, n2: usize, n: usize) {
        if let Some(last) = self.pending.last().copied() {
            let power = powerloop(last.base, last.len, n2, n);
            while self.pending.len() > 1 && self.pending[self.pending.len() - 2].power > power {
                let at = self.pending.len() - 2;
                self.merge_at(at);
            }
            let top = self.pending.len() - 1;
            self.pending[top].power = power;
        }
    }

    /// `merge_force_collapse`.
    fn force_collapse(&mut self) {
        while self.pending.len() > 1 {
            let mut n = self.pending.len() - 2;
            if n > 0 && self.pending[n - 1].len < self.pending[n + 1].len {
                n -= 1;
            }
            self.merge_at(n);
        }
    }

    /// `merge_at`: merges the runs `i` and `i + 1`.
    fn merge_at(&mut self, i: usize) {
        let (mut base_a, mut na) = (self.pending[i].base, self.pending[i].len);
        let (base_b, nb) = (self.pending[i + 1].base, self.pending[i + 1].len);
        self.pending[i].len = na + nb;
        self.pending.remove(i + 1);
        // Where does b start in a?
        let k = self.gallop_right(self.a[base_b], Slot::List(base_a), na, 0);
        base_a += k;
        na -= k;
        if na == 0 {
            return;
        }
        // Where does a end in b?
        let nb = self.gallop_left(self.a[base_a + na - 1], Slot::List(base_b), nb, nb - 1);
        if nb == 0 {
            return;
        }
        if na <= nb {
            self.merge_lo(base_a, na, base_b, nb);
        } else {
            self.merge_hi(base_a, na, base_b, nb);
        }
    }

    fn get(&self, slot: Slot, i: usize) -> T {
        match slot {
            Slot::List(base) => self.a[base + i],
            Slot::Temp(base) => self.temp[base + i],
        }
    }

    /// `gallop_left`: the position of `key` in the sorted `n` elements at `slot`, left of
    /// equal ones.
    fn gallop_left(&self, key: T, slot: Slot, n: usize, hint: usize) -> usize {
        let at = |i: usize| self.get(slot, i);
        let mut lastofs: isize = 0;
        let mut ofs: isize = 1;
        let hint_i = hint as isize;
        if self.lt(at(hint), key) {
            // Gallop right until a[hint + lastofs] < key <= a[hint + ofs].
            let maxofs = (n - hint) as isize;
            while ofs < maxofs {
                if self.lt(at((hint_i + ofs) as usize), key) {
                    lastofs = ofs;
                    ofs = (ofs << 1) + 1;
                } else {
                    break;
                }
            }
            if ofs > maxofs {
                ofs = maxofs;
            }
            lastofs += hint_i;
            ofs += hint_i;
        } else {
            // Gallop left until a[hint - ofs] < key <= a[hint - lastofs].
            let maxofs = hint_i + 1;
            while ofs < maxofs {
                if self.lt(at((hint_i - ofs) as usize), key) {
                    break;
                }
                lastofs = ofs;
                ofs = (ofs << 1) + 1;
            }
            if ofs > maxofs {
                ofs = maxofs;
            }
            let k = lastofs;
            lastofs = hint_i - ofs;
            ofs = hint_i - k;
        }
        lastofs += 1;
        while lastofs < ofs {
            let m = lastofs + ((ofs - lastofs) >> 1);
            if self.lt(at(m as usize), key) {
                lastofs = m + 1;
            } else {
                ofs = m;
            }
        }
        ofs as usize
    }

    /// `gallop_right`: like `gallop_left`, right of equal ones.
    fn gallop_right(&self, key: T, slot: Slot, n: usize, hint: usize) -> usize {
        let at = |i: usize| self.get(slot, i);
        let mut lastofs: isize = 0;
        let mut ofs: isize = 1;
        let hint_i = hint as isize;
        if self.lt(key, at(hint)) {
            // Gallop left until a[hint - ofs] <= key < a[hint - lastofs].
            let maxofs = hint_i + 1;
            while ofs < maxofs {
                if self.lt(key, at((hint_i - ofs) as usize)) {
                    lastofs = ofs;
                    ofs = (ofs << 1) + 1;
                } else {
                    break;
                }
            }
            if ofs > maxofs {
                ofs = maxofs;
            }
            let k = lastofs;
            lastofs = hint_i - ofs;
            ofs = hint_i - k;
        } else {
            // Gallop right until a[hint + lastofs] <= key < a[hint + ofs].
            let maxofs = (n - hint) as isize;
            while ofs < maxofs {
                if self.lt(key, at((hint_i + ofs) as usize)) {
                    break;
                }
                lastofs = ofs;
                ofs = (ofs << 1) + 1;
            }
            if ofs > maxofs {
                ofs = maxofs;
            }
            lastofs += hint_i;
            ofs += hint_i;
        }
        lastofs += 1;
        while lastofs < ofs {
            let m = lastofs + ((ofs - lastofs) >> 1);
            if self.lt(key, at(m as usize)) {
                ofs = m;
            } else {
                lastofs = m + 1;
            }
        }
        ofs as usize
    }

    /// `merge_lo`: merges `na <= nb` elements at `base_a` with `nb` at `base_b`, `a`
    /// copied to the temporary array.
    fn merge_lo(&mut self, base_a: usize, mut na: usize, base_b: usize, mut nb: usize) {
        self.temp.clear();
        self.temp.extend_from_slice(&self.a[base_a..base_a + na]);
        let mut dest = base_a;
        let mut pa = 0; // in temp
        let mut pb = base_b; // in the list
        self.a[dest] = self.a[pb];
        dest += 1;
        pb += 1;
        nb -= 1;
        if nb == 0 {
            return self.finish_lo(dest, pa, na);
        }
        if na == 1 {
            return self.copy_b_lo(dest, pa, pb, nb);
        }
        let mut min_gallop = self.min_gallop;
        loop {
            let mut acount = 0;
            let mut bcount = 0;
            // The straightforward merge until one run wins consistently.
            loop {
                if self.lt(self.a[pb], self.temp[pa]) {
                    self.a[dest] = self.a[pb];
                    dest += 1;
                    pb += 1;
                    bcount += 1;
                    acount = 0;
                    nb -= 1;
                    if nb == 0 {
                        return self.finish_lo(dest, pa, na);
                    }
                    if bcount >= min_gallop {
                        break;
                    }
                } else {
                    self.a[dest] = self.temp[pa];
                    dest += 1;
                    pa += 1;
                    acount += 1;
                    bcount = 0;
                    na -= 1;
                    if na == 1 {
                        return self.copy_b_lo(dest, pa, pb, nb);
                    }
                    if acount >= min_gallop {
                        break;
                    }
                }
            }
            // Galloping.
            min_gallop += 1;
            loop {
                min_gallop -= usize::from(min_gallop > 1);
                self.min_gallop = min_gallop;
                let k = self.gallop_right(self.a[pb], Slot::Temp(pa), na, 0);
                acount = k;
                if k > 0 {
                    for i in 0..k {
                        self.a[dest + i] = self.temp[pa + i];
                    }
                    dest += k;
                    pa += k;
                    na -= k;
                    if na == 1 {
                        return self.copy_b_lo(dest, pa, pb, nb);
                    }
                    if na == 0 {
                        return self.finish_lo(dest, pa, na);
                    }
                }
                self.a[dest] = self.a[pb];
                dest += 1;
                pb += 1;
                nb -= 1;
                if nb == 0 {
                    return self.finish_lo(dest, pa, na);
                }
                let k = self.gallop_left(self.temp[pa], Slot::List(pb), nb, 0);
                bcount = k;
                if k > 0 {
                    // memmove within the list: dest < pb.
                    for i in 0..k {
                        self.a[dest + i] = self.a[pb + i];
                    }
                    dest += k;
                    pb += k;
                    nb -= k;
                    if nb == 0 {
                        return self.finish_lo(dest, pa, na);
                    }
                }
                self.a[dest] = self.temp[pa];
                dest += 1;
                pa += 1;
                na -= 1;
                if na == 1 {
                    return self.copy_b_lo(dest, pa, pb, nb);
                }
                if !(acount >= MIN_GALLOP || bcount >= MIN_GALLOP) {
                    break;
                }
            }
            min_gallop += 1;
            self.min_gallop = min_gallop;
        }
    }

    /// `Succeed` of `merge_lo`: the rest of `a` goes to `dest`.
    fn finish_lo(&mut self, dest: usize, pa: usize, na: usize) {
        for i in 0..na {
            self.a[dest + i] = self.temp[pa + i];
        }
    }

    /// `CopyB` of `merge_lo`: the rest of `b`, then the last element of `a`.
    fn copy_b_lo(&mut self, dest: usize, pa: usize, pb: usize, nb: usize) {
        for i in 0..nb {
            self.a[dest + i] = self.a[pb + i];
        }
        self.a[dest + nb] = self.temp[pa];
    }

    /// `merge_hi`: merges `na > nb` elements at `base_a` with `nb` at `base_b`, `b`
    /// copied to the temporary array, from the right.
    fn merge_hi(&mut self, base_a: usize, mut na: usize, base_b: usize, mut nb: usize) {
        self.temp.clear();
        self.temp.extend_from_slice(&self.a[base_b..base_b + nb]);
        // Positions of the last elements (as signed: they may step before the start).
        let mut dest = (base_b + nb - 1) as isize;
        let mut pa = (base_a + na - 1) as isize; // in the list
        let mut pb = (nb - 1) as isize; // in temp
        let ba = base_a as isize;
        self.a[dest as usize] = self.a[pa as usize];
        dest -= 1;
        pa -= 1;
        na -= 1;
        if na == 0 {
            return self.finish_hi(dest, nb);
        }
        if nb == 1 {
            return self.copy_a_hi(dest, pa, pb, na);
        }
        let mut min_gallop = self.min_gallop;
        loop {
            let mut acount = 0;
            let mut bcount = 0;
            loop {
                if self.lt(self.temp[pb as usize], self.a[pa as usize]) {
                    self.a[dest as usize] = self.a[pa as usize];
                    dest -= 1;
                    pa -= 1;
                    acount += 1;
                    bcount = 0;
                    na -= 1;
                    if na == 0 {
                        return self.finish_hi(dest, nb);
                    }
                    if acount >= min_gallop {
                        break;
                    }
                } else {
                    self.a[dest as usize] = self.temp[pb as usize];
                    dest -= 1;
                    pb -= 1;
                    bcount += 1;
                    acount = 0;
                    nb -= 1;
                    if nb == 1 {
                        return self.copy_a_hi(dest, pa, pb, na);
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
                let k = self.gallop_right(self.temp[pb as usize], Slot::List(base_a), na, na - 1);
                let k = na - k;
                acount = k;
                if k > 0 {
                    let k = k as isize;
                    dest -= k;
                    pa -= k;
                    // memmove(dest + 1, pa + 1, k) within the list, moving right.
                    for i in (1..=k).rev() {
                        self.a[(dest + i) as usize] = self.a[(pa + i) as usize];
                    }
                    na -= k as usize;
                    if na == 0 {
                        return self.finish_hi(dest, nb);
                    }
                }
                self.a[dest as usize] = self.temp[pb as usize];
                dest -= 1;
                pb -= 1;
                nb -= 1;
                if nb == 1 {
                    return self.copy_a_hi(dest, pa, pb, na);
                }
                let k = self.gallop_left(self.a[pa as usize], Slot::Temp(0), nb, nb - 1);
                let k = nb - k;
                bcount = k;
                if k > 0 {
                    let k = k as isize;
                    dest -= k;
                    pb -= k;
                    for i in 1..=k {
                        self.a[(dest + i) as usize] = self.temp[(pb + i) as usize];
                    }
                    nb -= k as usize;
                    if nb == 1 {
                        return self.copy_a_hi(dest, pa, pb, na);
                    }
                    if nb == 0 {
                        return self.finish_hi(dest, nb);
                    }
                }
                self.a[dest as usize] = self.a[pa as usize];
                dest -= 1;
                pa -= 1;
                na -= 1;
                if na == 0 {
                    return self.finish_hi(dest, nb);
                }
                if !(acount >= MIN_GALLOP || bcount >= MIN_GALLOP) {
                    break;
                }
            }
            min_gallop += 1;
            self.min_gallop = min_gallop;
            let _ = ba;
        }
    }

    /// `Succeed` of `merge_hi`: the first `nb` elements of the temporary array end at
    /// `dest`.
    fn finish_hi(&mut self, dest: isize, nb: usize) {
        let start = dest - (nb as isize - 1);
        for i in 0..nb {
            self.a[(start + i as isize) as usize] = self.temp[i];
        }
    }

    /// `CopyA` of `merge_hi`: the rest of `a` moves right, the first of `b` goes before.
    fn copy_a_hi(&mut self, dest: isize, pa: isize, pb: isize, na: usize) {
        let na_i = na as isize;
        // memmove(dest + 1 - na, pa + 1 - na, na), moving right.
        for i in (0..na_i).rev() {
            self.a[(dest + 1 - na_i + i) as usize] = self.a[(pa + 1 - na_i + i) as usize];
        }
        self.a[(dest - na_i) as usize] = self.temp[pb as usize];
    }
}

/// Where a gallop searches: the list or the temporary array, from a base.
#[derive(Clone, Copy)]
enum Slot {
    List(usize),
    Temp(usize),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lt(a: f64, b: f64) -> bool {
        a < b
    }

    #[test]
    fn orders_like_any_stable_sort_without_nan() {
        // A deterministic pseudo-random sequence with many equal keys.
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        for n in [0usize, 1, 2, 3, 31, 64, 65, 200, 1000, 5000] {
            let values: Vec<(f64, usize)> = (0..n)
                .map(|i| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (((state >> 40) % 50) as f64, i)
                })
                .collect();
            let ours = sorted(&values, |a, b| a.0 < b.0);
            let mut expected = values.clone();
            expected.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert_eq!(ours, expected);
        }
        assert_eq!(sorted(&[3.0, 1.0, 2.0], lt), vec![1.0, 2.0, 3.0]);
    }
}
