//! Python ints of any size ([`Int`]) and sets of orders as Python ints ([`Mask`]).
//!
//! The settings of an appliance hold ints without an upper bound (`num_cycles`,
//! `min_cycle_gap_h`, `consumption_wh`, `load_profile_interval_seconds`), and the
//! reference computes with them as Python ints: a gap of 2^61 hours is
//! 9223372036854775808 slots of 15 minutes, and 64 cycles have the mask
//! 18446744073709551615. [`Int`] is such an int, an `i128` while it fits and a
//! [`BigInt`] beyond; [`Mask`] is a non-negative int as a set of bits, with the bit
//! operations the masks of the orders use.
//!
//! The ints that the reference cannot create are the ones it raises for:
//! [`Mask::shift_one`] (`1 << n`) and [`list_of`] (`[x] * n`) return the `MemoryError` of
//! a size that cannot be allocated on x86-64 and the typed refusal of a size whose
//! allocation depends on the memory of the machine (see "eos-appliance" in
//! `rust/PORTING.md`).

use std::cmp::Ordering;
use std::fmt;

use eos_numeric::MEMORY_BOUND;
use eos_time::error::{Kind, PyError};
use eos_time::pyint::BigInt;

/// The smallest allocation that can never succeed on x86-64: user addresses have at most
/// 56 bits (with five-level paging; 47 bits with four levels).
pub const UNMAPPABLE_BYTES: u128 = 1 << 56;

/// A Python `int` of any size.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Int(Repr);

/// `Small` whenever the value fits an `i128`, so that equal values are equal
/// representations.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Repr {
    Small(i128),
    Big(BigInt),
}

/// `2**64` as an int.
fn two_pow_64() -> BigInt {
    BigInt::from_i128(1_i128 << 64)
}

impl Int {
    /// `0`.
    #[must_use]
    pub fn zero() -> Self {
        Self(Repr::Small(0))
    }

    fn from_big(value: BigInt) -> Self {
        match value.to_i128() {
            Some(small) => Self(Repr::Small(small)),
            None => Self(Repr::Big(value)),
        }
    }

    /// The value as a [`BigInt`].
    #[must_use]
    pub fn to_big(&self) -> BigInt {
        match &self.0 {
            Repr::Small(v) => BigInt::from_i128(*v),
            Repr::Big(b) => b.clone(),
        }
    }

    /// The value as `i128`, `None` if it does not fit.
    #[must_use]
    pub fn to_i128(&self) -> Option<i128> {
        match self.0 {
            Repr::Small(v) => Some(v),
            Repr::Big(_) => None,
        }
    }

    /// The value as `i64`, `None` if it does not fit.
    #[must_use]
    pub fn to_i64(&self) -> Option<i64> {
        self.to_i128().and_then(|v| i64::try_from(v).ok())
    }

    /// `x < 0`.
    #[must_use]
    pub fn is_negative(&self) -> bool {
        match &self.0 {
            Repr::Small(v) => *v < 0,
            Repr::Big(b) => b.is_negative(),
        }
    }

    /// `x == 0`.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        matches!(self.0, Repr::Small(0))
    }

    /// `x + y`.
    #[must_use]
    pub fn add(&self, other: &Int) -> Int {
        if let (Repr::Small(a), Repr::Small(b)) = (&self.0, &other.0)
            && let Some(sum) = a.checked_add(*b)
        {
            return Self(Repr::Small(sum));
        }
        Self::from_big(self.to_big().add(&other.to_big()))
    }

    /// `x - y`.
    #[must_use]
    pub fn sub(&self, other: &Int) -> Int {
        if let (Repr::Small(a), Repr::Small(b)) = (&self.0, &other.0)
            && let Some(difference) = a.checked_sub(*b)
        {
            return Self(Repr::Small(difference));
        }
        Self::from_big(self.to_big().sub(&other.to_big()))
    }

    /// `x * y`.
    #[must_use]
    pub fn mul(&self, other: &Int) -> Int {
        if let (Repr::Small(a), Repr::Small(b)) = (&self.0, &other.0)
            && let Some(product) = a.checked_mul(*b)
        {
            return Self(Repr::Small(product));
        }
        Self::from_big(self.to_big().mul(&other.to_big()))
    }

    /// `-x`.
    #[must_use]
    pub fn neg(&self) -> Int {
        Int::zero().sub(self)
    }

    /// `abs(x)`.
    #[must_use]
    pub fn abs(&self) -> Int {
        if self.is_negative() {
            self.neg()
        } else {
            self.clone()
        }
    }

    /// `x // y`, rounded towards minus infinity.
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError("integer division or modulo by zero")` for `y == 0`.
    pub fn floor_div(&self, divisor: &Int) -> Result<Int, PyError> {
        if divisor.is_zero() {
            return Err(PyError::new(
                Kind::ZeroDivisionError,
                "integer division or modulo by zero",
            ));
        }
        if let (Repr::Small(a), Repr::Small(b)) = (&self.0, &divisor.0)
            && let (Some(q), Some(r)) = (a.checked_div(*b), a.checked_rem(*b))
        {
            let q = if r != 0 && ((r < 0) != (*b < 0)) {
                q - 1
            } else {
                q
            };
            return Ok(Self(Repr::Small(q)));
        }
        if let Some(d) = divisor.to_i64() {
            return Ok(Self::from_big(self.to_big().divmod_i64(d).0));
        }
        // Both beyond 64 bits (or the quotient of i128::MIN by -1): long division of the
        // magnitudes by doubling, then the floor of the signed quotient.
        let (n, d) = (self.abs().to_big(), divisor.abs().to_big());
        let mut steps = vec![d.clone()];
        while let Some(top) = steps.last()
            && top.add(top) <= n
        {
            let next = top.add(top);
            steps.push(next);
        }
        let mut quotient = BigInt::zero();
        let mut rest = n;
        let mut place = BigInt::from(1);
        let mut places = vec![place.clone()];
        for _ in 1..steps.len() {
            place = place.add(&place);
            places.push(place.clone());
        }
        for (step, place) in steps.iter().zip(&places).rev() {
            if *step <= rest {
                rest = rest.sub(step);
                quotient = quotient.add(place);
            }
        }
        let negative = self.is_negative() != divisor.is_negative();
        let quotient = Self::from_big(quotient);
        Ok(if !negative {
            quotient
        } else if rest.is_zero() {
            quotient.neg()
        } else {
            quotient.neg().sub(&Int::from(1_i64))
        })
    }

    /// The exact int of an integral float, or the errors of `int(x)` for a float that is
    /// not finite.
    fn of_whole_float(whole: f64) -> Result<Int, PyError> {
        if whole.is_nan() {
            return Err(PyError::value("cannot convert float NaN to integer"));
        }
        if whole.is_infinite() {
            return Err(PyError::overflow(
                "cannot convert float infinity to integer",
            ));
        }
        // 2**127 is exact as a float; every float below it in magnitude is an exact i128.
        const LIMIT: f64 = 170_141_183_460_469_231_731_687_303_715_884_105_728.0;
        if whole.abs() < LIMIT {
            #[allow(clippy::cast_possible_truncation)]
            return Ok(Self(Repr::Small(whole as i128)));
        }
        Ok(Self::from_big(BigInt::from_f64(whole)?))
    }

    /// `int(x)` of a float: towards zero.
    ///
    /// # Errors
    ///
    /// `ValueError` for NaN, `OverflowError` for an infinity.
    pub fn trunc_f64(x: f64) -> Result<Int, PyError> {
        Self::of_whole_float(x.trunc())
    }

    /// `math.floor(x)` of a float.
    ///
    /// # Errors
    ///
    /// As [`Int::trunc_f64`].
    pub fn floor_f64(x: f64) -> Result<Int, PyError> {
        Self::of_whole_float(x.floor())
    }

    /// `math.ceil(x)` of a float.
    ///
    /// # Errors
    ///
    /// As [`Int::trunc_f64`].
    pub fn ceil_f64(x: f64) -> Result<Int, PyError> {
        Self::of_whole_float(x.ceil())
    }

    /// `round(x)` of a float: to the nearest int, ties to even.
    ///
    /// # Errors
    ///
    /// As [`Int::trunc_f64`].
    pub fn round_f64(x: f64) -> Result<Int, PyError> {
        Self::of_whole_float(x.round_ties_even())
    }

    /// `float(x)`, correctly rounded.
    ///
    /// # Errors
    ///
    /// `OverflowError("int too large to convert to float")`.
    pub fn to_f64(&self) -> Result<f64, PyError> {
        match &self.0 {
            // Rust converts an i128 to the nearest float, ties to even, as Python does.
            #[allow(clippy::cast_precision_loss)]
            Repr::Small(v) => Ok(*v as f64),
            Repr::Big(b) => b.to_f64(),
        }
    }

    /// `x / d` of Python ints for an int `d` of 64 bits: the exact quotient rounded once
    /// to the nearest float.
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError("division by zero")` and `OverflowError("integer division
    /// result too large for a float")`.
    pub fn true_div(&self, divisor: i64) -> Result<f64, PyError> {
        if divisor == 0 {
            return Err(PyError::new(Kind::ZeroDivisionError, "division by zero"));
        }
        if let Some(n) = self.to_i64() {
            return eos_numeric::py::true_div_int(n, divisor)
                .map_err(|e| PyError::new(Kind::ZeroDivisionError, e.to_string()));
        }
        // |x| >= 2**63 >= |d|: the quotient is at least 1. A quotient of at least 2**55
        // has two bits below the 53 of the float and one more; a remainder that is not 0
        // sets its lowest bit, so rounding the int rounds the exact quotient.
        let n = self.abs().to_big();
        let d = divisor.unsigned_abs();
        // `x // d` and whether `x % d` is not 0, for `d` up to 2**63 (in two steps).
        let divide = |x: &BigInt| -> (BigInt, bool) {
            match i64::try_from(d) {
                Ok(d) => {
                    let (q, r) = x.divmod_i64(d);
                    (q, r != 0)
                }
                Err(_) => {
                    let (half, low) = x.divmod_i64(1_i64 << 62);
                    let (q, r) = half.divmod_i64(2);
                    (q, low != 0 || r != 0)
                }
            }
        };
        let enough = BigInt::from_i128(1_i128 << 55);
        let sticky = |(q, inexact): (BigInt, bool)| {
            let odd = q.divmod_i64(2).1 == 1;
            if inexact && !odd {
                q.add(&BigInt::from(1))
            } else {
                q
            }
        };
        let too_large = || PyError::overflow("integer division result too large for a float");
        let (q, inexact) = divide(&n);
        let magnitude = if q >= enough {
            sticky((q, inexact)).to_f64().map_err(|_| too_large())?
        } else {
            // d > 2**8: scale by 2**64, which a float divides exactly.
            let scaled = sticky(divide(&n.mul(&two_pow_64())));
            scaled.to_f64().map_err(|_| too_large())? / 18_446_744_073_709_551_616.0
        };
        Ok(if self.is_negative() != (divisor < 0) {
            -magnitude
        } else {
            magnitude
        })
    }

    /// Exact comparison with a float (`int < float` and so on); `None` for NaN.
    #[must_use]
    pub fn cmp_f64(&self, x: f64) -> Option<Ordering> {
        match self.to_i64() {
            Some(small) => eos_time::pyint::cmp_i64_f64(small, x),
            None => self.to_big().cmp_f64(x),
        }
    }
}

impl Ord for Int {
    fn cmp(&self, other: &Self) -> Ordering {
        match (&self.0, &other.0) {
            (Repr::Small(a), Repr::Small(b)) => a.cmp(b),
            _ => self.to_big().cmp(&other.to_big()),
        }
    }
}

impl PartialOrd for Int {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Int {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Repr::Small(v) => write!(f, "{v}"),
            Repr::Big(b) => write!(f, "{b}"),
        }
    }
}

impl From<i128> for Int {
    fn from(value: i128) -> Self {
        Self(Repr::Small(value))
    }
}

impl From<i64> for Int {
    fn from(value: i64) -> Self {
        Self(Repr::Small(i128::from(value)))
    }
}

impl From<u64> for Int {
    fn from(value: u64) -> Self {
        Self(Repr::Small(i128::from(value)))
    }
}

impl From<usize> for Int {
    fn from(value: usize) -> Self {
        // usize has at most 64 bits on the platforms of the port.
        Self(Repr::Small(value as i128))
    }
}

impl From<bool> for Int {
    fn from(value: bool) -> Self {
        Self(Repr::Small(i128::from(value)))
    }
}

impl From<BigInt> for Int {
    fn from(value: BigInt) -> Self {
        Self::from_big(value)
    }
}

impl From<&BigInt> for Int {
    fn from(value: &BigInt) -> Self {
        Self::from_big(value.clone())
    }
}

// ---------------------------------------------------------------- allocation sizes

/// The bytes CPython 3.13 asks for to hold `1 << n` (`long_lshift1` and `_PyLong_New`:
/// a header of 24 bytes and a digit of 4 bytes per 30 bits), or the `OverflowError`
/// it raises without asking (`divmod_shift` clips a shift beyond its digits).
fn shift_bytes(n: &Int) -> Result<u128, PyError> {
    const MAX_LONG_DIGITS: i128 = (i64::MAX as i128 - 24) / 4;
    const CLIPPED_WORDSHIFT: i128 = i64::MAX as i128 / 4;
    let thirty = Int::from(30_i64);
    let wordshift = n.floor_div(&thirty)?;
    let remshift = n.sub(&wordshift.mul(&thirty));
    let (wordshift, remshift) = match wordshift.to_i128() {
        // A count that fits Py_ssize_t is split as it is.
        Some(w) if n.to_i64().is_some() || w < CLIPPED_WORDSHIFT => (w, remshift),
        _ => (CLIPPED_WORDSHIFT, Int::zero()),
    };
    let newsize = 1 + wordshift + i128::from(!remshift.is_zero());
    if newsize > MAX_LONG_DIGITS {
        return Err(PyError::overflow("too many digits in integer"));
    }
    // newsize is at most 2**61: the bytes fit.
    Ok(24 + 4 * newsize.unsigned_abs())
}

/// Whether the reference can get `bytes`: `Ok` up to [`MEMORY_BOUND`], `MemoryError`
/// with empty text from [`UNMAPPABLE_BYTES`] on, which no x86-64 machine maps, and the
/// typed refusal in between, where it depends on the memory of the machine.
fn allocation(bytes: u128, what: impl FnOnce() -> String) -> Result<(), PyError> {
    if bytes >= UNMAPPABLE_BYTES {
        return Err(PyError::new(Kind::MemoryError, ""));
    }
    if bytes > u128::from(MEMORY_BOUND) {
        return Err(PyError::new(
            Kind::MemoryError,
            format!(
                "{} takes {bytes} bytes: whether the reference gets them depends on the \
                 memory of its machine, and the port allocates no Python value above \
                 {MEMORY_BOUND} bytes",
                what()
            ),
        ));
    }
    Ok(())
}

/// The typed `MemoryError` of a list or mask below [`MEMORY_BOUND`] bytes that this machine
/// gives the port no memory for: whether the reference gets it depends on the memory of its
/// machine too.
pub(crate) fn no_memory(what: &str) -> PyError {
    PyError::new(
        Kind::MemoryError,
        format!(
            "{what}: this machine gives the port no memory for it (whether the reference gets \
             it depends on the memory of its machine)"
        ),
    )
}

/// `items.push(item)`, or the typed `MemoryError` of [`no_memory`] where the allocator
/// refuses the growth (the capacity grows as `push` grows it).
///
/// # Errors
///
/// As described.
pub(crate) fn push<T>(items: &mut Vec<T>, item: T, what: &str) -> Result<(), PyError> {
    items.try_reserve(1).map_err(|_| no_memory(what))?;
    items.push(item);
    Ok(())
}

/// Room for `additional` more items, or the typed `MemoryError` of [`no_memory`].
///
/// # Errors
///
/// As described.
pub(crate) fn reserve<T>(items: &mut Vec<T>, additional: usize, what: &str) -> Result<(), PyError> {
    items
        .try_reserve_exact(additional)
        .map_err(|_| no_memory(what))
}

/// A copy of `items` in memory the allocator may refuse, with the typed `MemoryError` of
/// [`no_memory`].
///
/// # Errors
///
/// As described.
pub(crate) fn copy<T: Clone>(items: &[T], what: &str) -> Result<Vec<T>, PyError> {
    let mut kept = Vec::new();
    reserve(&mut kept, items.len(), what)?;
    kept.extend_from_slice(items);
    Ok(kept)
}

/// Checks `[x] * n` of a list of one item: the `OverflowError` of a count beyond
/// `Py_ssize_t` at either end (below `-2**63` too), CPython's `MemoryError` with empty text for more than `PY_SSIZE_T_MAX`
/// bytes, and the check `allocation` of the 8 bytes of a reference per item. Returns the count,
/// 0 for a count below 1.
///
/// # Errors
///
/// As described.
pub fn list_of(n: &Int) -> Result<u64, PyError> {
    if n.to_i64().is_none() {
        return Err(PyError::overflow(
            "cannot fit 'int' into an index-sized integer",
        ));
    }
    let count = n.to_i128().unwrap_or(0).max(0).unsigned_abs();
    allocation(8 * count, || format!("a list of {count} items"))?;
    // At most MEMORY_BOUND / 8 items.
    Ok(u64::try_from(count).unwrap_or(0))
}

/// Checks `[x] * (1 << n)` without making `1 << n`: the exceptions of the shift first (see
/// [`Mask::shift_one`]), then those of the list ([`list_of`]); `1 << n` from `n = 63` on
/// does not fit `Py_ssize_t`. Returns the count.
///
/// # Errors
///
/// As described.
pub fn list_of_shift(n: &Int) -> Result<u64, PyError> {
    if n.is_negative() {
        return Err(PyError::value("negative shift count"));
    }
    if n.to_i64().is_none_or(|k| k >= 30) {
        allocation(shift_bytes(n)?, || format!("1 << {n}"))?;
    }
    match n.to_i64() {
        Some(k) if k < 63 => list_of(&Int::from(1_i64 << k)),
        _ => Err(PyError::overflow(
            "cannot fit 'int' into an index-sized integer",
        )),
    }
}

// ---------------------------------------------------------------- masks

/// A non-negative Python int as a set of bits: a mask (or choice) of orders, bit `i` for
/// cycle `i`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Mask {
    /// Little-endian words of 64 bits, no zero word at the top; empty is 0.
    words: Vec<u64>,
}

impl Mask {
    /// `0`.
    #[must_use]
    pub fn zero() -> Self {
        Self::default()
    }

    fn trim(mut self) -> Self {
        while self.words.last() == Some(&0) {
            self.words.pop();
        }
        self
    }

    /// The mask of a `u64`.
    #[must_use]
    pub fn from_u64(value: u64) -> Self {
        Self { words: vec![value] }.trim()
    }

    /// The value as `u64`, `None` if it does not fit.
    #[must_use]
    pub fn to_u64(&self) -> Option<u64> {
        match self.words.as_slice() {
            [] => Some(0),
            [word] => Some(*word),
            _ => None,
        }
    }

    /// `x == 0`.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.words.is_empty()
    }

    /// `1 << n` for a bit that the reference can hold (see [`Mask::shift_one`]).
    fn one_at(n: u64) -> Result<Self, PyError> {
        let word = usize::try_from(n / 64).map_err(|_| PyError::new(Kind::MemoryError, ""))?;
        let mut words = Vec::new();
        reserve(&mut words, word + 1, "an int of one bit")?;
        words.resize(word, 0);
        words.push(1 << (n % 64));
        Ok(Self { words })
    }

    /// `1 << n` with Python's exceptions: `ValueError("negative shift count")`, the
    /// `OverflowError` of a shift beyond the digits of an int, and the `MemoryError`s of
    /// its size (see the module).
    ///
    /// # Errors
    ///
    /// As described.
    pub fn shift_one(n: &Int) -> Result<Self, PyError> {
        if n.is_negative() {
            return Err(PyError::value("negative shift count"));
        }
        if let Some(small) = n.to_i64()
            && small < 30
        {
            return Self::one_at(small.unsigned_abs());
        }
        let bytes = shift_bytes(n)?;
        allocation(bytes, || format!("1 << {n}"))?;
        // At most MEMORY_BOUND bytes: n fits 64 bits.
        Self::one_at(n.to_i64().map_or(0, i64::unsigned_abs))
    }

    /// `x |= 1 << n` with the exceptions of `1 << n` (see [`Mask::shift_one`]), without
    /// making the int `1 << n` on its own.
    ///
    /// # Errors
    ///
    /// As [`Mask::shift_one`].
    pub fn or_shift(&mut self, n: i64) -> Result<(), PyError> {
        if n < 0 {
            return Err(PyError::value("negative shift count"));
        }
        if n >= 30 {
            let n = Int::from(n);
            allocation(shift_bytes(&n)?, || format!("1 << {n}"))?;
        }
        let bit = n.unsigned_abs();
        #[allow(clippy::cast_possible_truncation)]
        let word = (bit / 64) as usize;
        if self.words.len() <= word {
            let more = word + 1 - self.words.len();
            reserve(&mut self.words, more, "the bits of an int")?;
            self.words.resize(word + 1, 0);
        }
        self.words[word] |= 1 << (bit % 64);
        Ok(())
    }

    /// Sets bit `n` (`x |= 1 << n` for a bit of a cycle the port holds the windows of).
    pub(crate) fn set(&mut self, n: u64) -> Result<(), PyError> {
        // A bit of a cycle: below the length of a Vec, so the word index fits usize.
        #[allow(clippy::cast_possible_truncation)]
        let word = (n / 64) as usize;
        if self.words.len() <= word {
            let more = word + 1 - self.words.len();
            reserve(&mut self.words, more, "the bits of an int")?;
            self.words.resize(word + 1, 0);
        }
        self.words[word] |= 1 << (n % 64);
        Ok(())
    }

    /// `x.bit_count()`.
    #[must_use]
    pub fn count_ones(&self) -> u64 {
        self.words.iter().map(|w| u64::from(w.count_ones())).sum()
    }

    /// `x >> n & 1`.
    #[must_use]
    pub fn bit(&self, n: u64) -> bool {
        usize::try_from(n / 64)
            .ok()
            .and_then(|i| self.words.get(i))
            .is_some_and(|w| (w >> (n % 64)) & 1 == 1)
    }

    /// `x | y`.
    #[must_use]
    pub fn or(&self, other: &Mask) -> Mask {
        let (long, short) = if self.words.len() >= other.words.len() {
            (self, other)
        } else {
            (other, self)
        };
        let mut words = long.words.clone();
        for (w, o) in words.iter_mut().zip(&short.words) {
            *w |= o;
        }
        Self { words }
    }

    /// `x & y`.
    #[must_use]
    pub fn and(&self, other: &Mask) -> Mask {
        Self {
            words: self
                .words
                .iter()
                .zip(&other.words)
                .map(|(a, b)| a & b)
                .collect(),
        }
        .trim()
    }

    /// `x & ~y`.
    #[must_use]
    pub fn and_not(&self, other: &Mask) -> Mask {
        Self {
            words: self
                .words
                .iter()
                .enumerate()
                .map(|(i, a)| a & !other.words.get(i).copied().unwrap_or(0))
                .collect(),
        }
        .trim()
    }

    /// `x & y != 0`.
    #[must_use]
    pub fn intersects(&self, other: &Mask) -> bool {
        self.words.iter().zip(&other.words).any(|(a, b)| a & b != 0)
    }

    /// `x + y`.
    #[must_use]
    pub fn add(&self, other: &Mask) -> Mask {
        let len = self.words.len().max(other.words.len());
        let mut words = Vec::with_capacity(len + 1);
        let mut carry = false;
        for i in 0..len {
            let a = self.words.get(i).copied().unwrap_or(0);
            let b = other.words.get(i).copied().unwrap_or(0);
            let (sum, c1) = a.overflowing_add(b);
            let (sum, c2) = sum.overflowing_add(u64::from(carry));
            words.push(sum);
            carry = c1 || c2;
        }
        if carry {
            words.push(1);
        }
        Self { words }.trim()
    }

    /// The positions of the bits that are set, ascending.
    pub fn ones(&self) -> impl Iterator<Item = u64> + '_ {
        self.words.iter().enumerate().flat_map(|(i, &word)| {
            (0..64_u64)
                .filter(move |b| (word >> b) & 1 == 1)
                .map(move |b| i as u64 * 64 + b)
        })
    }

    /// The value as an [`Int`].
    #[must_use]
    pub fn to_int(&self) -> Int {
        if let Some(small) = self.to_u64() {
            return Int::from(small);
        }
        let base = two_pow_64();
        let mut value = BigInt::zero();
        for &word in self.words.iter().rev() {
            value = value.mul(&base).add(&BigInt::from_i128(i128::from(word)));
        }
        Int::from(value)
    }

    /// The mask of a non-negative int, `None` for a negative one.
    #[must_use]
    pub fn from_int(value: &Int) -> Option<Mask> {
        if value.is_negative() {
            return None;
        }
        if let Some(small) = value.to_i128() {
            let small = small.unsigned_abs();
            return Some(
                Self {
                    words: vec![small as u64, (small >> 64) as u64],
                }
                .trim(),
            );
        }
        let mut rest = value.to_big();
        let mut words = Vec::new();
        // Two halves of 32 bits per word: the divisor of divmod_i64 has 64 bits.
        while !rest.is_zero() {
            let (high, low) = rest.divmod_i64(1 << 32);
            let (next, middle) = high.divmod_i64(1 << 32);
            words.push((middle.unsigned_abs() << 32) | low.unsigned_abs());
            rest = next;
        }
        Some(Self { words }.trim())
    }
}

impl Ord for Mask {
    fn cmp(&self, other: &Self) -> Ordering {
        self.words
            .len()
            .cmp(&other.words.len())
            .then_with(|| self.words.iter().rev().cmp(other.words.iter().rev()))
    }
}

impl PartialOrd for Mask {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Mask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.to_int().fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn big(text: &str) -> Int {
        Int::from(BigInt::from_ascii_digits(text.as_bytes(), false))
    }

    #[test]
    fn sixty_four_bits_are_the_python_int() {
        let mut mask = Mask::zero();
        for bit in 0..64 {
            mask = mask.or(&Mask::shift_one(&Int::from(bit as i64)).unwrap());
        }
        assert_eq!(mask.to_string(), "18446744073709551615");
        assert_eq!(mask.count_ones(), 64);
        assert_eq!(Mask::from_int(&mask.to_int()), Some(mask.clone()));
        let one = Mask::from_u64(1);
        assert_eq!(mask.add(&one).to_string(), "18446744073709551616");
    }

    #[test]
    fn shifts_raise_as_cpython_does() {
        let kind = |n: Int| {
            Mask::shift_one(&n)
                .map(|_| ())
                .map_err(|e| (e.kind, e.message))
        };
        assert_eq!(
            kind(Int::from(-1_i64)),
            Err((Kind::ValueError, "negative shift count".to_owned()))
        );
        // 2**38 bits are 2**35 bytes and a header: above the bound, so the typed refusal.
        assert!(
            matches!(kind(Int::from(1_i64 << 38)), Err((Kind::MemoryError, m)) if !m.is_empty())
        );
        // 2**63 - 1 bits are about 2**60 bytes: no x86-64 machine maps them.
        assert_eq!(
            kind(Int::from(i64::MAX)),
            Err((Kind::MemoryError, String::new()))
        );
        assert_eq!(
            kind(big("18446744073709551616")),
            Err((Kind::MemoryError, String::new()))
        );
        assert_eq!(
            kind(big("1267650600228229401496703205376")),
            Err((Kind::OverflowError, "too many digits in integer".to_owned()))
        );
    }

    /// `2**1024 / -2**63` is `-2**961` in Python (measured: `-1.94906280228e+289`), though
    /// `2**1024` is no float; `((2**53 + 1) * 2**63 + 1) / -2**63` is `-9007199254740994.0`,
    /// the remainder taking the midpoint `2**53 + 1` up (without it, `-9007199254740992.0`).
    #[test]
    fn division_by_minus_two_to_the_63_divides_the_ints() {
        let two_1024 = big(
            "179769313486231590772930519078902473361797697894230657273430081157732675805500963\
             132708477322407536021120113879871393357658789768814416622492847430639474124377767\
             893424865485276302219601246094119453082952085005768838150682342462881473913110540\
             827237163350510684586298239947245938479716304835356329624224137216",
        );
        assert_eq!(two_1024.true_div(i64::MIN), Ok(-1.94906280228e289));
        assert_eq!(
            big("83076749736557251279859978122297345").true_div(i64::MIN),
            Ok(-9007199254740994.0)
        );
    }

    #[test]
    fn lists_raise_as_cpython_does() {
        assert_eq!(list_of(&Int::from(4_i64)), Ok(4));
        assert_eq!(list_of(&Int::from(-4_i64)), Ok(0));
        // `[0] * -2**63` is `[]`; `[0] * (-2**63 - 1)` raises (measured).
        assert_eq!(list_of(&Int::from(i64::MIN)), Ok(0));
        assert_eq!(
            list_of(&Int::zero().sub(&big("9223372036854775809"))),
            Err(PyError::overflow(
                "cannot fit 'int' into an index-sized integer"
            ))
        );
        assert!(
            matches!(list_of(&Int::from(1_i64 << 33)), Err(e) if e.kind == Kind::MemoryError && !e.message.is_empty())
        );
        for n in [53, 59, 60, 62] {
            assert_eq!(
                list_of(&Int::from(1_i64 << n)),
                Err(PyError::new(Kind::MemoryError, "")),
                "2**{n}"
            );
        }
        assert_eq!(
            list_of(&big("9223372036854775808")),
            Err(PyError::overflow(
                "cannot fit 'int' into an index-sized integer"
            ))
        );
    }

    #[test]
    fn floor_division_of_wide_ints() {
        let a = big("100000000000000000000000000000000000000000000000001");
        let d = big("30000000000000000000000000000000000000000");
        assert_eq!(a.floor_div(&d).unwrap().to_string(), "3333333333");
        assert_eq!(a.neg().floor_div(&d).unwrap().to_string(), "-3333333334");
        assert_eq!(
            Int::from(i128::MIN)
                .floor_div(&Int::from(-1_i64))
                .unwrap()
                .to_string(),
            "170141183460469231731687303715884105728"
        );
        assert_eq!(
            Int::from(-7_i64).floor_div(&Int::from(2_i64)).unwrap(),
            Int::from(-4_i64)
        );
    }

    #[test]
    fn true_division_rounds_once() {
        // Measured in Python 3.13: (2**63) / 3 and (2**1025) / 3.
        assert_eq!(
            big("9223372036854775808").true_div(3),
            Ok(3.074_457_345_618_258_4e18)
        );
        let two_1025 = Int::from(1_i64 << 62)
            .to_big()
            .mul(&Int::from(1_i64 << 62).to_big());
        let mut v = Int::from(two_1025);
        for _ in 0..901 {
            v = v.add(&v);
        }
        assert_eq!(v.true_div(3), Ok(1.198_462_089_908_210_5e308));
        assert_eq!(
            v.add(&v).add(&v).add(&v).true_div(2),
            Err(PyError::overflow(
                "integer division result too large for a float"
            ))
        );
    }
}
