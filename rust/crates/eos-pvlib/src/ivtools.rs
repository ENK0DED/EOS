//! The Lambert W function of pvlib, `pvlib/ivtools/utils.py`.

/// Returns `pvlib/ivtools/utils.py:_log_lambertw`: the Lambert W function of `x` given
/// `log(x)`, by three Newton steps. NaN for `x <= 1`.
#[must_use]
pub fn log_lambertw(logx: f64) -> f64 {
    // handles overflow cases, but results in nan for x <= 1
    let mut w = logx - logx.ln(); // initial guess, w = log(x) - log(log(x))

    for _ in 0..3 {
        // Newton's. Halley's is not substantially faster or more accurate
        // because f''(w) = -1 / (w**2) is small for large w
        w = w * (1.0 - w.ln() + logx) / (1.0 + w);
    }
    w
}

/// Returns `pvlib/ivtools/utils.py:_lambertw_pvlib`: the Lambert W function of one
/// element of an array, by three steps of Halley's method up to 100 and of Newton's
/// method on the logarithm above.
#[must_use]
pub fn lambertw_pvlib(x: f64) -> f64 {
    let small = x <= 100.0;
    if !small {
        // for large x, solve 0 = f(w) = w + log(w) - log(x) using Newton's
        return log_lambertw(x.ln());
    }
    // for small x, solve 0 = g(w) = w * exp(w) - x using Halley's method
    let z = x;
    let temp = x.ln_1p();
    let mut g = temp - temp.ln_1p();
    for _ in 0..3 {
        let expg = g.exp();
        let g_expg_z = g * expg - z;
        let g_p1 = g + 1.0;
        g -= g_expg_z * g_p1 / (expg * (g_p1 * g_p1) - 0.5 * (g + 2.0) * g_expg_z);
    }
    g
}
