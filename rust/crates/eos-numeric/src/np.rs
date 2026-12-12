//! numpy functions as numpy 2.4 computes them for float64.
//!
//! Every function is replayed against golden cases in `tests/golden_np.rs`.

use std::borrow::Cow;

use crate::NdArray;

/// The distance numpy's interval search looks around its guess before it bisects
/// (`LIKELY_IN_CACHE_SIZE` of `compiled_base.c`).
const LIKELY_IN_CACHE_SIZE: usize = 8;

/// Where numpy's interval search finds a key among the sample points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interval {
    /// The key is less than the first point (`-1` in numpy).
    Left,
    /// The key is greater than the last point (`len` in numpy).
    Right,
    /// The index `j` the search stopped at; for ascending points `arr[j] <= key < arr[j + 1]`.
    At(usize),
}

/// Returns the interval of `key` in `arr`: `binary_search_with_guess` of numpy's
/// `compiled_base.c`, with every comparison in its order.
///
/// `arr` has at least two values and `key` is not NaN (numpy's `arr_interp` handles one
/// point and a NaN key before). The points may be unsorted or NaN: the result is then what
/// this sequence of comparisons gives, not a property of the points. `guess` is the
/// interval of the key before (0 for the first key).
fn binary_search_with_guess(key: f64, arr: &[f64], guess: usize) -> Interval {
    let len = arr.len();
    let mut imin = 0;
    let mut imax = len;
    // Keys outside of the range first.
    if key > arr[len - 1] {
        return Interval::Right;
    } else if key < arr[0] {
        return Interval::Left;
    }
    // Up to four points: a linear search from the second one.
    if len <= 4 {
        let mut i = 1;
        while i < len && key >= arr[i] {
            i += 1;
        }
        return Interval::At(i - 1);
    }
    let mut guess = guess;
    if guess > len - 3 {
        guess = len - 3;
    }
    if guess < 1 {
        guess = 1;
    }
    // The most likely values: guess - 1, guess, guess + 1.
    if key < arr[guess] {
        if key < arr[guess - 1] {
            imax = guess - 1;
            // A last attempt to restrict the search to items in the cache.
            if guess > LIKELY_IN_CACHE_SIZE && key >= arr[guess - LIKELY_IN_CACHE_SIZE] {
                imin = guess - LIKELY_IN_CACHE_SIZE;
            }
        } else {
            return Interval::At(guess - 1);
        }
    } else if key < arr[guess + 1] {
        return Interval::At(guess);
    } else if key < arr[guess + 2] {
        return Interval::At(guess + 1);
    } else {
        imin = guess + 2;
        if guess + LIKELY_IN_CACHE_SIZE + 1 < len && key < arr[guess + LIKELY_IN_CACHE_SIZE] {
            imax = guess + LIKELY_IN_CACHE_SIZE;
        }
    }
    // Bisection. With unsorted points it can end at `imin == 0`, numpy's index -1.
    while imin < imax {
        let imid = imin + ((imax - imin) >> 1);
        if key >= arr[imid] {
            imin = imid + 1;
        } else {
            imax = imid;
        }
    }
    match imin.checked_sub(1) {
        Some(index) => Interval::At(index),
        None => Interval::Left,
    }
}

/// Why `np.interp` has no result: the `ValueError` of numpy, whose message `Display`
/// writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpError {
    /// No points: "array of sample points is empty".
    Empty,
    /// Another number of values than points: "fp and xp are not of the same length."
    Lengths,
}

impl std::fmt::Display for InterpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Empty => "array of sample points is empty",
            Self::Lengths => "fp and xp are not of the same length.",
        })
    }
}

impl std::error::Error for InterpError {}

impl crate::PyException for InterpError {
    fn class_name(&self) -> &'static str {
        "ValueError"
    }
}

/// Returns `np.interp(x, xp, fp)` for an array `x`: the piecewise linear function through
/// the points `(xp, fp)` at every `x`, constant outside the points.
///
/// This is `arr_interp` of numpy 2.4 (`numpy/_core/src/multiarray/compiled_base.c`) step
/// by step: one point is a special case (its value everywhere, also for a NaN `x`), a NaN
/// `x` gives NaN, and the interval of each `x` is found by numpy's own search, which
/// starts at the interval of the `x` before. numpy requires increasing points without NaN
/// and checks neither: for other points the result is defined only by that search (which
/// values it compares in which order), and it depends on the values of `x` before. So an
/// array must be interpolated as a whole, not value by value: use [`try_interp`] only
/// where the reference passes a single number.
///
/// # Errors
///
/// [`InterpError`], the `ValueError` of numpy: for no points, and for another number of
/// values than points.
pub fn interp_array(x: &[f64], xp: &[f64], fp: &[f64]) -> Result<Vec<f64>, InterpError> {
    if xp.is_empty() {
        return Err(InterpError::Empty);
    }
    if xp.len() != fp.len() {
        return Err(InterpError::Lengths);
    }
    let len = xp.len();
    let left = fp[0];
    let right = fp[len - 1];
    if len == 1 {
        let (xp_val, fp_val) = (xp[0], fp[0]);
        return Ok(x
            .iter()
            .map(|&x_val| {
                if x_val < xp_val {
                    left
                } else if x_val > xp_val {
                    right
                } else {
                    fp_val
                }
            })
            .collect());
    }
    // numpy computes the slopes before the loop when there are at most as many points as
    // values of x, and on demand otherwise. Both are the same division.
    let slope_at = |j: usize| (fp[j + 1] - fp[j]) / (xp[j + 1] - xp[j]);
    let mut guess = 0;
    let mut result = Vec::with_capacity(x.len());
    for &x_val in x {
        if x_val.is_nan() {
            result.push(x_val);
            continue;
        }
        let interval = binary_search_with_guess(x_val, xp, guess);
        // The next search starts from this result; numpy limits -1 and `len` to its range.
        guess = match interval {
            Interval::Left => 0,
            Interval::Right => len,
            Interval::At(j) => j,
        };
        let value = match interval {
            Interval::Left => left,
            Interval::Right => right,
            Interval::At(j) if j == len - 1 || xp[j] == x_val => fp[j],
            Interval::At(j) => {
                let slope = slope_at(j);
                // If one direction gives NaN, numpy tries the other.
                let mut value = slope * (x_val - xp[j]) + fp[j];
                if value.is_nan() {
                    value = slope * (x_val - xp[j + 1]) + fp[j + 1];
                    if value.is_nan() && fp[j] == fp[j + 1] {
                        value = fp[j];
                    }
                }
                value
            }
        };
        result.push(value);
    }
    Ok(result)
}

/// Returns `np.interp(x, xp, fp)` for one number `x`: [`interp_array`] of that one value.
///
/// [`interp`] is the form for increasing points without NaN that asserts its lengths;
/// this one returns what numpy returns for any points and its `ValueError`s. For
/// increasing points without NaN the two return the same.
///
/// For increasing points without NaN this is the piecewise linear function through the
/// points: the value of the last point that is not right of `x` exactly at a point (of
/// repeated points the last counts), constant outside. Do not call it in a loop over the
/// values of an array the reference interpolates at once, see [`interp_array`].
///
/// # Errors
///
/// [`InterpError`] like [`interp_array`].
pub fn try_interp(x: f64, xp: &[f64], fp: &[f64]) -> Result<f64, InterpError> {
    Ok(interp_array(&[x], xp, fp)?[0])
}

/// Returns `np.interp(x, xp, fp)` for one value: the piecewise linear function through the
/// points `(xp, fp)` at `x`, constant outside the points.
///
/// `xp` must be increasing and without NaN, as numpy requires (it does not check either).
/// Where a point is repeated, the value of the last of them counts at the point itself.
/// For points numpy does not check, for an array `x` of such points and for numpy's
/// `ValueError`s use [`try_interp`] and [`interp_array`].
///
/// # Panics
///
/// If `xp` is empty or `fp` has another length, where numpy raises `ValueError`.
#[must_use]
pub fn interp(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    assert!(!xp.is_empty(), "array of sample points is empty");
    assert!(xp.len() == fp.len(), "fp and xp are not of the same length");
    let last = xp.len() - 1;
    if last == 0 {
        // One point: its value is left of it, right of it and on it, also for a NaN.
        return fp[0];
    }
    if x.is_nan() {
        return x;
    }
    if x > xp[last] {
        return fp[last];
    }
    if x < xp[0] {
        return fp[0];
    }
    // The last point that is not right of x.
    let j = xp.partition_point(|&point| point <= x) - 1;
    if j == last || xp[j] == x {
        return fp[j];
    }
    let slope = (fp[j + 1] - fp[j]) / (xp[j + 1] - xp[j]);
    let mut value = slope * (x - xp[j]) + fp[j];
    if value.is_nan() {
        // numpy tries from the other point, e.g. for an infinite value at one end.
        value = slope * (x - xp[j + 1]) + fp[j + 1];
        if value.is_nan() && fp[j] == fp[j + 1] {
            value = fp[j];
        }
    }
    value
}

/// The length up to which numpy adds a block with eight running sums.
const PAIRWISE_BLOCK: usize = 128;

/// Returns the sum of a block as numpy's `pairwise_sum` computes it.
fn pairwise_sum(values: &[f64]) -> f64 {
    let n = values.len();
    if n < 8 {
        let mut sum = -0.0;
        for &value in values {
            sum += value;
        }
        return sum;
    }
    if n <= PAIRWISE_BLOCK {
        let mut sums = [0.0; 8];
        sums.copy_from_slice(&values[..8]);
        let (chunks, rest) = values[8..].as_chunks::<8>();
        for chunk in chunks {
            for (sum, &value) in sums.iter_mut().zip(chunk) {
                *sum += value;
            }
        }
        let mut sum = ((sums[0] + sums[1]) + (sums[2] + sums[3]))
            + ((sums[4] + sums[5]) + (sums[6] + sums[7]));
        for &value in rest {
            sum += value;
        }
        return sum;
    }
    let mut half = n / 2;
    half -= half % 8;
    pairwise_sum(&values[..half]) + pairwise_sum(&values[half..])
}

/// Returns `np.sum(values)` of a one-dimensional float64 array.
///
/// numpy does not add from left to right: up to 128 values it keeps eight running sums,
/// above it splits the array in halves. A plain loop gives other bits from 8 values on.
/// The same holds for `values.sum()` and for a sum along the last axis, see [`sum_axis1`].
///
/// A one-dimensional view with a step (`a[::2]`, `a[::-1]`) is summed the same way: pass
/// its elements in the order of the index. So is an array of more dimensions that is
/// contiguous in memory, in C or in Fortran order: pass its elements in the order of the
/// memory. Every other array of more dimensions (a view with a step, a transposed view of
/// one, a broadcast one) is [`sum_nd`].
#[must_use]
pub fn sum(values: &[f64]) -> f64 {
    0.0 + pairwise_sum(values)
}

/// Returns `np.mean(values)` of a one-dimensional float64 array: [`sum`] divided by the
/// length. The layouts are those of [`sum`], every other one is [`mean_nd`].
///
/// An empty array gives NaN, like numpy (which also warns).
#[must_use]
pub fn mean(values: &[f64]) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let count = values.len() as f64;
    sum(values) / count
}

/// The number of elements numpy converts or copies at a time (`np.getbufsize()`).
///
/// The recorder refuses to record with another size.
pub const BUFFER_SIZE: usize = 8192;

/// Returns the sum numpy computes of values that it has to **convert** to float64 on the
/// way: `values.sum(dtype=np.float64)` and `np.add.reduce(values, dtype=np.float64)` of a
/// `float32` or int array.
///
/// Pass the values already converted to `f64` (each conversion is exact or rounds once,
/// like `as f64`). numpy reads such an array through a buffer of [`BUFFER_SIZE`]
/// elements: it sums each chunk like [`sum`] and adds the chunks from left to right. Up to
/// 8192 values the result is [`sum`]; above it differs in the last bits. The same holds
/// for an array of float64 that is not in aligned memory or not in native byte order
/// (golden cases cannot hold those, see `parity/README.md`).
///
/// The slice is an array that numpy walks with **one** stride: a one-dimensional array or
/// view (any step, the elements in the order of the index), or an array of more dimensions
/// that is contiguous in memory (the elements in the order of the memory). A view of more
/// dimensions with a step, e.g. every second row, is not that: numpy starts the chunks
/// again in every row or block of rows, and the result differs. That is
/// [`sum_converted_nd`], which takes the strides. Along an axis see
/// [`sum_axis1_converted`] and [`sum_axis0_converted`].
#[must_use]
pub fn sum_converted(values: &[f64]) -> f64 {
    let mut sum = 0.0;
    for chunk in values.chunks(BUFFER_SIZE) {
        sum += pairwise_sum(chunk);
    }
    sum
}

/// Returns `np.mean(values)` of an array that is not float64 and whose mean is: an int
/// array. [`sum_converted`] divided by the length, for the layouts of [`sum_converted`];
/// every other one is [`mean_converted_nd`].
///
/// `np.mean` of a `float32` array computes in float32 and is not this function, unless the
/// call passes `dtype=np.float64`. An empty array gives NaN, like numpy (which also warns).
#[must_use]
pub fn mean_converted(values: &[f64]) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let count = values.len() as f64;
    sum_converted(values) / count
}

/// How numpy 2.4 walks an array that it reduces to one value (`np.add.reduce` without an
/// axis): the order of the axes and the chunks it hands to the pairwise sum.
struct Walk {
    /// The axes from the outermost to the innermost one.
    order: Vec<usize>,
    /// The number of elements after which the chunks start again.
    block: usize,
    /// The number of elements numpy adds at a time.
    chunk: usize,
}

/// Returns `left * right` of a stride and a length, which cannot overflow here.
fn stride_times(stride: isize, length: usize) -> i128 {
    // Both fit 64 bits, so the product fits 128.
    (stride as i128) * (length as i128)
}

/// Returns how numpy walks an array of the given shape and strides without an empty axis.
///
/// This follows numpy's iterator (`nditer_constr.c`: `npyiter_find_best_axis_ordering`,
/// `npyiter_coalesce_axes` and `npyiter_find_buffering_setup`), as the reduction sets it
/// up: buffered, with an external loop that may grow, in the order of the memory and
/// without turning negative strides around.
fn walk(shape: &[usize], strides: &[isize], converted: bool) -> Walk {
    let dimensions = shape.len();
    assert!(
        strides.len() == dimensions,
        "{} strides for an array of shape {shape:?}",
        strides.len()
    );
    // An axis of one element has no stride.
    let stride = |axis: usize| if shape[axis] == 1 { 0 } else { strides[axis] };

    // From the innermost axis: the last one first, then sorted by the size of the stride.
    // Axes whose strides do not compare (one of them is 0) keep their places.
    let mut inner_first: Vec<usize> = (0..dimensions).rev().collect();
    for place in 1..dimensions {
        let axis = inner_first[place];
        let mut target = place;
        for before in (0..place).rev() {
            let other = inner_first[before];
            if stride(axis) != 0 && stride(other) != 0 {
                if stride(other).unsigned_abs() <= stride(axis).unsigned_abs() {
                    break;
                }
                target = before;
            }
        }
        inner_first[target..=place].rotate_right(1);
    }

    // Neighbours that one stride walks become one axis: (length, stride), innermost first.
    let mut axes: Vec<(usize, isize)> = Vec::with_capacity(dimensions.max(1));
    for &axis in &inner_first {
        let (length, stride) = (shape[axis], stride(axis));
        match axes.last_mut() {
            Some((inner_length, inner_stride))
                if (*inner_length == 1 && *inner_stride == 0)
                    || (length == 1 && stride == 0)
                    || stride_times(*inner_stride, *inner_length) == stride as i128 =>
            {
                *inner_length *= length;
                if *inner_stride == 0 {
                    *inner_stride = stride;
                }
            }
            _ => axes.push((length, stride)),
        }
    }
    if axes.is_empty() {
        axes.push((1, 0));
    }

    // The axis up to which one chunk reaches: the one that fills the buffer best for the
    // number of strides it costs. A conversion costs like a second stride from the start.
    let wide = |cost: usize, size: usize| (cost as u128) * (size as u128);
    let mut cost = if converted { 2 } else { 1 };
    let mut one_stride = 1;
    let mut size = axes[0].0;
    let (mut best_axis, mut best_cost, mut best_size, mut best_core) = (0, cost, size, 1);
    for axis in 1..axes.len() {
        if size >= BUFFER_SIZE && cost > 1 {
            break;
        }
        let (inner_length, inner_stride) = axes[axis - 1];
        if one_stride == axis {
            if stride_times(inner_stride, inner_length) == axes[axis].1 as i128 {
                one_stride += 1;
            } else if !converted {
                cost += 1;
            }
        }
        let core = size;
        size *= axes[axis].0;
        let buffer = if size > BUFFER_SIZE && cost > 1 {
            BUFFER_SIZE
        } else {
            size
        };
        if wide(cost, best_size) <= wide(best_cost, buffer) {
            (best_axis, best_cost, best_size, best_core) = (axis, cost, size, core);
        }
    }
    // numpy copies through its buffer unless one stride walks everything up to that axis.
    let buffered = converted || one_stride <= best_axis;
    if buffered && best_size > BUFFER_SIZE {
        best_size = best_core * (BUFFER_SIZE / best_core).max(1);
    }
    inner_first.reverse();
    Walk {
        order: inner_first,
        block: best_core * axes[best_axis].0,
        chunk: best_size,
    }
}

/// Returns the elements of an array without an empty axis in the order of a walk: the
/// axes of `order` from the outermost to the innermost one, each from its first index.
fn in_order_of<'a>(values: &'a NdArray<f64>, order: &[usize]) -> Cow<'a, [f64]> {
    let data = values.as_slice();
    if order.iter().copied().eq(0..order.len()) {
        return Cow::Borrowed(data);
    }
    let shape = values.shape();
    // The distance in the data between two neighbours along each axis.
    let mut steps = vec![1_usize; shape.len()];
    for axis in (1..shape.len()).rev() {
        steps[axis - 1] = steps[axis] * shape[axis];
    }
    let mut ordered = Vec::with_capacity(data.len());
    let mut index = vec![0_usize; order.len()];
    let mut offset = 0;
    loop {
        ordered.push(data[offset]);
        // The next index: the innermost axis first, the one outside it where that ends.
        let mut level = order.len();
        loop {
            if level == 0 {
                return Cow::Owned(ordered);
            }
            level -= 1;
            let axis = order[level];
            index[level] += 1;
            offset += steps[axis];
            if index[level] < shape[axis] {
                break;
            }
            offset -= index[level] * steps[axis];
            index[level] = 0;
        }
    }
}

/// Returns the sum of all elements as numpy reduces an array of this layout.
fn sum_of_layout(values: &NdArray<f64>, strides: &[isize], converted: bool) -> f64 {
    let walk = walk(values.shape(), strides, converted);
    if values.is_empty() {
        return 0.0;
    }
    let ordered = in_order_of(values, &walk.order);
    let mut sum = 0.0;
    for block in ordered.chunks(walk.block) {
        for chunk in block.chunks(walk.chunk) {
            sum += pairwise_sum(chunk);
        }
    }
    sum
}

/// Returns `values.sum()` (also `np.sum(values)`) of a float64 array of any number of
/// dimensions and any layout: C or Fortran order, a view with a step in any axis, a
/// transposed or a broadcast view.
///
/// `values` holds the elements in the order of the index (`values[[i, j]]` is `a[i, j]`),
/// `strides` is `a.strides` of the numpy array. Any unit works as long as it is the same
/// for every axis; the stride of an axis of one element is not read. The strides decide
/// the result in two ways. The order: numpy walks the memory, the axis with the smallest
/// stride innermost, which is the order of the index for a view in C order and another
/// one for Fortran order. The chunks: numpy joins the axes that one stride walks (every
/// second of 10000 columns: after 5000 of them the stride arrives at the next row), and
/// where several strides are left it adds chunk by chunk. A view of every second row of
/// 4096 columns is copied in chunks of whole rows up to [`BUFFER_SIZE`] elements; with
/// 4097 columns each row is summed on its own. Both differ from the sum of the copy in
/// the last bits.
///
/// For an array that one stride walks this is [`sum`] of its elements in memory order.
/// An array without elements gives `0.0`.
///
/// # Panics
///
/// If `strides` does not have one stride per dimension.
#[must_use]
pub fn sum_nd(values: &NdArray<f64>, strides: &[isize]) -> f64 {
    sum_of_layout(values, strides, false)
}

/// Returns `values.mean()` (also `np.mean(values)`) of a float64 array of any number of
/// dimensions and any layout: [`sum_nd`] divided by the number of elements.
///
/// An empty array gives NaN, like numpy (which also warns).
///
/// # Panics
///
/// If `strides` does not have one stride per dimension.
#[must_use]
pub fn mean_nd(values: &NdArray<f64>, strides: &[isize]) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let count = values.len() as f64;
    sum_nd(values, strides) / count
}

/// Returns `values.sum(dtype=np.float64)` of an array of any number of dimensions and any
/// layout that numpy has to convert to float64 on the way (`float32`, an int type).
///
/// `values` holds the converted elements in the order of the index, `strides` is
/// `a.strides` of the numpy array, see [`sum_nd`]. numpy converts through a buffer of
/// [`BUFFER_SIZE`] elements and sums each chunk like [`sum`]. Where one stride does not
/// walk the whole array, a chunk ends with a row or a block of rows: every second row of
/// an array of 4095 columns is added in chunks of 8190 elements, not of 8192.
///
/// For an array that one stride walks, after numpy has joined the axes it can, this is
/// [`sum_converted`] of its elements in memory order (for Fortran order not the order of
/// the index). An array without elements gives `0.0`.
///
/// # Panics
///
/// If `strides` does not have one stride per dimension.
#[must_use]
pub fn sum_converted_nd(values: &NdArray<f64>, strides: &[isize]) -> f64 {
    sum_of_layout(values, strides, true)
}

/// Returns `values.mean(dtype=np.float64)` of an array of any number of dimensions and any
/// layout that numpy converts on the way, and `np.mean(values)` of such an int array:
/// [`sum_converted_nd`] divided by the number of elements.
///
/// An empty array gives NaN, like numpy (which also warns).
///
/// # Panics
///
/// If `strides` does not have one stride per dimension.
#[must_use]
pub fn mean_converted_nd(values: &NdArray<f64>, strides: &[isize]) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let count = values.len() as f64;
    sum_converted_nd(values, strides) / count
}

/// Returns `(rows, columns)` of a two-dimensional array.
fn rows_and_columns(values: &NdArray<f64>) -> (usize, usize) {
    match *values.shape() {
        [rows, columns] => (rows, columns),
        ref shape => panic!("expected two dimensions, found shape {shape:?}"),
    }
}

/// Returns `values.sum(axis=0)` of a two-dimensional numpy array in C order: one sum per
/// column.
///
/// numpy adds the rows from the first one down, each column from left to right in time, so
/// this is a plain loop and not the pairwise sum of [`sum`]. The exception is an array of
/// one column, which numpy sums like a one-dimensional array.
///
/// The result belongs to the memory layout: for an array in Fortran order (e.g. a
/// transposed one) numpy gives other bits. Check the layout of the array in the Python
/// code.
///
/// # Panics
///
/// If the array does not have two dimensions.
#[must_use]
pub fn sum_axis0(values: &NdArray<f64>) -> Vec<f64> {
    let (rows, columns) = rows_and_columns(values);
    if columns == 1 {
        return vec![sum(values.as_slice())];
    }
    let mut sums = vec![0.0; columns];
    for row in 0..rows {
        for (column, sum) in sums.iter_mut().enumerate() {
            *sum += values[[row, column]];
        }
    }
    sums
}

/// Returns `values.sum(axis=1)` (also `axis=-1`) of a two-dimensional numpy array in C
/// order: one sum per row, each computed like [`sum`].
///
/// # Panics
///
/// If the array does not have two dimensions.
#[must_use]
pub fn sum_axis1(values: &NdArray<f64>) -> Vec<f64> {
    let (rows, columns) = rows_and_columns(values);
    if columns == 0 {
        return vec![0.0; rows];
    }
    values.as_slice().chunks_exact(columns).map(sum).collect()
}

/// Returns `values.sum(axis=1, dtype=np.float64)` of a two-dimensional array in C order
/// that numpy converts on the way: one sum per row, each computed like [`sum_converted`]
/// (the chunks start again in every row).
///
/// # Panics
///
/// If the array does not have two dimensions.
#[must_use]
pub fn sum_axis1_converted(values: &NdArray<f64>) -> Vec<f64> {
    let (rows, columns) = rows_and_columns(values);
    if columns == 0 {
        return vec![0.0; rows];
    }
    values
        .as_slice()
        .chunks_exact(columns)
        .map(sum_converted)
        .collect()
}

/// Returns `values.sum(axis=0, dtype=np.float64)` of a two-dimensional array in C order
/// that numpy converts on the way: one sum per column.
///
/// With several columns the conversion changes nothing: row by row from the first one,
/// like [`sum_axis0`]. An array of one column is summed like [`sum_converted`].
///
/// # Panics
///
/// If the array does not have two dimensions.
#[must_use]
pub fn sum_axis0_converted(values: &NdArray<f64>) -> Vec<f64> {
    let (_, columns) = rows_and_columns(values);
    if columns == 1 {
        return vec![sum_converted(values.as_slice())];
    }
    sum_axis0(values)
}

/// Returns `np.linspace(start, stop, num)`: `num` values from `start` to `stop` inclusive.
///
/// numpy computes `index * step + start` with `step = (stop - start) / (num - 1)` and then
/// sets the last value to `stop` itself. If the step is 0 (equal ends, or a difference so
/// small that the division underflows) it computes `index / (num - 1) * (stop - start) +
/// start` instead: `np.linspace(0.0, 5e-324, 4)` is `[0, 0, 5e-324, 5e-324]`.
///
/// This is the call with two floats. With arrays as ends see [`linspace_arrays`].
#[must_use]
pub fn linspace(start: f64, stop: f64, num: usize) -> Vec<f64> {
    #[allow(clippy::cast_precision_loss)]
    let mut values: Vec<f64> = (0..num).map(|index| index as f64).collect();
    let delta = stop - start;
    if num > 1 {
        #[allow(clippy::cast_precision_loss)]
        let divisions = (num - 1) as f64;
        let step = delta / divisions;
        for value in &mut values {
            // numpy avoids a step of 0 from an underflow by dividing first.
            *value = if step == 0.0 {
                *value / divisions * delta
            } else {
                *value * step
            };
        }
    } else {
        for value in &mut values {
            *value *= delta;
        }
    }
    for value in &mut values {
        *value += start;
    }
    if num > 1 {
        values[num - 1] = stop;
    }
    values
}

/// Returns `np.linspace(start, stop, num)` with arrays as ends: the array of shape
/// `(num, start.len())` whose column `j` runs from `start[j]` to `stop[j]`.
///
/// The columns are not independent: if the step of **any** column is 0 (equal ends, or an
/// underflow), numpy computes every column as `index / (num - 1) * (stop - start) + start`,
/// which differs from `index * step + start` of [`linspace`] in the last bit.
/// `np.linspace([0.0, 1.0], [10.0, 1.0], 4)[1, 0]` is `3.333333333333333`, and
/// `np.linspace(0.0, 10.0, 4)[1]` is `3.3333333333333335`.
///
/// An end of one element is broadcast like in numpy: it is the end of every column of the
/// other one, and of none if the other one is empty.
///
/// # Panics
///
/// If `start` and `stop` differ in length and neither has one element, with the message
/// of numpy's `ValueError`: the length of `stop` first, and a space at its end.
#[must_use]
pub fn linspace_arrays(start: &[f64], stop: &[f64], num: usize) -> NdArray<f64> {
    let columns = match (start.len(), stop.len()) {
        (starts, stops) if starts == stops => starts,
        (1, columns) | (columns, 1) => columns,
        (starts, stops) => {
            panic!("operands could not be broadcast together with shapes ({stops},) ({starts},) ")
        }
    };
    let broadcast = |end: &[f64]| -> Vec<f64> {
        if end.len() == columns {
            end.to_vec()
        } else {
            vec![end[0]; columns]
        }
    };
    let (start, stop) = (broadcast(start), broadcast(stop));
    let mut values = NdArray::filled(&[num, columns], 0.0);
    #[allow(clippy::cast_precision_loss)]
    let divisions = num.saturating_sub(1) as f64;
    let steps: Vec<f64> = (0..columns)
        .map(|column| (stop[column] - start[column]) / divisions)
        .collect();
    let any_step_zero = steps.contains(&0.0);
    for index in 0..num {
        #[allow(clippy::cast_precision_loss)]
        let position = index as f64;
        for column in 0..columns {
            let delta = stop[column] - start[column];
            let offset = if num == 1 {
                position * delta
            } else if any_step_zero {
                position / divisions * delta
            } else {
                position * steps[column]
            };
            values[[index, column]] = if num > 1 && index == num - 1 {
                stop[column]
            } else {
                offset + start[column]
            };
        }
    }
    values
}

/// Returns `np.clip(x, low, high)` with scalar bounds: `x` limited to `low..=high`.
///
/// A NaN stays NaN, a NaN bound gives NaN, a zero keeps its sign against a bound that is
/// the other zero, and with `low > high` the result is `high`.
///
/// This is numpy outside of compiled code where **both** bounds reach numpy's loop as
/// constants: Python floats and ints, numpy scalars, arrays without a dimension, an
/// `np.broadcast_to` view of one value, and an array of one element next to an `x` of
/// more than one. If either bound is an array of the length of `x`, or everything has one
/// element (`np.clip(np.array([x]), np.array([lo]), np.array([hi]))`), numpy runs the loop
/// of [`clip_arrays`], where a zero does not keep its sign. Bounds that are broadcast
/// along one axis of two dimensions take one loop or the other depending on the shape:
/// record a case (`rust/PORTING.md`). In compiled code it is [`crate::njit::clip`], which
/// skips a NaN bound.
#[must_use]
pub fn clip(x: f64, low: f64, high: f64) -> f64 {
    if low.is_nan() || high.is_nan() {
        return f64::NAN;
    }
    let raised = if x < low { low } else { x };
    if raised > high { high } else { raised }
}

/// Returns one element of `np.clip(x, low, high)` with arrays as bounds:
/// `np.minimum(np.maximum(x, low), high)`.
///
/// Other than with scalar bounds ([`clip`]), a bound that is the other zero wins over the
/// value, and a NaN bound gives NaN for its element only. Which of the two loops a call
/// takes is described at [`clip`]: one scalar bound and one array bound is this function.
#[must_use]
pub fn clip_arrays(x: f64, low: f64, high: f64) -> f64 {
    minimum(maximum(x, low), high)
}

/// Returns `np.maximum(a, b)` of two floats: NaN if either is NaN, else `a` if it is
/// greater, else `b`.
///
/// Of two zeros of different sign this is `b`, the opposite of Python's `max(a, b)`
/// ([`crate::py::max`]). numpy leaves that case to the processor: it holds for x86-64, see
/// `rust/PORTING.md`. It is one element of `np.maximum(a, b)` of arrays, not the
/// reduction of one array: that is [`max`].
#[must_use]
pub fn maximum(a: f64, b: f64) -> f64 {
    if a.is_nan() || a > b { a } else { b }
}

/// Returns `np.minimum(a, b)` of two floats: NaN if either is NaN, else `a` if it is
/// less, else `b`.
///
/// Of two zeros of different sign this is `b`, see [`maximum`].
#[must_use]
pub fn minimum(a: f64, b: f64) -> f64 {
    if a.is_nan() || a < b { a } else { b }
}

/// Returns `np.fmax(a, b)` of two numpy float scalars, and the step of numpy's scalar
/// loops of `fmax`: the other one if one is NaN (NaN if both are), else `a` unless `b` is
/// greater. Of two zeros of different sign this is `a`.
///
/// Arrays differ: [`fmax_arrays`].
#[must_use]
pub fn fmax(a: f64, b: f64) -> f64 {
    if b.is_nan() || a >= b { a } else { b }
}

/// Returns `np.fmin(a, b)` of two numpy float scalars: the other one if one is NaN (NaN
/// if both are), else `a` unless `b` is less. Of two zeros of different sign this is `a`.
#[must_use]
pub fn fmin(a: f64, b: f64) -> f64 {
    if b.is_nan() || a <= b { a } else { b }
}

/// `npyv_maxp_f64` for one lane: `a` if `b` is NaN, else `b` unless `a` is greater.
fn vector_fmax(a: f64, b: f64) -> f64 {
    if b.is_nan() || a > b { a } else { b }
}

/// `npyv_minp_f64` for one lane: `a` if `b` is NaN, else `b` unless `a` is less.
fn vector_fmin(a: f64, b: f64) -> f64 {
    if b.is_nan() || a < b { a } else { b }
}

/// Returns whether numpy's AVX2 loop of `fmax` and `fmin` of two arrays computes the
/// element at `position` of `length` in its vector code, which gives `b` of two zeros of
/// different sign: in a complete group of four, and as the third element of a remainder
/// of three. Measured, the same rule as `eos_pvlib::npmath::Element`: lengths 1 to 7 give
/// `a`, `aa`, `aab`, `bbbb`, `bbbba`, `bbbbaa`, `bbbbaab`.
fn vector_element(position: usize, length: usize) -> bool {
    let groups = length / 4 * 4;
    position < groups || position == groups + 2
}

/// Returns `np.fmax(a, b)` of two float64 arrays of one length: element by element the
/// other one where one is NaN, else the greater one; of two zeros of different sign `b`
/// at the elements the vector code computes, `a` at the others, see [`fmax`].
///
/// `None` if the lengths differ (numpy broadcasts or raises).
#[must_use]
pub fn fmax_arrays(a: &[f64], b: &[f64]) -> Option<Vec<f64>> {
    elementwise_ties(a, b, vector_fmax, fmax)
}

/// Returns `np.fmin(a, b)` of two float64 arrays of one length, see [`fmax_arrays`].
#[must_use]
pub fn fmin_arrays(a: &[f64], b: &[f64]) -> Option<Vec<f64>> {
    elementwise_ties(a, b, vector_fmin, fmin)
}

/// Returns `a` and `b` combined element by element with the vector step where numpy's
/// vector code computes the element and with the scalar step elsewhere.
fn elementwise_ties(a: &[f64], b: &[f64], vector: Pick, scalar: Pick) -> Option<Vec<f64>> {
    (a.len() == b.len()).then(|| {
        a.iter()
            .zip(b)
            .enumerate()
            .map(|(position, (&x, &y))| {
                if vector_element(position, a.len()) {
                    vector(x, y)
                } else {
                    scalar(x, y)
                }
            })
            .collect()
    })
}

/// A function of two floats, e.g. [`maximum`].
type Pick = fn(f64, f64) -> f64;

/// The doubles of one vector of numpy's AVX2 code.
const LANES: usize = 4;

/// The vectors that numpy's reduction combines in one step of its unrolled loop.
const UNROLL: usize = 8;

/// `_mm256_max_pd(a, b)` for one lane: `b` unless `a` is greater. NaN is ruled out before.
fn vector_max(a: f64, b: f64) -> f64 {
    if a > b { a } else { b }
}

/// `_mm256_min_pd(a, b)` for one lane: `b` unless `a` is less. NaN is ruled out before.
fn vector_min(a: f64, b: f64) -> f64 {
    if a < b { a } else { b }
}

/// The step that combines the lanes of numpy's vector reduction into one value.
type Finish = fn([f64; LANES]) -> f64;

/// `npyv_reduce_maxn_f64`: NaN if a lane is NaN, else the upper half onto the lower half
/// with `_mm_max_pd`, then the two that are left.
fn finish_max(lanes: [f64; LANES]) -> f64 {
    if lanes.iter().any(|lane| lane.is_nan()) {
        return f64::NAN;
    }
    vector_max(
        vector_max(lanes[0], lanes[2]),
        vector_max(lanes[1], lanes[3]),
    )
}

/// `npyv_reduce_minn_f64`, see [`finish_max`].
fn finish_min(lanes: [f64; LANES]) -> f64 {
    if lanes.iter().any(|lane| lane.is_nan()) {
        return f64::NAN;
    }
    vector_min(
        vector_min(lanes[0], lanes[2]),
        vector_min(lanes[1], lanes[3]),
    )
}

/// `npyv_reduce_maxp_f64`: the first lane if all are NaN, else the lanes with NaN set to
/// `-inf` and combined like [`finish_max`].
fn finish_fmax(lanes: [f64; LANES]) -> f64 {
    if lanes.iter().all(|lane| lane.is_nan()) {
        return lanes[0];
    }
    finish_max(lanes.map(|lane| {
        if lane.is_nan() {
            f64::NEG_INFINITY
        } else {
            lane
        }
    }))
}

/// `npyv_reduce_minp_f64`: the first lane if all are NaN, else the lanes with NaN set to
/// `+inf` and combined like [`finish_min`].
fn finish_fmin(lanes: [f64; LANES]) -> f64 {
    if lanes.iter().all(|lane| lane.is_nan()) {
        return lanes[0];
    }
    finish_min(lanes.map(|lane| if lane.is_nan() { f64::INFINITY } else { lane }))
}

/// Returns the reduction of values that are next to each other in memory, as numpy's
/// vector code computes it (`loops_minmax.dispatch.c.src`, AVX2).
///
/// `pick` is the operation of two values ([`maximum`], [`minimum`], [`fmax`] or [`fmin`]),
/// `finish` the one that combines the lanes at the end.
fn reduce_contiguous(values: &[f64], pick: Pick, finish: Finish) -> Option<f64> {
    reduce_contiguous_with(values, pick, pick, finish)
}

/// [`reduce_contiguous`] with one operation for the lanes and another one for the values
/// after them, as numpy's `fmax` and `fmin` have.
fn reduce_contiguous_with(values: &[f64], pick: Pick, tail: Pick, finish: Finish) -> Option<f64> {
    let (&first, rest) = values.split_first()?;
    // Every lane starts with the first value. The lanes then take every fourth value.
    let mut lanes = [first; LANES];
    let (steps, rest) = rest.as_chunks::<{ LANES * UNROLL }>();
    for step in steps {
        for (lane, result) in lanes.iter_mut().enumerate() {
            let vector = |number: usize| step[number * LANES + lane];
            let first_half = pick(pick(vector(0), vector(1)), pick(vector(2), vector(3)));
            let second_half = pick(pick(vector(4), vector(5)), pick(vector(6), vector(7)));
            *result = pick(*result, pick(first_half, second_half));
        }
    }
    let (vectors, rest) = rest.as_chunks::<LANES>();
    for vector in vectors {
        for (result, &value) in lanes.iter_mut().zip(vector) {
            *result = pick(*result, value);
        }
    }
    let mut result = finish(lanes);
    for &value in rest {
        result = tail(result, value);
    }
    Some(result)
}

/// Returns the reduction of values that are not next to each other in memory (a view with
/// a step, a column), as numpy's scalar loop computes it: eight running results.
///
/// `accumulate` is the step of each running result, `pick` the one that combines them,
/// the first value and the values after the last group of eight. For `fmax` and `fmin`
/// the two differ for zeros of different sign (measured: the running results keep the
/// first zero, [`fmax`]; the combination takes the second, as the vector code does).
fn reduce_strided(values: &[f64], accumulate: Pick, pick: Pick) -> Option<f64> {
    let (&first, rest) = values.split_first()?;
    let (groups, tail) = rest.as_chunks::<8>();
    let mut result = first;
    if let Some((start, groups)) = groups.split_first() {
        let mut running = *start;
        for group in groups {
            for (kept, &value) in running.iter_mut().zip(group) {
                *kept = accumulate(*kept, value);
            }
        }
        let pairs = [
            pick(running[0], running[1]),
            pick(running[2], running[3]),
            pick(running[4], running[5]),
            pick(running[6], running[7]),
        ];
        let all = pick(pick(pairs[0], pairs[1]), pick(pairs[2], pairs[3]));
        result = pick(result, all);
    }
    for &value in tail {
        result = pick(result, value);
    }
    Some(result)
}

/// Returns `values.max()` or `np.max(values)` of a one-dimensional array: NaN if a value
/// is NaN, else the largest value.
///
/// Of zeros of different sign the result is the one numpy's vector code ends with. That
/// is neither the first nor the last zero: numpy keeps four running results (the doubles
/// of an AVX2 vector, each starting with the first value), combines 32 values per step in
/// a fixed order and then the four results, so the sign depends on the positions of the
/// zeros and on the length. `np.max([0., -0.])` is `-0.0`, `np.max([0., -0., -1., -1.,
/// -1.])` is `0.0`. This function repeats those steps. It holds for numpy on x86-64 with
/// AVX2 and without AVX-512, see `rust/PORTING.md`.
///
/// The values must be next to each other in memory in the reference: an array, a slice
/// of one, a row of an array in C order. For a view with a step or a column use
/// [`max_strided`]. In compiled code it is [`crate::njit::max`]. `None` for no values,
/// where numpy raises `ValueError`.
#[must_use]
pub fn max(values: &[f64]) -> Option<f64> {
    reduce_contiguous(values, maximum, finish_max)
}

/// Returns `values.min()` or `np.min(values)` of a one-dimensional array: NaN if a value
/// is NaN, else the smallest value.
///
/// Of zeros of different sign the result is the one numpy's vector code ends with, see
/// [`max`]. For a view with a step or a column use [`min_strided`]. In compiled code it is
/// [`crate::njit::min`]. `None` for no values, where numpy raises `ValueError`.
#[must_use]
pub fn min(values: &[f64]) -> Option<f64> {
    reduce_contiguous(values, minimum, finish_min)
}

/// Returns `view.max()` of a one-dimensional view whose values are not next to each other
/// in memory, e.g. `values[::2]` or the column `table[:, 3]` of an array in C order.
///
/// `values` are the values of the view in its order. numpy reduces such a view with
/// another loop than an array ([`max`]): eight running results. The sign of a zero result
/// can differ between the two. `None` for no values.
#[must_use]
pub fn max_strided(values: &[f64]) -> Option<f64> {
    reduce_strided(values, maximum, maximum)
}

/// Returns `view.min()` of a one-dimensional view whose values are not next to each other
/// in memory, see [`max_strided`]. `None` for no values.
#[must_use]
pub fn min_strided(values: &[f64]) -> Option<f64> {
    reduce_strided(values, minimum, minimum)
}

/// Returns the reduction along axis 0 of two dimensions in C order.
fn reduce_axis0(values: &NdArray<f64>, pick: Pick, across: Finish) -> Vec<f64> {
    let (rows, columns) = rows_and_columns(values);
    assert!(rows > 0, "zero-size array to reduction operation");
    if columns == 1 {
        // One column is one run of memory: numpy reduces it like one dimension.
        let all = reduce_contiguous(values.as_slice(), pick, across);
        return vec![all.expect("at least one row")];
    }
    let mut results: Vec<f64> = (0..columns).map(|column| values[[0, column]]).collect();
    for row in 1..rows {
        for (column, result) in results.iter_mut().enumerate() {
            *result = pick(*result, values[[row, column]]);
        }
    }
    results
}

/// Returns the reduction along axis 1 of two dimensions in C order.
fn reduce_axis1(values: &NdArray<f64>, pick: Pick, across: Finish) -> Vec<f64> {
    let (rows, columns) = rows_and_columns(values);
    assert!(columns > 0, "zero-size array to reduction operation");
    let row = |row: &[f64]| reduce_contiguous(row, pick, across).expect("at least one column");
    let results: Vec<f64> = values.as_slice().chunks_exact(columns).map(row).collect();
    debug_assert_eq!(results.len(), rows);
    results
}

/// Returns `values.max(axis=0)` of a two-dimensional numpy array in C order: one maximum
/// per column.
///
/// numpy goes through the rows from the first one down and keeps [`maximum`] of what it
/// has and the row, so of zeros of different sign the last one wins. The exception is an
/// array of one column, which numpy reduces like a one-dimensional array ([`max`]).
///
/// The result belongs to the memory layout, like that of [`sum_axis0`]: for an array in
/// Fortran order each column is reduced like a one-dimensional array instead.
///
/// # Panics
///
/// If the array does not have two dimensions or has no rows, where numpy raises
/// `ValueError`.
#[must_use]
pub fn max_axis0(values: &NdArray<f64>) -> Vec<f64> {
    reduce_axis0(values, maximum, finish_max)
}

/// Returns `values.min(axis=0)` of a two-dimensional numpy array in C order, see
/// [`max_axis0`].
///
/// # Panics
///
/// If the array does not have two dimensions or has no rows.
#[must_use]
pub fn min_axis0(values: &NdArray<f64>) -> Vec<f64> {
    reduce_axis0(values, minimum, finish_min)
}

/// Returns `values.max(axis=1)` (also `axis=-1`) of a two-dimensional numpy array in C
/// order: one maximum per row, each computed like [`max`].
///
/// # Panics
///
/// If the array does not have two dimensions or has no columns, where numpy raises
/// `ValueError`.
#[must_use]
pub fn max_axis1(values: &NdArray<f64>) -> Vec<f64> {
    reduce_axis1(values, maximum, finish_max)
}

/// Returns `values.min(axis=1)` (also `axis=-1`) of a two-dimensional numpy array in C
/// order, see [`max_axis1`].
///
/// # Panics
///
/// If the array does not have two dimensions or has no columns.
#[must_use]
pub fn min_axis1(values: &NdArray<f64>) -> Vec<f64> {
    reduce_axis1(values, minimum, finish_min)
}

/// The ufunc of a reduction along one axis, see [`reduce_axis`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisUfunc {
    /// `np.add.reduce`, `values.sum(axis)`.
    Add,
    /// `np.maximum.reduce`, `values.max(axis)`: NaN wins.
    Maximum,
    /// `np.minimum.reduce`, `values.min(axis)`: NaN wins.
    Minimum,
    /// `np.fmax.reduce`: NaN only where all values are NaN.
    Fmax,
    /// `np.fmin.reduce`: NaN only where all values are NaN.
    Fmin,
}

impl AxisUfunc {
    /// The name numpy gives the ufunc in its messages.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Maximum => "maximum",
            Self::Minimum => "minimum",
            Self::Fmax => "fmax",
            Self::Fmin => "fmin",
        }
    }

    /// The operation of two values in numpy's vector code and in its scalar loops, and
    /// the step that ends a vector reduction.
    fn steps(self) -> (Pick, Pick, Finish) {
        match self {
            Self::Add => (|a, b| a + b, |a, b| a + b, |lanes| lanes[0]),
            Self::Maximum => (maximum, maximum, finish_max),
            Self::Minimum => (minimum, minimum, finish_min),
            Self::Fmax => (vector_fmax, fmax, finish_fmax),
            Self::Fmin => (vector_fmin, fmin, finish_fmin),
        }
    }
}

/// Why [`reduce_axis`] gives no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AxisReduceError {
    /// The array does not have two dimensions, `strides` not one stride per dimension, or
    /// `axis` is not 0 or 1 (numpy raises `AxisError` for the last).
    Shape(String),
    /// numpy's `ValueError("zero-size array to reduction operation <name> which has no
    /// identity")`: a reduction without identity along an axis of no elements.
    NoIdentity(&'static str),
    /// The reduced axis is the one numpy walks innermost and holds more than
    /// [`BUFFER_SIZE`] values: numpy may then add it in chunks of its buffer, which is not
    /// ported.
    LongInnerAxis(usize),
}

impl std::fmt::Display for AxisReduceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Shape(text) => f.write_str(text),
            Self::NoIdentity(name) => write!(
                f,
                "zero-size array to reduction operation {name} which has no identity"
            ),
            Self::LongInnerAxis(length) => write!(
                f,
                "a reduction along an inner axis of {length} values (more than {BUFFER_SIZE})"
            ),
        }
    }
}

impl std::error::Error for AxisReduceError {}

/// Returns `ufunc.reduce(values, axis=axis)` of a two-dimensional float64 array of any
/// layout, e.g. `values.sum(axis=0)` of a block of a DataFrame or of its transpose.
///
/// `values` holds the elements in the order of the index, `strides` is `a.strides` of the
/// numpy array in bytes. Which axis numpy walks innermost decides the result
/// (`npyiter_find_best_axis_ordering`, without turning negative strides around):
///
/// - An axis of one element is dropped, so one row or one column is reduced like a
///   one-dimensional array ([`sum`], [`max`] or [`max_strided`] and their kin).
/// - Otherwise the axis with the smaller stride (in absolute value) is the inner one, the
///   last axis of equal strides. A zero stride (a view of `np.broadcast_to`) decides
///   nothing: then axis 1 is the inner one. If that is the reduced axis, each result is the
///   reduction of its values like a one-dimensional array: [`sum`] (pairwise), the
///   vector code of [`max`] if the values are next to each other in memory (a stride of 8
///   bytes), else the eight running results of [`max_strided`].
/// - If the reduced axis is the outer one, numpy goes through it from its first index and
///   applies the ufunc element by element: `0.0 + x0 + x1 + ...` for `add` (its identity
///   first), `ufunc(ufunc(x0, x1), x2)...` for the others, of two zeros of different
///   sign for `fmax` and `fmin` the one [`fmax_arrays`] gives at that place of the row.
///
/// The sum of an empty axis is `0.0`; the reduction of no values without an identity is
/// [`AxisReduceError::NoIdentity`], also where no result is kept (shape `(0, 0)`).
///
/// # Errors
///
/// [`AxisReduceError`].
pub fn reduce_axis(
    values: &NdArray<f64>,
    strides: &[isize],
    axis: usize,
    ufunc: AxisUfunc,
) -> Result<Vec<f64>, AxisReduceError> {
    let &[rows, columns] = values.shape() else {
        return Err(AxisReduceError::Shape(format!(
            "expected two dimensions, found shape {:?}",
            values.shape()
        )));
    };
    let &[row_stride, column_stride] = strides else {
        return Err(AxisReduceError::Shape(format!(
            "{} strides for two dimensions",
            strides.len()
        )));
    };
    if axis > 1 {
        return Err(AxisReduceError::Shape(format!(
            "axis {axis} is out of bounds for array of dimension 2"
        )));
    }
    let (reduced, kept, reduced_stride, kept_stride) = if axis == 0 {
        (rows, columns, row_stride, column_stride)
    } else {
        (columns, rows, column_stride, row_stride)
    };
    // The value at place `i` of the reduced axis for result `j`.
    let data = values.as_slice();
    let at = |i: usize, j: usize| {
        if axis == 0 {
            data[i * columns + j]
        } else {
            data[j * columns + i]
        }
    };
    // numpy raises for an empty reduced axis before it looks at the kept one.
    if reduced == 0 {
        return match ufunc {
            AxisUfunc::Add => Ok(vec![0.0; kept]),
            other => Err(AxisReduceError::NoIdentity(other.name())),
        };
    }
    if kept == 0 {
        return Ok(Vec::new());
    }
    let (vector, scalar, finish) = ufunc.steps();
    let lane = |j: usize| (0..reduced).map(|i| at(i, j)).collect::<Vec<f64>>();
    let one_dimension = |values: &[f64], stride: isize| -> Option<f64> {
        match ufunc {
            AxisUfunc::Add => Some(sum(values)),
            _ if stride == 8 || values.len() == 1 => {
                reduce_contiguous_with(values, vector, scalar, finish)
            }
            _ => reduce_strided(values, scalar, vector),
        }
    };
    // `npyiter_find_best_axis_ordering` skips an operand with a zero stride (a broadcast
    // view): with none left to decide, the axes stay in C order, axis 1 innermost.
    let inner_is_reduced = kept == 1
        || (reduced > 1
            && if reduced_stride == 0 || kept_stride == 0 {
                axis == 1
            } else if axis == 0 {
                reduced_stride.unsigned_abs() < kept_stride.unsigned_abs()
            } else {
                reduced_stride.unsigned_abs() <= kept_stride.unsigned_abs()
            });
    if inner_is_reduced {
        if kept > 1 && reduced > BUFFER_SIZE && ufunc == AxisUfunc::Add {
            return Err(AxisReduceError::LongInnerAxis(reduced));
        }
        return Ok((0..kept)
            .map(|j| one_dimension(&lane(j), reduced_stride).unwrap_or(f64::NAN))
            .collect());
    }
    let mut results: Vec<f64> = match ufunc {
        AxisUfunc::Add => vec![0.0; kept],
        _ => (0..kept).map(|j| at(0, j)).collect(),
    };
    let first = usize::from(ufunc != AxisUfunc::Add);
    for i in first..reduced {
        for (j, result) in results.iter_mut().enumerate() {
            *result = if vector_element(j, kept) {
                vector(*result, at(i, j))
            } else {
                scalar(*result, at(i, j))
            };
        }
    }
    Ok(results)
}

/// Returns one element of `x ** y` or `np.power(x, y)` of a numpy array and a scalar
/// exponent.
///
/// For a scalar exponent numpy has its own loops: `x * x` for 2, `sqrt(x)` for 0.5,
/// `1 / x` for -1, `x` for 1 and `1` for 0. Only other exponents are `pow()`. This also
/// holds for `np.power(x, 2)` of a scalar `x`.
///
/// "Scalar" means that the exponent reaches numpy's loop as a constant: a Python float or
/// int, a numpy scalar, an array without a dimension, an `np.broadcast_to` view of one
/// value, and an array of one element next to a base of more than one
/// (`np.power(np.array([x, x]), np.array([2.0]))`).
///
/// It does not hold for an exponent that is an array of the shape of `x`
/// (`np.power(x, exponents)`), for one element each (`np.power(np.array([x]),
/// np.array([2.0]))`), for a base that is broadcast against the exponents, nor for `**` of
/// a numpy scalar (`np.float64(x) ** 2`): all are `pow()` for every exponent,
/// [`crate::py::pow`]. An exponent that is broadcast along one axis of two dimensions
/// takes one loop or the other depending on the shape: record a case (`rust/PORTING.md`).
#[must_use]
pub fn power(x: f64, y: f64) -> f64 {
    if y == 2.0 {
        x * x
    } else if y == 0.5 {
        x.sqrt()
    } else if y == -1.0 {
        1.0 / x
    } else if y == 1.0 {
        x
    } else if y == 0.0 {
        1.0
    } else {
        crate::py::pow(x, y)
    }
}

/// Returns 10 to the power `n` as numpy's `round` computes it: a table up to `10^8`,
/// above it `1e9` times 10 for each further digit.
fn power_of_ten(n: u64) -> f64 {
    const TABLE: [f64; 9] = [1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8];
    if let Some(&power) = usize::try_from(n).ok().and_then(|n| TABLE.get(n)) {
        return power;
    }
    let mut power: f64 = 1e9;
    for _ in 9..n {
        if power.is_infinite() {
            break;
        }
        power *= 10.0;
    }
    power
}

/// Returns one element of `np.round(x, decimals)`, also `round(x, decimals)` of a numpy
/// scalar.
///
/// numpy scales by a power of ten, rounds to the nearest whole number (halves to even)
/// and scales back. That is not Python's `round` of a float
/// ([`crate::py::round_ndigits`]): `np.round(2.675, 2)` is `2.68`. With so many decimals
/// that the power of ten overflows the result is NaN.
///
/// # Panics
///
/// For a digit count outside 32 bits, where numpy raises `OverflowError("signed integer is
/// greater than maximum")` or `("signed integer is less than minimum")`: the panic has
/// that message. No call site of the reference has a digit count in a variable, so the
/// exception has no error type here: a port that gets one must return it instead
/// (`rust/PORTING.md`).
#[must_use]
pub fn round_digits(x: f64, decimals: i64) -> f64 {
    assert!(
        decimals <= i64::from(i32::MAX),
        "signed integer is greater than maximum"
    );
    assert!(
        decimals >= i64::from(i32::MIN),
        "signed integer is less than minimum"
    );
    let power = power_of_ten(decimals.unsigned_abs());
    match decimals {
        0 => x.round_ties_even(),
        1.. => (x * power).round_ties_even() / power,
        _ => (x / power).round_ties_even() * power,
    }
}

/// Returns whether `a` sorts before `b` in numpy: less, or `b` is NaN and `a` is not.
fn sorts_before(a: f64, b: f64) -> bool {
    a < b || (b.is_nan() && !a.is_nan())
}

/// Returns `np.searchsorted(a, v, side="left")` for one value: the first position where
/// `v` can be inserted so that `a` stays sorted.
///
/// `a` must be sorted as numpy sorts: ascending with NaN at the end. NaN sorts after every
/// number, so a NaN is inserted before the first NaN of `a`, not at the end. Zeros of both
/// signs are equal. The positions in compiled code are the same.
#[must_use]
pub fn searchsorted_left(a: &[f64], v: f64) -> usize {
    a.partition_point(|&value| sorts_before(value, v))
}

/// Returns `np.searchsorted(a, v, side="right")` for one value: the last position where
/// `v` can be inserted so that `a` stays sorted, see [`searchsorted_left`].
#[must_use]
pub fn searchsorted_right(a: &[f64], v: f64) -> usize {
    a.partition_point(|&value| !sorts_before(v, value))
}

/// Returns `np.argsort(values, kind="stable")`: the indices that sort the values, equal
/// values in their order.
///
/// Zeros of both signs are equal and NaN comes last. `kind="mergesort"` and the argsort of
/// compiled code with one of these kinds give the same order. An argsort without `kind` is
/// not stable: its order of equal values belongs to numpy's implementation.
#[must_use]
pub fn argsort_stable(values: &[f64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    // `sort_by` is stable. NaN compares greater than every number and equal to NaN.
    order.sort_by(|&left, &right| {
        let (left, right) = (values[left], values[right]);
        left.partial_cmp(&right)
            .unwrap_or_else(|| left.is_nan().cmp(&right.is_nan()))
    });
    order
}

/// An index of `np.add.reduceat` outside the values: numpy raises
/// `IndexError("index 5 out-of-bounds in add.reduceat [0, 3)")`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReduceatError {
    /// The index.
    pub index: isize,
    /// The number of values.
    pub len: usize,
}

impl std::fmt::Display for ReduceatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "index {} out-of-bounds in add.reduceat [0, {})",
            self.index, self.len
        )
    }
}

impl std::error::Error for ReduceatError {}

/// Returns `np.add.reduceat(values, indices)` of a one-dimensional float64 array.
///
/// Each segment runs from `indices[i]` to `indices[i + 1]` (the last one to the end).
/// numpy copies the first value of the segment and adds the pairwise sum of the others
/// to it (`*out += pairwise_sum(rest)`), so a segment is not [`sum`] of its values:
/// `[-0.0, -0.0]` gives `-0.0`, and the blocks of eight start one value later. A segment
/// whose end is not after its start is its first value. pandas' groupby sums and means
/// of sorted groups take this path (`BaseGrouper._reduceat_aggregate`).
///
/// # Errors
///
/// [`ReduceatError`] for an index that is negative or not less than the length.
pub fn add_reduceat(values: &[f64], indices: &[isize]) -> Result<Vec<f64>, ReduceatError> {
    let len = values.len();
    let mut starts = Vec::with_capacity(indices.len());
    for &index in indices {
        match usize::try_from(index) {
            Ok(start) if start < len => starts.push(start),
            _ => return Err(ReduceatError { index, len }),
        }
    }
    Ok(starts
        .iter()
        .enumerate()
        .map(|(i, &start)| {
            let end = starts.get(i + 1).copied().unwrap_or(len);
            if end > start + 1 {
                values[start] + pairwise_sum(&values[start + 1..end])
            } else {
                values[start]
            }
        })
        .collect())
}

/// The size of numpy's stack of pivots between the kth of one partition
/// (`NPY_MAX_PIVOT_STACK` of `npy_partition.h`).
const MAX_PIVOT_STACK: usize = 50;

/// Why [`partition`] cannot give numpy's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartitionError {
    /// A kth outside `-len..len`: numpy raises `ValueError("kth(=k) out of bounds (len)")`
    /// with the kth after adding `len` to a negative one.
    OutOfBounds {
        /// The kth as numpy names it.
        kth: isize,
        /// The length of the array.
        len: usize,
    },
    /// One kth: numpy hands that partition to the SIMD quickselect of x86-simd-sort
    /// (`quickselect_dispatch`), whose order of equal values is not ported.
    OneKth,
}

impl std::fmt::Display for PartitionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfBounds { kth, len } => write!(f, "kth(={kth}) out of bounds ({len})"),
            Self::OneKth => write!(f, "a partition with one kth is not ported"),
        }
    }
}

impl std::error::Error for PartitionError {}

/// numpy's order of float64 for sorting: `a < b`, and every number before NaN
/// (`DOUBLE_LT` of `npysort_common.h`).
fn sort_less(a: f64, b: f64) -> bool {
    a < b || (b.is_nan() && !a.is_nan())
}

/// The stack of pivots that the partitions for several kth share.
struct Pivots {
    stack: [isize; MAX_PIVOT_STACK],
    len: usize,
}

impl Pivots {
    /// `store_pivot`: keeps a pivot at or above the kth, the kth itself also on a full
    /// stack (in place of the top).
    fn store(&mut self, pivot: isize, kth: isize) {
        if pivot == kth && self.len == MAX_PIVOT_STACK {
            self.stack[self.len - 1] = pivot;
        } else if pivot >= kth && self.len < MAX_PIVOT_STACK {
            self.stack[self.len] = pivot;
            self.len += 1;
        }
    }
}

/// Returns the element at a position that the algorithm keeps in `0..len`.
#[allow(clippy::cast_sign_loss)]
fn at(position: isize) -> usize {
    position as usize
}

/// `median3_swap_`: puts the median of `low`, `mid` and `high` at `low` and the lowest
/// of them at `low + 1`.
fn median3_swap(v: &mut [f64], low: isize, mid: isize, high: isize) {
    if sort_less(v[at(high)], v[at(mid)]) {
        v.swap(at(high), at(mid));
    }
    if sort_less(v[at(high)], v[at(low)]) {
        v.swap(at(high), at(low));
    }
    if sort_less(v[at(low)], v[at(mid)]) {
        v.swap(at(low), at(mid));
    }
    v.swap(at(mid), at(low + 1));
}

/// `median5_`: the position of the median of the five values, after its swaps.
fn median5(v: &mut [f64]) -> isize {
    for (a, b) in [(1, 0), (4, 3), (3, 0), (4, 1), (2, 1)] {
        if sort_less(v[a], v[b]) {
            v.swap(a, b);
        }
    }
    if sort_less(v[3], v[2]) {
        if sort_less(v[3], v[1]) { 1 } else { 3 }
    } else {
        2
    }
}

/// `unguarded_partition_`: moves the values below the pivot to the left of `ll` and
/// those above it to the right of `hh`.
fn unguarded_partition(v: &mut [f64], pivot: f64, ll: &mut isize, hh: &mut isize) {
    loop {
        loop {
            *ll += 1;
            if !sort_less(v[at(*ll)], pivot) {
                break;
            }
        }
        loop {
            *hh -= 1;
            if !sort_less(pivot, v[at(*hh)]) {
                break;
            }
        }
        if *hh < *ll {
            break;
        }
        v.swap(at(*ll), at(*hh));
    }
}

/// `median_of_median5_`: the position of the median of the medians of blocks of five.
fn median_of_median5(v: &mut [f64]) -> isize {
    let nmed = v.len() / 5;
    for i in 0..nmed {
        let subleft = 5 * i;
        let m = median5(&mut v[subleft..subleft + 5]);
        v.swap(subleft + at(m), i);
    }
    #[allow(clippy::cast_possible_wrap)]
    let nmed = nmed as isize;
    if nmed > 2 {
        introselect(&mut v[..at(nmed)], nmed / 2, None);
    }
    nmed / 2
}

/// `dumb_select_`: a selection sort of the first `kth + 1` positions.
fn dumb_select(v: &mut [f64], kth: usize) {
    for i in 0..=kth {
        let mut minidx = i;
        let mut minval = v[i];
        for (k, &value) in v.iter().enumerate().skip(i + 1) {
            if sort_less(value, minval) {
                minidx = k;
                minval = value;
            }
        }
        v.swap(i, minidx);
    }
}

/// `introselect_` of numpy's `selection.cpp` for float64, with every comparison and
/// swap in its order (also its check for the last position, which runs to the end of
/// the array rather than of the part still unsorted).
fn introselect(v: &mut [f64], kth: isize, mut pivots: Option<&mut Pivots>) {
    #[allow(clippy::cast_possible_wrap)]
    let num = v.len() as isize;
    let mut low: isize = 0;
    let mut high: isize = num - 1;
    if let Some(stack) = pivots.as_deref_mut() {
        while stack.len > 0 {
            let top = stack.stack[stack.len - 1];
            if top > kth {
                high = top - 1;
                break;
            } else if top == kth {
                return;
            }
            low = top + 1;
            stack.len -= 1;
        }
    }
    if kth - low < 3 {
        dumb_select(&mut v[at(low)..at(high + 1)], at(kth - low));
        if let Some(stack) = pivots {
            stack.store(kth, kth);
        }
        return;
    } else if kth == num - 1 {
        let mut maxidx = low;
        let mut maxval = v[at(low)];
        for k in low + 1..num {
            if !sort_less(v[at(k)], maxval) {
                maxidx = k;
                maxval = v[at(k)];
            }
        }
        v.swap(at(kth), at(maxidx));
        return;
    }
    // `npy_get_msb`: the position of the highest bit set.
    let mut depth_limit = 2 * (isize::BITS - 1 - num.leading_zeros()).cast_signed();
    while low + 1 < high {
        let mut ll = low + 1;
        let mut hh = high;
        if depth_limit > 0 || hh - ll < 5 {
            let mid = low + (high - low) / 2;
            median3_swap(v, low, mid, high);
        } else {
            let mid = ll + median_of_median5(&mut v[at(ll)..at(hh)]);
            v.swap(at(mid), at(low));
            ll -= 1;
            hh += 1;
        }
        depth_limit -= 1;
        let pivot = v[at(low)];
        unguarded_partition(v, pivot, &mut ll, &mut hh);
        v.swap(at(low), at(hh));
        if hh != kth
            && let Some(stack) = pivots.as_deref_mut()
        {
            stack.store(hh, kth);
        }
        if hh >= kth {
            high = hh - 1;
        }
        if hh <= kth {
            low = ll;
        }
    }
    if high == low + 1 && sort_less(v[at(high)], v[at(low)]) {
        v.swap(at(high), at(low));
    }
    if let Some(stack) = pivots {
        stack.store(kth, kth);
    }
}

/// Partitions float64 values in place like `ndarray.partition(kth)` of numpy 2.4.6 with
/// two or more kth: after it, the value at each kth is the one a sort puts there, the
/// values before it are not greater, those after it not less (NaN last).
///
/// The order within the parts, and so which of two equal values that differ in bits
/// (`0.0` and `-0.0`) ends at a kth, is that of numpy's introselect (`selection.cpp`):
/// a negative kth counts from the end, the kth are sorted and partitioned one after the
/// other with a shared stack of pivots. `np.median` and `np.quantile` partition with two
/// or more kth (they add `-1` for the NaN check).
///
/// # Errors
///
/// [`PartitionError::OutOfBounds`] for a kth outside the array (an empty array takes
/// any kth), [`PartitionError::OneKth`] for fewer than two kth.
pub fn partition(values: &mut [f64], kth: &[isize]) -> Result<(), PartitionError> {
    let len = values.len();
    #[allow(clippy::cast_possible_wrap)]
    let signed_len = len as isize;
    let mut kths = Vec::with_capacity(kth.len());
    for &k in kth {
        let k = if k < 0 { k + signed_len } else { k };
        if len != 0 && !(0..signed_len).contains(&k) {
            return Err(PartitionError::OutOfBounds { kth: k, len });
        }
        kths.push(k);
    }
    if kths.len() < 2 {
        return Err(PartitionError::OneKth);
    }
    if len <= 1 {
        return Ok(());
    }
    kths.sort_unstable();
    let mut pivots = Pivots {
        stack: [0; MAX_PIVOT_STACK],
        len: 0,
    };
    for k in kths {
        introselect(values, k, Some(&mut pivots));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::round_digits;

    #[test]
    fn a_digit_count_at_the_limits_of_32_bits_gives_nan_like_numpy() {
        // np.round(1.5, 2**31 - 1) and np.round(1.5, -2**31) are NaN in the reference.
        for x in [1.5, 0.0, f64::INFINITY] {
            assert!(round_digits(x, i64::from(i32::MAX)).is_nan());
            assert!(round_digits(x, i64::from(i32::MIN)).is_nan());
        }
    }

    #[test]
    #[should_panic(expected = "signed integer is greater than maximum")]
    fn a_digit_count_above_32_bits_panics_with_the_message_of_numpy() {
        let _ = round_digits(1.5, i64::from(i32::MAX) + 1);
    }

    #[test]
    #[should_panic(expected = "signed integer is less than minimum")]
    fn a_digit_count_below_32_bits_panics_with_the_message_of_numpy() {
        let _ = round_digits(1.5, i64::from(i32::MIN) - 1);
    }
}
