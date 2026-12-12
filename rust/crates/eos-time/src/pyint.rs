//! Python's integer division and remainder (`//`, `%`, `divmod`) on `i64` and `i128`.
//!
//! Python rounds the quotient down and gives the remainder the sign of the divisor.

/// `a // b` for `b != 0`.
pub fn floor_div(a: i64, b: i64) -> i64 {
    let q = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

/// `a % b` for `b != 0`.
pub fn modulo(a: i64, b: i64) -> i64 {
    let r = a % b;
    if r != 0 && ((r < 0) != (b < 0)) {
        r + b
    } else {
        r
    }
}

/// `divmod(a, b)` for `b != 0`.
pub fn divmod(a: i64, b: i64) -> (i64, i64) {
    (floor_div(a, b), modulo(a, b))
}

/// `a // b` for `b != 0` on `i128`.
pub fn floor_div_128(a: i128, b: i128) -> i128 {
    let q = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

/// `a % b` for `b != 0` on `i128`.
pub fn modulo_128(a: i128, b: i128) -> i128 {
    let r = a % b;
    if r != 0 && ((r < 0) != (b < 0)) {
        r + b
    } else {
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_python() {
        assert_eq!(divmod(-7, 2), (-4, 1));
        assert_eq!(divmod(7, -2), (-4, -1));
        assert_eq!(divmod(-7, -2), (3, -1));
        assert_eq!(divmod(6, 3), (2, 0));
        assert_eq!(floor_div_128(-1, 1_000_000), -1);
        assert_eq!(modulo_128(-1, 1_000_000), 999_999);
    }
}
