//! `ndarray.sort()` of a float64 array as numpy 2.4.6 runs it on x86-64 with AVX2
//! (`X86_V3`): the AVX2 quicksort of x86-simd-sort
//! (`numpy/_core/src/npysort/x86-simd-sort/src`, `xss-common-qsort.h`,
//! `xss-network-qsort.hpp`, `xss-pivot-selection.hpp`, `avx2-64bit-qsort.hpp`,
//! `avx2-emu-funcs.hpp`), emulated lane by lane, with the `std::sort` of libstdc++ it
//! falls back to.
//!
//! The emulation matters for the zeros only: `0.0` and `-0.0` compare equal, so a sort may
//! leave them in any order, and the vector minimum and maximum (`vminpd`, `vmaxpd`) return
//! their second operand for equal values, which can even turn one zero into the other.
//! `np.unique` keeps the first zero of the sorted array, so its sign is the one this sort
//! puts first. The other values come out sorted as by any sort.
//!
//! numpy picks the kernel by the CPU at run time: AVX-512 machines use the AVX-512 networks
//! and other architectures Highway's sort, which can order the zeros differently. The
//! reference is recorded on an `X86_V3` machine, and this module follows that kernel.

/// The lanes of an AVX2 register of four doubles.
const LANES: usize = 4;

/// `network_sort_threshold` of `avx2_vector<double>`: the sorting networks take up to 64
/// elements.
const NETWORK_SORT_THRESHOLD: usize = 64;

/// `partition_unroll_factor` of `avx2_vector<double>`.
const UNROLL: usize = 8;

/// libstdc++'s `_S_threshold` of `std::sort`.
const STD_SORT_THRESHOLD: usize = 16;

/// An AVX2 register of four doubles, lane 0 first.
type Reg = [f64; LANES];

/// `_mm256_min_pd(x, y)`: per lane `x < y ? x : y`, the second operand for equal values.
fn min(x: Reg, y: Reg) -> Reg {
    std::array::from_fn(|lane| if x[lane] < y[lane] { x[lane] } else { y[lane] })
}

/// `_mm256_max_pd(x, y)`: per lane `x > y ? x : y`, the second operand for equal values.
fn max(x: Reg, y: Reg) -> Reg {
    std::array::from_fn(|lane| if x[lane] > y[lane] { x[lane] } else { y[lane] })
}

/// `_mm256_permute4x64_pd(v, imm)`: lane `i` takes lane `(imm >> 2i) & 3`.
fn permute(v: Reg, imm: u8) -> Reg {
    std::array::from_fn(|lane| v[usize::from((imm >> (2 * lane)) & 3)])
}

/// `_mm256_blend_pd(a, b, imm)`: lane `i` from `b` where bit `i` of `imm` is set.
fn blend(a: Reg, b: Reg, imm: u8) -> Reg {
    std::array::from_fn(|lane| {
        if imm >> lane & 1 == 1 {
            b[lane]
        } else {
            a[lane]
        }
    })
}

/// `COEX(a, b)`: `a = min(a, b)`, `b = max(a, b)` of the old `a`.
fn coex(a: &mut Reg, b: &mut Reg) {
    let old = *a;
    *a = min(*a, *b);
    *b = max(old, *b);
}

/// `swap_n<scale>` of `avx2_64bit_swizzle_ops`.
fn swap_n(v: Reg, scale: usize) -> Reg {
    if scale == 2 {
        permute(v, 0b1011_0001)
    } else {
        permute(v, 0b0100_1110)
    }
}

/// `reverse_n<scale>` of `avx2_64bit_swizzle_ops`.
fn reverse_n(v: Reg, scale: usize) -> Reg {
    if scale == 2 {
        swap_n(v, 2)
    } else {
        permute(v, 0b0001_1011)
    }
}

/// `merge_n<scale>` of `avx2_64bit_swizzle_ops`.
fn merge_n(reg: Reg, other: Reg, scale: usize) -> Reg {
    if scale == 2 {
        blend(reg, other, 0b0101)
    } else {
        blend(reg, other, 0b0011)
    }
}

/// The compare-exchange pairs of `bitonic_sort_n_vec` (`optimal_sort_4`, `_8`, `_16`).
fn column_network(count: usize) -> &'static [(usize, usize)] {
    match count {
        2 => &[(0, 1)],
        4 => &[(0, 2), (1, 3), (0, 1), (2, 3), (1, 2)],
        8 => &[
            (0, 2),
            (1, 3),
            (4, 6),
            (5, 7),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
            (0, 1),
            (2, 3),
            (4, 5),
            (6, 7),
            (2, 4),
            (3, 5),
            (1, 4),
            (3, 6),
            (1, 2),
            (3, 4),
            (5, 6),
        ],
        16 => &[
            (0, 13),
            (1, 12),
            (2, 15),
            (3, 14),
            (4, 8),
            (5, 6),
            (7, 11),
            (9, 10),
            (0, 5),
            (1, 7),
            (2, 9),
            (3, 4),
            (6, 13),
            (8, 14),
            (10, 15),
            (11, 12),
            (0, 1),
            (2, 3),
            (4, 5),
            (6, 8),
            (7, 9),
            (10, 11),
            (12, 13),
            (14, 15),
            (0, 2),
            (1, 3),
            (4, 10),
            (5, 11),
            (6, 7),
            (8, 9),
            (12, 14),
            (13, 15),
            (1, 2),
            (3, 12),
            (4, 6),
            (5, 7),
            (8, 10),
            (9, 11),
            (13, 14),
            (1, 4),
            (2, 6),
            (5, 8),
            (7, 10),
            (9, 13),
            (11, 14),
            (2, 4),
            (3, 6),
            (9, 12),
            (11, 13),
            (3, 5),
            (6, 8),
            (7, 9),
            (10, 12),
            (3, 4),
            (5, 6),
            (7, 8),
            (9, 10),
            (11, 12),
            (6, 7),
            (8, 9),
        ],
        _ => &[],
    }
}

/// `COEX` of two registers of a slice.
fn coex_at(regs: &mut [Reg], i: usize, j: usize) {
    let (mut a, mut b) = (regs[i], regs[j]);
    coex(&mut a, &mut b);
    regs[i] = a;
    regs[j] = b;
}

/// `internal_merge_n_vec<numVecs, scale, first>`.
fn internal_merge(regs: &mut [Reg], scale: usize) {
    let mut first = true;
    let mut scale = scale;
    while scale > 1 {
        for v in regs.iter_mut() {
            let mut other = if first {
                reverse_n(*v, scale)
            } else {
                swap_n(*v, scale)
            };
            coex(&mut other, v);
            *v = merge_n(*v, other, scale);
        }
        first = false;
        scale /= 2;
    }
}

/// `merge_substep_n_vec<numVecs, scale>`: the halves of the registers merged, then each
/// half on its own, down to single registers.
fn merge_substep(regs: &mut [Reg], scale: usize) {
    let mut width = regs.len();
    while width > 1 {
        for block in regs.chunks_mut(width) {
            for reg in &mut block[width / 2..] {
                *reg = reverse_n(*reg, scale);
            }
            for i in 0..width / 2 {
                coex_at(block, i, width - 1 - i);
            }
        }
        width /= 2;
    }
}

/// `sort_vectors<numVecs>`: the columns sorted by the network, then merged into one sorted
/// run in register order.
fn sort_vectors(regs: &mut [Reg]) {
    for &(i, j) in column_network(regs.len()) {
        coex_at(regs, i, j);
    }
    for scale in [2, 4] {
        merge_substep(regs, scale);
        internal_merge(regs, scale);
    }
}

/// `sort_n<64>` of up to 64 elements: the smallest register count that holds them, the
/// lanes beyond the elements filled with `+inf`.
fn sort_n(arr: &mut [f64]) {
    let n = arr.len();
    let mut count = NETWORK_SORT_THRESHOLD / LANES;
    while count > 1 && n * 2 <= count * LANES {
        count /= 2;
    }
    let mut regs: Vec<Reg> = (0..count)
        .map(|index| {
            std::array::from_fn(|lane| *arr.get(index * LANES + lane).unwrap_or(&f64::INFINITY))
        })
        .collect();
    sort_vectors(&mut regs);
    for (slot, value) in arr.iter_mut().zip(regs.iter().flatten()) {
        *slot = *value;
    }
}

/// `loadu` of four elements from `index`.
fn load(arr: &[f64], index: usize) -> Reg {
    std::array::from_fn(|lane| arr.get(index + lane).copied().unwrap_or(f64::NAN))
}

/// `storeu` of a register at `index`.
fn store(arr: &mut [f64], index: usize, reg: Reg) {
    for (lane, value) in reg.into_iter().enumerate() {
        if let Some(slot) = arr.get_mut(index + lane) {
            *slot = value;
        }
    }
}

/// `avx2_emu_reduce_min64`.
fn reduce_min(v: Reg) -> f64 {
    let inter = min(v, permute(v, 0b1011_0001));
    if inter[3] < inter[0] {
        inter[3]
    } else {
        inter[0]
    }
}

/// `avx2_emu_reduce_max64`.
fn reduce_max(v: Reg) -> f64 {
    let inter = max(v, permute(v, 0b1011_0001));
    if inter[0] < inter[3] {
        inter[3]
    } else {
        inter[0]
    }
}

/// `std::min(a, b, comp)` with `a < b`: `b` only when it is smaller.
fn std_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// `std::max(a, b, comp)` with `a < b`: `b` only when it is larger.
fn std_max(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}

/// The running minimum and maximum of a partition.
struct Bounds {
    smallest: f64,
    biggest: f64,
    min_vec: Reg,
    max_vec: Reg,
}

/// `partition_vec`: the elements below the pivot stored at `l_store` in their order, the
/// others at the end of the register stored at `r_store` in reverse order (both stores
/// write the whole register); the count of the others.
fn partition_vec(
    arr: &mut [f64],
    l_store: usize,
    r_store: usize,
    curr: Reg,
    pivot: f64,
    bounds: &mut Bounds,
) -> usize {
    let mut temp = [0.0; LANES];
    let mut left = 0;
    let mut right = LANES;
    for value in curr {
        if value >= pivot {
            right -= 1;
            temp[right] = value;
        } else {
            temp[left] = value;
            left += 1;
        }
    }
    store(arr, l_store, temp);
    store(arr, r_store, temp);
    bounds.min_vec = min(curr, bounds.min_vec);
    bounds.max_vec = max(curr, bounds.max_vec);
    LANES - left
}

/// The scalar head of both partitions: `(right - left) % 4` elements moved so that the rest
/// is a multiple of four long.
fn partition_head(
    arr: &mut [f64],
    left: &mut usize,
    right: &mut usize,
    pivot: f64,
    bounds: &mut Bounds,
) {
    for _ in 0..(*right - *left) % LANES {
        let value = arr[*left];
        bounds.smallest = std_min(bounds.smallest, value);
        bounds.biggest = std_max(bounds.biggest, value);
        if value < pivot {
            *left += 1;
        } else {
            *right -= 1;
            arr.swap(*left, *right);
        }
    }
}

/// `(l_store + unpartitioned + 4) - right < left - l_store` in `size_t` arithmetic: whether
/// the next register is loaded from the right.
fn load_from_right(l_store: usize, unpartitioned: usize, left: usize, right: usize) -> bool {
    (l_store.wrapping_add(unpartitioned).wrapping_add(LANES)).wrapping_sub(right)
        < left.wrapping_sub(l_store)
}

/// `partition`: the elements of `[left, right)` split around the pivot; the index of the
/// first element not below it.
fn partition(
    arr: &mut [f64],
    mut left: usize,
    mut right: usize,
    pivot: f64,
    bounds: &mut Bounds,
) -> usize {
    partition_head(arr, &mut left, &mut right, pivot, bounds);
    if left == right {
        return left;
    }
    bounds.min_vec = [bounds.smallest; LANES];
    bounds.max_vec = [bounds.biggest; LANES];
    if right - left == LANES {
        let vec = load(arr, left);
        let ge = partition_vec(arr, left, left, vec, pivot, bounds);
        bounds.smallest = reduce_min(bounds.min_vec);
        bounds.biggest = reduce_max(bounds.max_vec);
        return left + LANES - ge;
    }
    let vec_left = load(arr, left);
    let vec_right = load(arr, right - LANES);
    let mut unpartitioned = right - left - LANES;
    let mut l_store = left;
    left += LANES;
    right -= LANES;
    while right != left {
        let curr = if load_from_right(l_store, unpartitioned, left, right) {
            right -= LANES;
            load(arr, right)
        } else {
            let curr = load(arr, left);
            left += LANES;
            curr
        };
        let ge = partition_vec(arr, l_store, l_store + unpartitioned, curr, pivot, bounds);
        l_store += LANES - ge;
        unpartitioned -= LANES;
    }
    for vec in [vec_left, vec_right] {
        let ge = partition_vec(arr, l_store, l_store + unpartitioned, vec, pivot, bounds);
        l_store += LANES - ge;
        unpartitioned = unpartitioned.wrapping_sub(LANES);
    }
    bounds.smallest = reduce_min(bounds.min_vec);
    bounds.biggest = reduce_max(bounds.max_vec);
    l_store
}

/// `partition_unrolled<8>`: the partition of eight registers at a time, the plain one for
/// fewer than 96 elements.
fn partition_unrolled(
    arr: &mut [f64],
    mut left: usize,
    mut right: usize,
    pivot: f64,
    bounds: &mut Bounds,
) -> usize {
    if right - left < 3 * UNROLL * LANES {
        return partition(arr, left, right, pivot, bounds);
    }
    partition_head(arr, &mut left, &mut right, pivot, bounds);
    let mut unpartitioned = right - left - LANES;
    let mut l_store = left;
    bounds.min_vec = [bounds.smallest; LANES];
    bounds.max_vec = [bounds.biggest; LANES];
    let to_align = ((right - left) / LANES) % UNROLL;
    let vec_align: Vec<Reg> = (0..to_align).map(|i| load(arr, left + i * LANES)).collect();
    left += to_align * LANES;
    let vec_left: Vec<Reg> = (0..UNROLL).map(|i| load(arr, left + LANES * i)).collect();
    let vec_right: Vec<Reg> = (0..UNROLL)
        .map(|i| load(arr, right - LANES * (UNROLL - i)))
        .collect();
    left += UNROLL * LANES;
    right -= UNROLL * LANES;
    while right != left {
        let curr: Vec<Reg> = if load_from_right(l_store, unpartitioned, left, right) {
            right -= UNROLL * LANES;
            (0..UNROLL).map(|i| load(arr, right + i * LANES)).collect()
        } else {
            let curr = (0..UNROLL).map(|i| load(arr, left + i * LANES)).collect();
            left += UNROLL * LANES;
            curr
        };
        for vec in curr {
            let ge = partition_vec(arr, l_store, l_store + unpartitioned, vec, pivot, bounds);
            l_store += LANES - ge;
            unpartitioned = unpartitioned.wrapping_sub(LANES);
        }
    }
    for vec in vec_left.into_iter().chain(vec_right).chain(vec_align) {
        let ge = partition_vec(
            arr,
            l_store,
            l_store.wrapping_add(unpartitioned),
            vec,
            pivot,
            bounds,
        );
        l_store += LANES - ge;
        unpartitioned = unpartitioned.wrapping_sub(LANES);
    }
    bounds.smallest = reduce_min(bounds.min_vec);
    bounds.biggest = reduce_max(bounds.max_vec);
    l_store
}

/// What `get_pivot_smart` found.
enum Pivot {
    /// Partition around the value.
    Normal(f64),
    /// The range holds one value: it is sorted.
    Sorted,
    /// The range holds two values: partition around the larger, then it is sorted.
    Only2Values(f64),
}

/// `get_pivot_near_constant`: a sample of one value, looked for a second and a third.
fn pivot_near_constant(arr: &[f64], common: f64, left: usize, right: usize) -> Pivot {
    let mut index = left;
    let mut value1 = 0.0;
    let mut value2 = 0.0;
    while index <= right - LANES {
        if load(arr, index).iter().any(|value| *value != common) {
            break;
        }
        index += LANES;
    }
    while index <= right {
        if arr[index] != common {
            value1 = arr[index];
            break;
        }
        index += 1;
    }
    if index == right + 1 {
        return Pivot::Sorted;
    }
    while index <= right - LANES {
        let data = load(arr, index);
        if data.iter().any(|value| *value != common) && data.iter().any(|value| *value != value1) {
            break;
        }
        index += LANES;
    }
    while index <= right {
        if arr[index] != common && arr[index] != value1 {
            value2 = arr[index];
            break;
        }
        index += 1;
    }
    if index == right + 1 {
        return Pivot::Only2Values(std_max(value1, common));
    }
    Pivot::Normal(std_max(
        std_min(value1, value2),
        std_min(std_max(value1, value2), common),
    ))
}

/// `get_pivot_smart` of a range of more than 64 elements: the median of 16 sampled elements,
/// the next float above it where it is the smallest sample.
fn pivot_smart(arr: &[f64], left: usize, right: usize) -> Pivot {
    let delta = ((right - LANES) - left) / 4;
    let mut regs: Vec<Reg> = (0..4).map(|i| load(arr, left + delta * i)).collect();
    sort_vectors(&mut regs);
    let samples: Vec<f64> = regs.into_iter().flatten().collect();
    let (smallest, median, largest) = (samples[0], samples[8], samples[15]);
    if smallest == largest {
        pivot_near_constant(arr, median, left, right)
    } else if median != smallest && median != largest {
        Pivot::Normal(median)
    } else if median == smallest {
        Pivot::Normal(next_up(median))
    } else {
        Pivot::Normal(median)
    }
}

/// `std::nextafter(value, +inf)` of a finite value.
fn next_up(value: f64) -> f64 {
    if value == 0.0 {
        f64::from_bits(1)
    } else if value > 0.0 {
        f64::from_bits(value.to_bits() + 1)
    } else {
        f64::from_bits(value.to_bits() - 1)
    }
}

/// `qsort_`: the ranges still to sort, each with its remaining depth, on a stack of its own
/// (the ranges are disjoint, so the order in which they are sorted changes nothing).
fn qsort(arr: &mut [f64], max_iters: usize) {
    let mut pending: Vec<(usize, usize, usize)> = vec![(0, arr.len() - 1, max_iters)];
    while let Some((left, right, iters)) = pending.pop() {
        if iters == 0 {
            std_sort(&mut arr[left..=right]);
            continue;
        }
        if right + 1 - left <= NETWORK_SORT_THRESHOLD {
            sort_n(&mut arr[left..=right]);
            continue;
        }
        let (pivot, only_two) = match pivot_smart(arr, left, right) {
            Pivot::Sorted => continue,
            Pivot::Normal(pivot) => (pivot, false),
            Pivot::Only2Values(pivot) => (pivot, true),
        };
        let mut bounds = Bounds {
            smallest: f64::INFINITY,
            biggest: f64::NEG_INFINITY,
            min_vec: [f64::INFINITY; LANES],
            max_vec: [f64::NEG_INFINITY; LANES],
        };
        let pivot_index = partition_unrolled(arr, left, right + 1, pivot, &mut bounds);
        if only_two {
            continue;
        }
        if pivot != bounds.biggest {
            pending.push((pivot_index, right, iters - 1));
        }
        if pivot != bounds.smallest {
            pending.push((left, pivot_index - 1, iters - 1));
        }
    }
}

/// `ndarray.sort()` of a float64 array (`kind="quicksort"`) as numpy 2.4.6 sorts it on an
/// `X86_V3` CPU: NaN replaced by `+inf` for the sort and written as NaN to the end after it,
/// then `xss_qsort`.
pub fn sort(arr: &mut [f64]) {
    let n = arr.len();
    if n <= 1 {
        return;
    }
    let mut nan_count = 0;
    for value in arr.iter_mut() {
        if value.is_nan() {
            *value = f64::INFINITY;
            nan_count += 1;
        }
    }
    qsort(arr, 2 * floor_log2(n));
    for slot in arr.iter_mut().rev().take(nan_count) {
        *slot = f64::NAN;
    }
}

/// `(size_t)log2(n)` and libstdc++'s `std::__lg(n)` for `n > 0`.
fn floor_log2(n: usize) -> usize {
    (usize::BITS - 1 - n.leading_zeros()) as usize
}

// ---------------------------------------------------------------------------
// std::sort of libstdc++ with `a < b`
// ---------------------------------------------------------------------------

/// `std::sort`: the introsort loop, then the final insertion sort.
fn std_sort(arr: &mut [f64]) {
    if arr.is_empty() {
        return;
    }
    introsort_loop(arr, 2 * floor_log2(arr.len()));
    final_insertion_sort(arr);
}

/// `std::__introsort_loop`: ranges of more than 16 elements partitioned, the right part
/// first, a heap sort where the depth runs out.
fn introsort_loop(arr: &mut [f64], depth_limit: usize) {
    let mut pending: Vec<(usize, usize, usize)> = vec![(0, arr.len(), depth_limit)];
    while let Some((first, mut last, mut depth)) = pending.pop() {
        while last - first > STD_SORT_THRESHOLD {
            if depth == 0 {
                heap_sort(&mut arr[first..last]);
                break;
            }
            depth -= 1;
            let cut = unguarded_partition_pivot(arr, first, last);
            pending.push((cut, last, depth));
            last = cut;
        }
    }
}

/// `std::__unguarded_partition_pivot`: the median of three moved to the front, then the
/// unguarded partition around it.
fn unguarded_partition_pivot(arr: &mut [f64], first: usize, last: usize) -> usize {
    let mid = first + (last - first) / 2;
    move_median_to_first(arr, first, first + 1, mid, last - 1);
    let mut low = first + 1;
    let mut high = last;
    loop {
        while arr[low] < arr[first] {
            low += 1;
        }
        high -= 1;
        while arr[first] < arr[high] {
            high -= 1;
        }
        if low >= high {
            return low;
        }
        arr.swap(low, high);
        low += 1;
    }
}

/// `std::__move_median_to_first`.
fn move_median_to_first(arr: &mut [f64], result: usize, a: usize, b: usize, c: usize) {
    let median = if arr[a] < arr[b] {
        if arr[b] < arr[c] {
            b
        } else if arr[a] < arr[c] {
            c
        } else {
            a
        }
    } else if arr[a] < arr[c] {
        a
    } else if arr[b] < arr[c] {
        c
    } else {
        b
    };
    arr.swap(result, median);
}

/// `std::__final_insertion_sort`.
fn final_insertion_sort(arr: &mut [f64]) {
    if arr.len() > STD_SORT_THRESHOLD {
        insertion_sort(&mut arr[..STD_SORT_THRESHOLD]);
        for index in STD_SORT_THRESHOLD..arr.len() {
            unguarded_linear_insert(arr, index);
        }
    } else {
        insertion_sort(arr);
    }
}

/// `std::__insertion_sort`.
fn insertion_sort(arr: &mut [f64]) {
    for index in 1..arr.len() {
        let value = arr[index];
        if value < arr[0] {
            arr.copy_within(0..index, 1);
            arr[0] = value;
        } else {
            unguarded_linear_insert(arr, index);
        }
    }
}

/// `std::__unguarded_linear_insert`.
fn unguarded_linear_insert(arr: &mut [f64], mut last: usize) {
    let value = arr[last];
    while last > 0 && value < arr[last - 1] {
        arr[last] = arr[last - 1];
        last -= 1;
    }
    arr[last] = value;
}

/// `std::__partial_sort(first, last, last)`: `std::__make_heap`, then `std::__sort_heap`.
fn heap_sort(arr: &mut [f64]) {
    let len = arr.len();
    if len >= 2 {
        let mut parent = (len - 2) / 2;
        loop {
            let value = arr[parent];
            adjust_heap(arr, parent, len, value);
            if parent == 0 {
                break;
            }
            parent -= 1;
        }
    }
    let mut last = len;
    while last > 1 {
        last -= 1;
        let value = arr[last];
        arr[last] = arr[0];
        adjust_heap(arr, 0, last, value);
    }
}

/// `std::__adjust_heap`, with `std::__push_heap`.
fn adjust_heap(arr: &mut [f64], mut hole: usize, len: usize, value: f64) {
    let top = hole;
    let mut child = hole;
    while child < (len - 1) / 2 {
        child = 2 * (child + 1);
        if arr[child] < arr[child - 1] {
            child -= 1;
        }
        arr[hole] = arr[child];
        hole = child;
    }
    if len & 1 == 0 && child == (len - 2) / 2 {
        child = 2 * (child + 1);
        arr[hole] = arr[child - 1];
        hole = child - 1;
    }
    let mut parent = hole.wrapping_sub(1) / 2;
    while hole > top && arr[parent] < value {
        arr[hole] = arr[parent];
        hole = parent;
        parent = hole.wrapping_sub(1) / 2;
    }
    arr[hole] = value;
}
