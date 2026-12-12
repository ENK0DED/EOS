//! `np.argsort(a)` with its default `kind="quicksort"`, which is not stable: the order of
//! equal values is the one numpy 2.4.6 leaves them in.
//!
//! numpy picks the sort by dtype (`npysort/quicksort.cpp`, `PyArray_ArgSort`):
//!
//! - int64 and float64 go to x86-simd-sort (`x86_simd_argsort.dispatch.cpp`) on a processor
//!   with AVX2 (numpy's `X86_V3` target; one with AVX-512, `X86_V4`, takes another
//!   network of 8 lanes, not ported): [`argsort_i64`], [`argsort_f64`].
//! - bool, datetime64 and timedelta64 go to numpy's own introsort `aquicksort_`:
//!   [`argsort_by`] with `guarded = false`.
//! - object arrays go to the generic `npy_aquicksort`, which compares with the `<` of
//!   Python and stops its scans where they meet: [`argsort_by`] with `guarded = true`.
//!
//! Every function returns the positions in the order numpy's `argsort` gives. Checked
//! against numpy on 8,611 random arrays (2 to 5,000 values, few distinct values, nine in
//! ten equal, the largest int64 and infinities) and on McIlroy's adversarial inputs,
//! which reach the heap sorts; the golden case `numeric/numpy_argsort` keeps a part.

/// Lanes of an AVX2 register of 64-bit values.
const LANES: usize = 4;
/// Arrays up to this length are sorted by the bitonic network (`argsort_n<..., 256>`).
const NETWORK_MAX: usize = 256;
/// The position x86-simd-sort loads into lanes past the end (`zmm_max()` of `size_t`).
const PADDING: usize = usize::MAX;
/// `_mm256_permute4x64_epi64` controls: swap neighbours, swap halves, reverse.
const SWAP2: u8 = 0b1011_0001;
const SWAP4: u8 = 0b0100_1110;
const REVERSE: u8 = 0b0001_1011;
/// numpy's `SMALL_QUICKSORT`: partitions of at most this many more elements are sorted
/// by insertion.
const SMALL_QUICKSORT: usize = 15;
/// libstdc++'s `_S_threshold` of `std::sort`.
const STD_THRESHOLD: usize = 16;

/// The argsort reached a state numpy itself does not handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgsortError {
    /// x86-simd-sort pads the last register of a network with the largest value and the
    /// position `usize::MAX`. Equal keys never swap, so the padding stays behind the
    /// values; this is returned if it did not, which no input showed (3,320 arrays with
    /// `i64::MAX` and `inf` among their values).
    Padding,
}

impl std::fmt::Display for ArgsortError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Padding => f.write_str(
                "x86-simd-sort returned its padding position for values equal to the largest",
            ),
        }
    }
}

impl std::error::Error for ArgsortError {}

/// A 64-bit key of x86-simd-sort with the comparisons of its AVX2 vector type.
trait Key: Copy + PartialOrd {
    /// `type_max()`, the value of padding lanes.
    const MAX: Self;
    /// `type_min()`.
    const MIN: Self;
    /// `vtype::min(x, y)`.
    fn vmin(x: Self, y: Self) -> Self;
    /// `vtype::max(x, y)`.
    fn vmax(x: Self, y: Self) -> Self;
}

impl Key for i64 {
    const MAX: Self = Self::MAX;
    const MIN: Self = Self::MIN;
    // `avx2_emu_min`/`avx2_emu_max`: blends on `x > y`.
    fn vmin(x: Self, y: Self) -> Self {
        if x > y { y } else { x }
    }
    fn vmax(x: Self, y: Self) -> Self {
        if x > y { x } else { y }
    }
}

impl Key for f64 {
    const MAX: Self = Self::INFINITY;
    const MIN: Self = Self::NEG_INFINITY;
    // `_mm256_min_pd`/`_mm256_max_pd`: the second operand unless the first wins.
    fn vmin(x: Self, y: Self) -> Self {
        if x < y { x } else { y }
    }
    fn vmax(x: Self, y: Self) -> Self {
        if x > y { x } else { y }
    }
}

/// An AVX2 register of four keys and the register of their positions.
#[derive(Clone, Copy)]
struct Reg<K> {
    keys: [K; LANES],
    args: [usize; LANES],
}

/// `_mm256_permute4x64_epi64(v, control)`: lane `j` takes lane `(control >> 2j) & 3`.
fn permute<T: Copy>(v: [T; LANES], control: u8) -> [T; LANES] {
    let pick = |j: u32| v[usize::from((control >> (2 * j)) & 3)];
    [pick(0), pick(1), pick(2), pick(3)]
}

impl<K: Key> Reg<K> {
    fn permuted(self, control: u8) -> Self {
        Self {
            keys: permute(self.keys, control),
            args: permute(self.args, control),
        }
    }

    /// The key-value `cmp_merge` with a permutation of the register itself: lanes of
    /// `mask` take the larger, the others the smaller key; a lane whose key stays equal
    /// keeps its position.
    fn cmp_merge(&mut self, control: u8, mask: u8) {
        let other = self.permuted(control);
        let mut out = *self;
        for lane in 0..LANES {
            let (own, theirs) = (self.keys[lane], other.keys[lane]);
            let key = if (mask >> lane) & 1 == 1 {
                K::vmax(theirs, own)
            } else {
                K::vmin(theirs, own)
            };
            out.keys[lane] = key;
            out.args[lane] = if key == own {
                self.args[lane]
            } else {
                other.args[lane]
            };
        }
        *self = out;
    }

    /// `sort_reg_4lanes` of keys and positions.
    fn sort(&mut self) {
        self.cmp_merge(SWAP2, 0xA);
        self.cmp_merge(REVERSE, 0xC);
        self.cmp_merge(SWAP2, 0xA);
    }

    /// `bitonic_merge_reg_4lanes`.
    fn bitonic_merge(&mut self) {
        self.cmp_merge(SWAP4, 0xC);
        self.cmp_merge(SWAP2, 0xA);
    }
}

/// `COEX` of two registers: the smaller keys to `regs[a]`, positions swapped only where
/// the keys differ.
fn coex<K: Key>(regs: &mut [Reg<K>], a: usize, b: usize) {
    let (mut first, mut second) = (regs[a], regs[b]);
    for lane in 0..LANES {
        let (k1, k2) = (first.keys[lane], second.keys[lane]);
        let low = K::vmin(k1, k2);
        let high = K::vmax(k1, k2);
        if low != k1 {
            std::mem::swap(&mut first.args[lane], &mut second.args[lane]);
        }
        first.keys[lane] = low;
        second.keys[lane] = high;
    }
    regs[a] = first;
    regs[b] = second;
}

/// `bitonic_merge_n_vec`: the upper half reversed against the lower half, the cleaner,
/// then a merge in each register.
fn merge_registers<K: Key>(regs: &mut [Reg<K>]) {
    let count = regs.len();
    for i in 0..count / 2 {
        let upper = count - i - 1;
        regs[upper] = regs[upper].permuted(REVERSE);
        coex(regs, i, upper);
        regs[upper] = regs[upper].permuted(REVERSE);
    }
    let mut num = count / 2;
    while num >= 2 {
        for j in (0..count).step_by(num) {
            for i in 0..num / 2 {
                coex(regs, i + j, i + j + num / 2);
            }
        }
        num /= 2;
    }
    for reg in regs.iter_mut() {
        reg.bitonic_merge();
    }
}

/// `argsort_n<vtype, argtype, 256>` of `arg` (1 to 256 positions): registers padded with
/// the largest key, each sorted, then merged.
fn argsort_network<K: Key>(keys: &[K], arg: &mut [usize]) -> Result<(), ArgsortError> {
    let n = arg.len();
    let mut count = NETWORK_MAX / LANES;
    while count > 1 && n * 2 <= count * LANES {
        count /= 2;
    }
    let mut regs: Vec<Reg<K>> = (0..count)
        .map(|r| {
            let mut reg = Reg {
                keys: [K::MAX; LANES],
                args: [PADDING; LANES],
            };
            for lane in 0..LANES {
                if let Some(&position) = arg.get(r * LANES + lane) {
                    reg.args[lane] = position;
                    reg.keys[lane] = keys[position];
                }
            }
            reg
        })
        .collect();
    for reg in &mut regs {
        reg.sort();
    }
    let mut per = 2;
    while per <= count {
        for group in regs.chunks_mut(per) {
            merge_registers(group);
        }
        per *= 2;
    }
    for (slot, position) in arg.iter_mut().zip(regs.iter().flat_map(|reg| reg.args)) {
        if position == PADDING {
            return Err(ArgsortError::Padding);
        }
        *slot = position;
    }
    Ok(())
}

/// `get_pivot_64bit` of four lanes: the third smallest of four evenly spaced values of
/// `arg[left..=right]`.
fn pivot<K: Key>(keys: &[K], arg: &[usize], left: usize, right: usize) -> K {
    let size = (right - left) / 4;
    let mut sample = [1, 2, 3, 4].map(|i| keys[arg[left + i * size]]);
    sample.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    sample[2]
}

/// The smaller and the larger of the values seen by a partition (`smallest`,
/// `biggest`).
struct Extremes<K> {
    smallest: K,
    biggest: K,
}

impl<K: Key> Extremes<K> {
    fn see(&mut self, key: K) {
        if key < self.smallest {
            self.smallest = key;
        }
        if key > self.biggest {
            self.biggest = key;
        }
    }
}

/// `partition_vec_avx2`: the positions of keys below the pivot in lane order, then those
/// of keys not below it in reverse lane order (`avx2_double_compressstore64`), stored
/// whole at `l_store` and then at `r_store`. Returns how many are not below.
fn partition_register<K: Key>(
    arg: &mut [usize],
    l_store: usize,
    r_store: usize,
    reg: Reg<K>,
    pivot: K,
    extremes: &mut Extremes<K>,
) -> usize {
    let mut out = [0; LANES];
    let (mut low, mut high) = (0, LANES);
    for lane in 0..LANES {
        extremes.see(reg.keys[lane]);
        if reg.keys[lane] >= pivot {
            high -= 1;
            out[high] = reg.args[lane];
        } else {
            out[low] = reg.args[lane];
            low += 1;
        }
    }
    arg[l_store..l_store + LANES].copy_from_slice(&out);
    arg[r_store..r_store + LANES].copy_from_slice(&out);
    LANES - low
}

/// `argpartition_unrolled<vtype, argtype, 4>` of `arg[left..right]` (`right` exclusive,
/// more than 128 positions): returns the first position whose key is not below the
/// pivot.
fn partition<K: Key>(
    keys: &[K],
    arg: &mut [usize],
    left: usize,
    right: usize,
    pivot: K,
    extremes: &mut Extremes<K>,
) -> usize {
    const UNROLL: usize = 4;
    const BLOCK: usize = UNROLL * LANES;
    let (mut left, mut right) = (left, right);
    for _ in 0..(right - left) % BLOCK {
        let key = keys[arg[left]];
        extremes.see(key);
        if key < pivot {
            left += 1;
        } else {
            right -= 1;
            arg.swap(left, right);
        }
    }
    if left == right {
        return left;
    }
    let load = |arg: &[usize], at: usize| -> [Reg<K>; UNROLL] {
        std::array::from_fn(|i| {
            let mut args = [0; LANES];
            args.copy_from_slice(&arg[at + i * LANES..at + (i + 1) * LANES]);
            Reg {
                keys: args.map(|p| keys[p]),
                args,
            }
        })
    };
    let first = load(arg, left);
    let last = load(arg, right - BLOCK);
    // `r_store` can end below zero in C (`size_t` wraps); it is not used then.
    let mut r_store = right.wrapping_sub(LANES);
    let mut l_store = left;
    left += BLOCK;
    right -= BLOCK;
    while right != left {
        let block = if r_store.wrapping_add(LANES) - right < left - l_store {
            right -= BLOCK;
            load(arg, right)
        } else {
            let block = load(arg, left);
            left += BLOCK;
            block
        };
        for reg in block {
            let high = partition_register(arg, l_store, r_store, reg, pivot, extremes);
            l_store += LANES - high;
            r_store = r_store.wrapping_sub(high);
        }
    }
    for reg in first.into_iter().chain(last) {
        let high = partition_register(arg, l_store, r_store, reg, pivot, extremes);
        l_store += LANES - high;
        r_store = r_store.wrapping_sub(high);
    }
    l_store
}

/// `argsort_` of x86-simd-sort over `arg[left..=right]`.
fn simd_argsort<K: Key>(
    keys: &[K],
    arg: &mut [usize],
    left: usize,
    right: usize,
    max_iters: usize,
) -> Result<(), ArgsortError> {
    if max_iters == 0 {
        std_sort(&mut arg[left..=right], |a, b| keys[a] < keys[b]);
        return Ok(());
    }
    if right + 1 - left <= NETWORK_MAX {
        return argsort_network(keys, &mut arg[left..=right]);
    }
    let pivot = pivot(keys, arg, left, right);
    let mut extremes = Extremes {
        smallest: K::MAX,
        biggest: K::MIN,
    };
    let split = partition(keys, arg, left, right + 1, pivot, &mut extremes);
    if pivot != extremes.smallest {
        simd_argsort(keys, arg, left, split - 1, max_iters - 1)?;
    }
    if pivot != extremes.biggest {
        simd_argsort(keys, arg, split, right, max_iters - 1)?;
    }
    Ok(())
}

/// `floor(log2(n))` for `n > 0` (numpy's `npy_get_msb`, libstdc++'s `__lg`).
fn floor_log2(n: usize) -> usize {
    (usize::BITS - 1 - n.leading_zeros()) as usize
}

/// `xss_argsort`: an array that is already in order keeps the positions, else quicksort
/// with bitonic networks for at most 256 values and `std::sort` past `2 log2(n)` levels.
fn xss_argsort<K: Key>(keys: &[K]) -> Result<Vec<usize>, ArgsortError> {
    let n = keys.len();
    let mut arg: Vec<usize> = (0..n).collect();
    if n <= 1
        || keys
            .windows(2)
            .all(|pair| pair[1].partial_cmp(&pair[0]) != Some(std::cmp::Ordering::Less))
    {
        return Ok(arg);
    }
    simd_argsort(keys, &mut arg, 0, n - 1, 2 * floor_log2(n))?;
    Ok(arg)
}

/// Returns `np.argsort(values)` of an int64 array, on a processor with AVX2.
///
/// # Errors
///
/// [`ArgsortError::Padding`] where numpy returns a position out of bounds.
pub fn argsort_i64(values: &[i64]) -> Result<Vec<usize>, ArgsortError> {
    xss_argsort(values)
}

/// Returns `np.argsort(values)` of a float64 array, on a processor with AVX2. Zeros of
/// both signs are equal. With a NaN, numpy sorts with `std::sort` and NaN as the
/// largest value (`std_argsort_withnan`).
///
/// # Errors
///
/// [`ArgsortError::Padding`] where numpy returns a position out of bounds.
pub fn argsort_f64(values: &[f64]) -> Result<Vec<usize>, ArgsortError> {
    if values.len() > 1 && values.iter().any(|v| v.is_nan()) {
        let mut arg: Vec<usize> = (0..values.len()).collect();
        std_sort(&mut arg, |a, b| {
            let (x, y) = (values[a], values[b]);
            if !x.is_nan() && !y.is_nan() {
                x < y
            } else {
                !x.is_nan()
            }
        });
        return Ok(arg);
    }
    xss_argsort(values)
}

/// libstdc++'s `std::sort` of `arg` by `less`: introsort with median-of-three pivots, a
/// heap sort past `2 log2(n)` levels and a final insertion sort.
fn std_sort(arg: &mut [usize], mut less: impl FnMut(usize, usize) -> bool) {
    let n = arg.len();
    if n > 1 {
        introsort_loop(arg, 2 * floor_log2(n), &mut less);
        final_insertion_sort(arg, &mut less);
    }
}

fn introsort_loop(
    arg: &mut [usize],
    mut depth_limit: usize,
    less: &mut impl FnMut(usize, usize) -> bool,
) {
    let mut last = arg.len();
    while last > STD_THRESHOLD {
        if depth_limit == 0 {
            heap_sort(&mut arg[..last], less);
            return;
        }
        depth_limit -= 1;
        let cut = unguarded_partition_pivot(&mut arg[..last], less);
        introsort_loop(&mut arg[cut..last], depth_limit, less);
        last = cut;
    }
}

/// `__unguarded_partition_pivot`: the median of `[1]`, the middle and the last moved to
/// `[0]`, then the rest partitioned around it.
fn unguarded_partition_pivot(
    arg: &mut [usize],
    less: &mut impl FnMut(usize, usize) -> bool,
) -> usize {
    let last = arg.len();
    let mid = last / 2;
    let (a, b, c) = (1, mid, last - 1);
    let median = if less(arg[a], arg[b]) {
        if less(arg[b], arg[c]) {
            b
        } else if less(arg[a], arg[c]) {
            c
        } else {
            a
        }
    } else if less(arg[a], arg[c]) {
        a
    } else if less(arg[b], arg[c]) {
        c
    } else {
        b
    };
    arg.swap(0, median);
    let (mut first, mut last) = (1, last);
    loop {
        while less(arg[first], arg[0]) {
            first += 1;
        }
        last -= 1;
        while less(arg[0], arg[last]) {
            last -= 1;
        }
        if first >= last {
            return first;
        }
        arg.swap(first, last);
        first += 1;
    }
}

/// `__final_insertion_sort`.
fn final_insertion_sort(arg: &mut [usize], less: &mut impl FnMut(usize, usize) -> bool) {
    let n = arg.len();
    if n > STD_THRESHOLD {
        insertion_sort(&mut arg[..STD_THRESHOLD], less);
        for i in STD_THRESHOLD..n {
            unguarded_linear_insert(arg, i, less);
        }
    } else {
        insertion_sort(arg, less);
    }
}

/// `__insertion_sort`: an element below the first moves to the front, the others are
/// inserted from the right.
fn insertion_sort(arg: &mut [usize], less: &mut impl FnMut(usize, usize) -> bool) {
    for i in 1..arg.len() {
        if less(arg[i], arg[0]) {
            arg[..=i].rotate_right(1);
        } else {
            unguarded_linear_insert(arg, i, less);
        }
    }
}

/// `__unguarded_linear_insert` of `arg[last]`.
fn unguarded_linear_insert(
    arg: &mut [usize],
    mut last: usize,
    less: &mut impl FnMut(usize, usize) -> bool,
) {
    let value = arg[last];
    while last > 0 && less(value, arg[last - 1]) {
        arg[last] = arg[last - 1];
        last -= 1;
    }
    arg[last] = value;
}

/// `std::__partial_sort(first, last, last)`: `make_heap`, then `sort_heap`.
fn heap_sort(arg: &mut [usize], less: &mut impl FnMut(usize, usize) -> bool) {
    let len = arg.len();
    if len >= 2 {
        let mut parent = (len - 2) / 2;
        loop {
            let value = arg[parent];
            adjust_heap(arg, parent, len, value, less);
            if parent == 0 {
                break;
            }
            parent -= 1;
        }
    }
    let mut last = len;
    while last > 1 {
        last -= 1;
        let value = arg[last];
        arg[last] = arg[0];
        adjust_heap(&mut arg[..last], 0, last, value, less);
    }
}

/// `std::__adjust_heap` with `__push_heap`.
fn adjust_heap(
    arg: &mut [usize],
    mut hole: usize,
    len: usize,
    value: usize,
    less: &mut impl FnMut(usize, usize) -> bool,
) {
    let top = hole;
    let mut child = hole;
    while child < (len - 1) / 2 {
        child = 2 * (child + 1);
        if less(arg[child], arg[child - 1]) {
            child -= 1;
        }
        arg[hole] = arg[child];
        hole = child;
    }
    if len.is_multiple_of(2) && child == (len - 2) / 2 {
        child = 2 * (child + 1);
        arg[hole] = arg[child - 1];
        hole = child - 1;
    }
    let mut parent = hole.wrapping_sub(1) / 2;
    while hole > top && less(arg[parent], value) {
        arg[hole] = arg[parent];
        hole = parent;
        parent = hole.wrapping_sub(1) / 2;
    }
    arg[hole] = value;
}

/// Returns the argsort of `n` values that `less(i, j)` compares (value `i` below value
/// `j`) with numpy's own introsort: `aquicksort_` of bool, datetime64 and timedelta64
/// (`guarded = false`), or `npy_aquicksort` of object arrays, whose scans also stop where
/// they meet (`guarded = true`). Median of three, insertion sort for partitions of at
/// most 16 elements, a heap sort for partitions popped past `2 log2(n)` levels.
///
/// The guards change no result for a consistent order: the scan up stops at the same
/// place, and the place where the scan down stops is not used after they meet.
pub fn argsort_by(
    n: usize,
    guarded: bool,
    mut less: impl FnMut(usize, usize) -> bool,
) -> Vec<usize> {
    let mut t: Vec<usize> = (0..n).collect();
    if n == 0 {
        return t;
    }
    let depth_limit = isize::try_from(2 * floor_log2(n)).unwrap_or(isize::MAX);
    let mut stack: Vec<(usize, usize, isize)> = Vec::new();
    let (mut pl, mut pr, mut cdepth) = (0, n - 1, depth_limit);
    loop {
        if cdepth < 0 {
            aheapsort(&mut t[pl..=pr], &mut less);
        } else {
            while pr - pl > SMALL_QUICKSORT {
                let pm = pl + ((pr - pl) >> 1);
                if less(t[pm], t[pl]) {
                    t.swap(pm, pl);
                }
                if less(t[pr], t[pm]) {
                    t.swap(pr, pm);
                }
                if less(t[pm], t[pl]) {
                    t.swap(pm, pl);
                }
                let vp = t[pm];
                let (mut pi, mut pj) = (pl, pr - 1);
                t.swap(pm, pj);
                loop {
                    loop {
                        pi += 1;
                        if !(less(t[pi], vp) && (!guarded || pi < pj)) {
                            break;
                        }
                    }
                    loop {
                        pj -= 1;
                        if !(less(vp, t[pj]) && (!guarded || pi < pj)) {
                            break;
                        }
                    }
                    if pi >= pj {
                        break;
                    }
                    t.swap(pi, pj);
                }
                t.swap(pi, pr - 1);
                cdepth -= 1;
                if pi - pl < pr - pi {
                    stack.push((pi + 1, pr, cdepth));
                    pr = pi - 1;
                } else {
                    stack.push((pl, pi - 1, cdepth));
                    pl = pi + 1;
                }
            }
            for pi in pl + 1..=pr {
                let vi = t[pi];
                let mut pj = pi;
                while pj > pl && less(vi, t[pj - 1]) {
                    t[pj] = t[pj - 1];
                    pj -= 1;
                }
                t[pj] = vi;
            }
        }
        match stack.pop() {
            Some((l, r, depth)) => (pl, pr, cdepth) = (l, r, depth),
            None => return t,
        }
    }
}

/// numpy's `aheapsort_` (and `npy_aheapsort`), one-based as in C.
fn aheapsort(t: &mut [usize], less: &mut impl FnMut(usize, usize) -> bool) {
    let mut n = t.len();
    for l in (1..=n >> 1).rev() {
        let tmp = t[l - 1];
        sift_down(t, l, n, tmp, less);
    }
    while n > 1 {
        let tmp = t[n - 1];
        t[n - 1] = t[0];
        n -= 1;
        sift_down(t, 1, n, tmp, less);
    }
}

/// The inner loop of `aheapsort_`: `tmp` sinks from the one-based slot `i` of a heap of
/// `n` (`a[k]` is `t[k - 1]`).
fn sift_down(
    t: &mut [usize],
    mut i: usize,
    n: usize,
    tmp: usize,
    less: &mut impl FnMut(usize, usize) -> bool,
) {
    let mut j = i * 2;
    while j <= n {
        if j < n && less(t[j - 1], t[j]) {
            j += 1;
        }
        if less(tmp, t[j - 1]) {
            t[i - 1] = t[j - 1];
            i = j;
            j += j;
        } else {
            break;
        }
    }
    t[i - 1] = tmp;
}
