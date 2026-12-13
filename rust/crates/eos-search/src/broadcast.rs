//! numpy's broadcasting of two operands, for the plain numpy code of the reference.
//!
//! An elementwise operation of numpy (`a != b`, `a - b`, `out |= b`) aligns the shapes of
//! its operands from the last axis: two lengths fit if they are equal or one is 1, and a
//! missing axis counts as 1. Shapes that do not fit raise numpy's `ValueError`, whose text
//! writes each shape without blanks (`(2,3)`, `(7,)`, `()`), measured on numpy 2.4.6:
//!
//! - `operands could not be broadcast together with shapes (2,3) (2,4) ` for two operands,
//!   with a blank at the end;
//! - `operands could not be broadcast together with shapes (7,) (6,) (7,) ` for `out |= b`
//!   (the output is the first and the last operand);
//! - `non-broadcastable output operand with shape (7,) doesn't match the broadcast shape
//!   (2,7)` for `out |= b` where both fit, but not into `out`.

use eos_numeric::NdArray;

use crate::error::Error;

/// Returns a shape as numpy's broadcast errors write it.
pub(crate) fn shape_text(shape: &[usize]) -> String {
    match shape {
        [] => "()".to_owned(),
        [length] => format!("({length},)"),
        _ => {
            let lengths: Vec<String> = shape.iter().map(ToString::to_string).collect();
            format!("({})", lengths.join(","))
        }
    }
}

/// Returns the broadcast shape of two shapes, `None` if they do not fit.
fn fit(a: &[usize], b: &[usize]) -> Option<Vec<usize>> {
    let rank = a.len().max(b.len());
    let length = |shape: &[usize], axis: usize| -> usize {
        (axis + shape.len())
            .checked_sub(rank)
            .map_or(1, |position| shape[position])
    };
    (0..rank)
        .map(|axis| match (length(a, axis), length(b, axis)) {
            (x, y) if x == y => Some(x),
            (1, y) => Some(y),
            (x, 1) => Some(x),
            _ => None,
        })
        .collect()
}

/// Returns the shape of an elementwise operation of two operands.
///
/// # Errors
///
/// numpy's `ValueError` for shapes that do not fit.
pub(crate) fn shape(a: &[usize], b: &[usize]) -> Result<Vec<usize>, Error> {
    fit(a, b).ok_or_else(|| {
        Error::value(format!(
            "operands could not be broadcast together with shapes {} {} ",
            shape_text(a),
            shape_text(b)
        ))
    })
}

/// Checks the shapes of `out op= b` (`out` is written in place).
///
/// # Errors
///
/// numpy's `ValueError` for shapes that do not fit, or whose broadcast shape is not that
/// of `out`.
pub(crate) fn in_place(out: &[usize], b: &[usize]) -> Result<(), Error> {
    let Some(joint) = fit(out, b) else {
        return Err(Error::value(format!(
            "operands could not be broadcast together with shapes {} {} {} ",
            shape_text(out),
            shape_text(b),
            shape_text(out)
        )));
    };
    if joint == out {
        Ok(())
    } else {
        Err(Error::value(format!(
            "non-broadcastable output operand with shape {} doesn't match the broadcast shape {}",
            shape_text(out),
            shape_text(&joint)
        )))
    }
}

/// Checks an elementwise operation over the broadcast shape `joint` as numpy does before
/// it runs, for an output of elements of `R`.
///
/// First numpy's iterator: the lengths multiplied in the order of the axes, each step
/// within `i64::MAX`, so a length of 0 ends the growth only from its axis on. Then the
/// output array as numpy creates it: the lengths other than 0 times the bytes of an
/// element, within `i64::MAX`. Measured on numpy 2.4.6 with empty int64 operands:
/// `(2**32, 1, 0) != (1, 2**32, 0)` raises "iterator is too large", `(0, 2**32, 1) !=
/// (0, 1, 2**32)` "array is too big; ...", `(2**31, 1, 0) != (1, 2**31 + 1, 0)` gives an
/// empty array of booleans, and the same shapes raise "array is too big" for `|` of int64
/// and for `np.where` with a float.
///
/// # Errors
///
/// numpy's `ValueError`s "iterator is too large" and "array is too big; ...".
pub(crate) fn check_operation<R>(joint: &[usize]) -> Result<(), Error> {
    let length = |length: usize| i64::try_from(length).ok();
    let mut size: Option<i64> = Some(1);
    for &axis in joint {
        size = size
            .zip(length(axis))
            .and_then(|(size, axis)| size.checked_mul(axis));
    }
    if size.is_none() {
        return Err(Error::value("iterator is too large"));
    }
    let item = i64::try_from(std::mem::size_of::<R>().max(1)).ok();
    let mut bytes = item;
    for &axis in joint.iter().filter(|&&axis| axis != 0) {
        bytes = bytes
            .zip(length(axis))
            .and_then(|(bytes, axis)| bytes.checked_mul(axis));
    }
    if bytes.is_none() {
        return Err(Error::value(
            "array is too big; `arr.size * arr.dtype.itemsize` is larger than the maximum \
             possible size.",
        ));
    }
    Ok(())
}

/// Returns the flat position (C order) in an operand of `shape` of the element at
/// `position` of the broadcast shape (`position` has an index per axis of that shape).
pub(crate) fn offset(position: &[usize], shape: &[usize]) -> usize {
    let skipped = position.len() - shape.len();
    shape
        .iter()
        .zip(&position[skipped..])
        .fold(0, |offset, (&length, &index)| {
            offset * length + if length == 1 { 0 } else { index }
        })
}

/// Returns every position of a shape in C order.
pub(crate) fn positions(shape: &[usize]) -> impl Iterator<Item = Vec<usize>> + '_ {
    let count: usize = shape.iter().product();
    (0..count).map(move |mut flat| {
        let mut position = vec![0; shape.len()];
        for (index, &length) in position.iter_mut().zip(shape).rev() {
            *index = flat % length;
            flat /= length;
        }
        position
    })
}

/// Returns `f(a, b)` elementwise over the broadcast shape of two operands, with the shape.
///
/// # Errors
///
/// numpy's `ValueError` for shapes that do not fit, then those of [`check_operation`].
pub(crate) fn map<T: Copy, U: Copy, R>(
    a: (&[usize], &[T]),
    b: (&[usize], &[U]),
    f: impl Fn(T, U) -> R,
) -> Result<(Vec<usize>, Vec<R>), Error> {
    let joint = shape(a.0, b.0)?;
    check_operation::<R>(&joint)?;
    let values = positions(&joint)
        .map(|position| f(a.1[offset(&position, a.0)], b.1[offset(&position, b.0)]))
        .collect();
    Ok((joint, values))
}

/// Returns `f(a, b)` elementwise over the broadcast shape of two operands of one dimension
/// (a slice is an operand of shape `(len,)`).
///
/// # Errors
///
/// numpy's `ValueError` for lengths that do not fit.
pub(crate) fn map1<T: Copy, U: Copy, R>(
    a: &[T],
    b: &[U],
    f: impl Fn(T, U) -> R,
) -> Result<Vec<R>, Error> {
    let length = length1(a.len(), b.len())?;
    Ok((0..length)
        .map(|index| f(at1(a, index), at1(b, index)))
        .collect())
}

/// Returns the broadcast length of two operands of one dimension.
///
/// # Errors
///
/// numpy's `ValueError` for lengths that do not fit.
pub(crate) fn length1(a: usize, b: usize) -> Result<usize, Error> {
    match (a, b) {
        (x, y) if x == y => Ok(x),
        (1, y) => Ok(y),
        (x, 1) => Ok(x),
        _ => Err(shape(&[a], &[b]).expect_err("lengths that do not fit")),
    }
}

/// Returns the element `index` of the broadcast of an operand of one dimension (an operand
/// of length 1 repeats its element).
pub(crate) fn at1<T: Copy>(values: &[T], index: usize) -> T {
    if values.len() == 1 {
        values[0]
    } else {
        values[index]
    }
}

/// Returns numpy's `IndexError` for more indices than an array has dimensions.
pub(crate) fn too_many_indices(rank: usize, indexed: usize) -> Error {
    Error::index(format!(
        "too many indices for array: array is {rank}-dimensional, but {indexed} were indexed"
    ))
}

/// Returns `array[index]` of numpy for a Python int `index`: the shape and the elements of
/// the sub-array.
///
/// # Errors
///
/// numpy's `OverflowError` for an index from 2^63 on, its `IndexError` for an array of no
/// dimensions or an index outside axis 0, in this order.
pub(crate) fn item<T>(array: &NdArray<T>, index: usize) -> Result<(&[usize], &[T]), Error> {
    let width = item_width(array.shape(), index)?;
    Ok((
        &array.shape()[1..],
        &array.as_slice()[index * width..(index + 1) * width],
    ))
}

/// Returns `array[index]` of numpy for writing, see [`item`].
///
/// # Errors
///
/// What [`item`] returns.
pub(crate) fn item_mut<T>(
    array: &mut NdArray<T>,
    index: usize,
) -> Result<(Vec<usize>, &mut [T]), Error> {
    let width = item_width(array.shape(), index)?;
    let shape = array.shape()[1..].to_vec();
    Ok((
        shape,
        &mut array.as_mut_slice()[index * width..(index + 1) * width],
    ))
}

/// Checks `array[index]` of an array of `shape` and returns the number of elements of
/// the sub-array.
fn item_width(shape: &[usize], index: usize) -> Result<usize, Error> {
    if i64::try_from(index).is_err() {
        return Err(Error::numpy_index_size());
    }
    let Some((&rows, rest)) = shape.split_first() else {
        return Err(too_many_indices(0, 1));
    };
    if index >= rows {
        return Err(Error::numpy_position(index, 0, rows));
    }
    // The array holds `rows` sub-arrays, so their size fits.
    Ok(rest.iter().product())
}

/// Returns `array[indices]` of numpy for a list of indices below 2^63: a copy in C order.
///
/// # Errors
///
/// numpy's `IndexError` for an array of no dimensions (also for no indices), or for the
/// first index outside axis 0.
pub(crate) fn items<T: Copy>(
    array: &NdArray<T>,
    indices: &[usize],
) -> Result<(Vec<usize>, Vec<T>), Error> {
    let Some((&rows, rest)) = array.shape().split_first() else {
        return Err(too_many_indices(0, 1));
    };
    if let Some(&outside) = indices.iter().find(|&&index| index >= rows) {
        return Err(Error::numpy_position(outside, 0, rows));
    }
    let mut shape = vec![indices.len()];
    shape.extend_from_slice(rest);
    let mut values = Vec::new();
    for &index in indices {
        values.extend_from_slice(item(array, index)?.1);
    }
    Ok((shape, values))
}

/// Writes `target[...] = value` of numpy: the value is broadcast to the shape of the
/// target.
///
/// # Errors
///
/// numpy's `ValueError` "could not broadcast input array from shape ... into shape ..."
/// for a value that does not broadcast to the shape of the target; the shape of the
/// value without the dropped leading axes, as numpy 2.4.6 writes it.
pub(crate) fn assign<T: Copy>(
    target: (&[usize], &mut [T]),
    value: (&[usize], &[T]),
) -> Result<(), Error> {
    let (shape, elements) = target;
    let mut own = value.0;
    // Leading axes of length 1 beyond the dimensions of the target are dropped.
    while own.len() > shape.len() && own[0] == 1 {
        own = &own[1..];
    }
    if fit(shape, own).as_deref() != Some(shape) {
        return Err(Error::value(format!(
            "could not broadcast input array from shape {} into shape {}",
            shape_text(own),
            shape_text(shape)
        )));
    }
    if own == shape {
        elements.copy_from_slice(value.1);
    } else {
        for (element, position) in elements.iter_mut().zip(positions(shape)) {
            *element = value.1[offset(&position, own)];
        }
    }
    Ok(())
}

/// Writes `array[index, mask] = value` of numpy for a Python int `index` and a boolean
/// mask of the leading axes of `array[index]`.
///
/// # Errors
///
/// numpy's `OverflowError` for an index from 2^63 on, then its `IndexError`s for more
/// indices than dimensions, a mask whose length does not match an axis and an index
/// outside axis 0, in this order (measured on numpy 2.4.6).
pub(crate) fn mask_fill<T: Copy>(
    array: &mut NdArray<T>,
    index: usize,
    mask: (&[usize], &[bool]),
    value: T,
) -> Result<(), Error> {
    if i64::try_from(index).is_err() {
        return Err(Error::numpy_index_size());
    }
    let rank = array.shape().len();
    let masked = mask.0.len();
    if 1 + masked > rank {
        return Err(too_many_indices(rank, 1 + masked));
    }
    for (axis, (&length, &size)) in mask.0.iter().zip(&array.shape()[1..]).enumerate() {
        if length != size {
            return Err(Error::index(format!(
                "boolean index did not match indexed array along axis {}; size of axis is \
                 {size} but size of corresponding boolean axis is {length}",
                axis + 1
            )));
        }
    }
    let (shape, elements) = item_mut(array, index)?;
    let block: usize = shape[masked..].iter().product();
    for (part, &set) in elements.chunks_mut(block.max(1)).zip(mask.1) {
        if set {
            part.fill(value);
        }
    }
    Ok(())
}

/// Returns `np.all(a, axis=0)` of numpy (an operand of no dimensions is returned as it is).
pub(crate) fn all_axis0(a: (&[usize], &[bool])) -> (Vec<usize>, Vec<bool>) {
    let Some((&rows, rest)) = a.0.split_first() else {
        return (Vec::new(), a.1.to_vec());
    };
    let width: usize = rest.iter().product();
    let mut all = vec![true; width];
    for row in 0..rows {
        for (value, &element) in all.iter_mut().zip(&a.1[row * width..(row + 1) * width]) {
            *value &= element;
        }
    }
    (rest.to_vec(), all)
}

/// Returns `np.where(condition, value, other)` of numpy for a float `value`.
///
/// # Errors
///
/// numpy's `ValueError` for shapes that do not fit, which writes the three shapes, then
/// those of [`check_operation`].
pub(crate) fn where_scalar<T: Copy>(
    condition: (&[usize], &[bool]),
    value: T,
    other: (&[usize], &[T]),
) -> Result<(Vec<usize>, Vec<T>), Error> {
    let Some(joint) = fit(condition.0, other.0) else {
        return Err(Error::value(format!(
            "operands could not be broadcast together with shapes {} () {} ",
            shape_text(condition.0),
            shape_text(other.0)
        )));
    };
    check_operation::<T>(&joint)?;
    let values = positions(&joint)
        .map(|position| {
            if condition.1[offset(&position, condition.0)] {
                value
            } else {
                other.1[offset(&position, other.0)]
            }
        })
        .collect();
    Ok((joint, values))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_fit_from_the_last_axis() {
        assert_eq!(shape(&[2, 3], &[3]), Ok(vec![2, 3]));
        assert_eq!(shape(&[2, 1], &[1, 4]), Ok(vec![2, 4]));
        assert_eq!(shape(&[], &[5]), Ok(vec![5]));
        assert_eq!(
            shape(&[2, 3], &[2, 4]).map_err(|error| error.to_string()),
            Err("operands could not be broadcast together with shapes (2,3) (2,4) ".to_owned())
        );
        assert_eq!(
            in_place(&[7], &[6]).map_err(|error| error.to_string()),
            Err("operands could not be broadcast together with shapes (7,) (6,) (7,) ".to_owned())
        );
        assert_eq!(
            in_place(&[7], &[2, 7]).map_err(|error| error.to_string()),
            Err(
                "non-broadcastable output operand with shape (7,) doesn't match the broadcast \
                 shape (2,7)"
                    .to_owned()
            )
        );
        assert_eq!(in_place(&[7], &[1]), Ok(()));
        assert_eq!(in_place(&[7], &[]), Ok(()));
    }

    #[test]
    fn an_axis_of_one_repeats_its_element() {
        let (joint, values) = map((&[2, 1], &[1, 2]), (&[3], &[10, 20, 30]), |a, b| a + b).unwrap();
        assert_eq!(joint, vec![2, 3]);
        assert_eq!(values, vec![11, 21, 31, 12, 22, 32]);
    }
}
