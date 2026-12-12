//! L-BFGS-B, the limited memory quasi-Newton method for bound constrained problems.
//!
//! Port of `scipy/optimize/__lbfgsb.c` of scipy 1.17.1 (the C translation of L-BFGS-B 3.0
//! by Zhu, Byrd, Lu, Nocedal and Morales). Each function has the name of the C function it
//! ports and computes with the same operations in the same order; the linear algebra goes
//! through [`crate::openblas`], as the C code calls BLAS and LAPACK.
//!
//! The solver works by reverse communication like the C code: [`Lbfgsb::setulb`] returns
//! with a [`Task`], and the caller evaluates the function or stops. The driver is
//! [`crate::minimize`]. Golden cases: `holtwinters/scipy/minimize_lbfgsb`, and
//! `holtwinters/scipy/setulb_script`, which drives the solver call by call with chosen answers.
//!
//! What the compiled C code does and the source does not say:
//!
//! - `pow(x, 2.0)` is compiled to `x * x`.
//! - `fmax` and `fmin` are those of glibc 2.43 on x86-64: a quiet NaN loses against a
//!   number, a signalling NaN on either side gives the quiet NaN of `x + y`, and of two
//!   equal values (zeros of either sign) the second one is returned. The compiler was free
//!   to swap the two arguments. The calls here have the order of the machine code of the
//!   wheel (`_lbfgsb.cpython-313-x86_64-linux-gnu.so`), which differs from 17 of the 30
//!   calls of the source (`grep -oE 'f(min|max)\(' __lbfgsb.c`, nested calls counted
//!   one by one):
//!   `mainlb` (the inner call of `fmax(fmax(|f|, |fold|), 1)`), `lnsrlb` (`fmin(u, x)`),
//!   `projgr` (`fmax(|g|, sbgnrm)`), all four calls of `subsm`, `dcsrch`
//!   (`fmin(sty, stx)`, `fmax(sty, stx)`) and `dcstep` (the outer call of each of the
//!   three `fmax(fmax(|dx|, |dp|), |theta|)` and of the one with `dy`,
//!   `fmax(radicand, 0)`, `fmin(closer, stp + 0.66 * (sty - stp))` and its `fmax`,
//!   `fmin(farther, stpmax)`). The order decides the sign of a zero at a bound that is a
//!   zero of the other sign (golden cases "subsm, ..." of `setulb_script` for the four
//!   calls of `subsm`); for the arguments that are absolute values no input tells the
//!   orders apart.
//! - Nothing is fused: the extension module holds no FMA instruction.

// The loops of the C code run over indices that address several arrays.
#![allow(clippy::needless_range_loop)]

use crate::error::NotPorted;
use crate::openblas::{
    daxpy, ddot, dnrm2, dpotrf_upper, dscal, dtrtrs_upper, dtrtrs_upper_transposed,
};

/// The machine precision the C code works with.
const EPSMACH: f64 = 2.220_446_049_250_313e-16;

/// What [`Lbfgsb::setulb`] asks of its caller, `enum Status` of the C code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    /// The first call.
    Start,
    /// An iteration is done: `x` is the new iterate.
    NewX,
    /// The memory was dropped and the iteration restarted (never returned).
    Restart,
    /// Evaluate the function and its gradient at `x`.
    Fg,
    /// A convergence test is met.
    Convergence,
    /// The caller asked to stop.
    Stop,
    /// A warning of the line search (only used inside it).
    Warning,
    /// The input is wrong.
    Error,
    /// The line search failed.
    Abnormal,
}

impl Task {
    /// Returns the name scipy puts in front of the message of a result.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Start => "START",
            Self::NewX => "NEW_X",
            Self::Restart => "RESTART",
            Self::Fg => "FG",
            Self::Convergence => "CONVERGENCE",
            Self::Stop => "STOP",
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
            Self::Abnormal => "ABNORMAL",
        }
    }

    /// Returns the value of `enum Status` of the C code, `task[0]` of scipy's `setulb`.
    #[must_use]
    pub fn code(self) -> i32 {
        match self {
            Self::Start => 0,
            Self::NewX => 1,
            Self::Restart => 2,
            Self::Fg => 3,
            Self::Convergence => 4,
            Self::Stop => 5,
            Self::Warning => 6,
            Self::Error => 7,
            Self::Abnormal => 8,
        }
    }
}

/// The detail of a [`Task`], `enum StatusMsg` of the C code (the line search details are
/// left out: nothing reads them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    /// No detail.
    None,
    /// Evaluate at the start point.
    FgStart,
    /// Evaluate for the line search.
    FgLnsrch,
    /// The projected gradient is small enough.
    ConvGrad,
    /// The function value changed too little.
    ConvF,
    /// Stopped for the time limit (not used by scipy).
    StopCpu,
    /// Stopped: too many function evaluations.
    StopIter,
    /// Stopped: too many iterations.
    StopIterC,
    /// A lower bound is above its upper bound.
    ErrorNoFeas,
    /// `factr` is negative.
    ErrorFactr,
    /// No memory (`m <= 0`).
    ErrorM,
    /// No variables (`n <= 0`).
    ErrorN,
}

impl Message {
    /// Returns the text of scipy's `task_messages`.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::None | Self::FgStart | Self::FgLnsrch => "",
            Self::ConvGrad => "NORM OF PROJECTED GRADIENT <= PGTOL",
            Self::ConvF => "RELATIVE REDUCTION OF F <= FACTR*EPSMCH",
            Self::StopCpu => "CPU EXCEEDING THE TIME LIMIT",
            Self::StopIter => "TOTAL NO. OF F,G EVALUATIONS EXCEEDS LIMIT",
            Self::StopIterC => "TOTAL NO. OF ITERATIONS REACHED LIMIT",
            Self::ErrorNoFeas => "NO FEASIBLE SOLUTION",
            Self::ErrorFactr => "FACTR < 0",
            Self::ErrorM => "M <= 0",
            Self::ErrorN => "N <= 0",
        }
    }

    /// Returns the value of `enum StatusMsg` of the C code, `task[1]` of scipy's `setulb`.
    #[must_use]
    pub fn code(self) -> i32 {
        match self {
            Self::None => 0,
            Self::FgStart => 301,
            Self::FgLnsrch => 302,
            Self::ConvGrad => 401,
            Self::ConvF => 402,
            Self::StopCpu => 501,
            Self::StopIter => 502,
            Self::StopIterC => 504,
            Self::ErrorNoFeas => 701,
            Self::ErrorFactr => 702,
            Self::ErrorM => 711,
            Self::ErrorN => 712,
        }
    }
}

/// The kind of bounds of a variable, `nbd` of the C code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BoundKind {
    /// No bounds.
    Free = 0,
    /// A lower bound only.
    Lower = 1,
    /// Both bounds.
    Both = 2,
    /// An upper bound only.
    Upper = 3,
}

impl BoundKind {
    /// Whether the variable has a lower bound (`nbd <= 2` for a bounded variable).
    fn has_lower(self) -> bool {
        matches!(self, Self::Lower | Self::Both)
    }

    /// Whether the variable has an upper bound (`nbd >= 2`).
    fn has_upper(self) -> bool {
        matches!(self, Self::Both | Self::Upper)
    }
}

/// Returns whether `x` is a signalling NaN: a NaN with the quiet bit (51) clear.
fn is_signalling(x: f64) -> bool {
    x.is_nan() && x.to_bits() & QUIET_BIT == 0
}

/// The quiet bit of a NaN of x86-64.
const QUIET_BIT: u64 = 1 << 51;

/// Returns the NaN that SSE computes for `x + y` when one of them is a NaN: the first
/// NaN operand with its quiet bit set. Written out because Rust does not promise NaN bits.
fn quiet_sum(x: f64, y: f64) -> f64 {
    let nan = if x.is_nan() { x } else { y };
    f64::from_bits(nan.to_bits() | QUIET_BIT)
}

/// Returns `fmax(x, y)` of glibc on x86-64: `x + y` for a signalling NaN, the other value
/// for a quiet NaN, `y` for equal values.
fn fmax(x: f64, y: f64) -> f64 {
    if is_signalling(x) || is_signalling(y) {
        quiet_sum(x, y)
    } else if x.is_nan() {
        y
    } else if y.is_nan() || x > y {
        x
    } else {
        y
    }
}

/// Returns `fmin(x, y)` of glibc on x86-64: `x + y` for a signalling NaN, the other value
/// for a quiet NaN, `y` for equal values.
fn fmin(x: f64, y: f64) -> f64 {
    if is_signalling(x) || is_signalling(y) {
        quiet_sum(x, y)
    } else if x.is_nan() {
        y
    } else if y.is_nan() || x < y {
        x
    } else {
        y
    }
}

/// Where `mainlb` continues, the labels of the C code.
#[derive(Clone, Copy)]
enum Label {
    /// After the first evaluation.
    L111,
    /// Start of an iteration: the generalized Cauchy point.
    L222,
    /// Subspace minimization.
    L333,
    /// The search direction.
    L555,
    /// The line search.
    L666,
    /// After an iteration: convergence tests and the update of the memory.
    L777,
}

/// The state of the line search `dcsrch` between its calls (`isave` and `dsave` of the C
/// code). It survives from one line search to the next, and the C code would read it again
/// without a new start when a search began with an error, see [`dcsrch`].
#[derive(Clone, Copy, Debug, Default)]
struct LineSearch {
    brackt: bool,
    stage: i32,
    ginit: f64,
    gtest: f64,
    gx: f64,
    gy: f64,
    finit: f64,
    fx: f64,
    fy: f64,
    stx: f64,
    sty: f64,
    stmin: f64,
    stmax: f64,
    width: f64,
    width1: f64,
}

/// An L-BFGS-B run: the problem, the workspace and everything the C code keeps between
/// calls of `setulb`.
#[derive(Clone, Debug)]
pub struct Lbfgsb {
    /// Number of variables.
    n: usize,
    /// Number of corrections kept (`maxcor`).
    m: usize,
    /// Lower bounds (0 where there is none).
    l: Vec<f64>,
    /// Upper bounds (0 where there is none).
    u: Vec<f64>,
    /// The kind of bounds of each variable.
    nbd: Vec<BoundKind>,
    /// Stop when the relative reduction of f is at most `factr * epsmach`.
    factr: f64,
    /// Stop when the projected gradient is at most this.
    pgtol: f64,
    /// Most steps of a line search.
    maxls: i32,

    /// What the caller has to do.
    task: Task,
    /// The detail of `task`.
    task_msg: Message,
    /// The task of the line search.
    ln_task: Task,

    // The workspace `wa`: the corrections S and Y (n x m), the matrices S'Y, S'S and the
    // Cholesky factor of the middle matrix (m x m), the matrices of the subspace
    // minimization (2m x 2m), and vectors.
    ws: Vec<f64>,
    wy: Vec<f64>,
    sy: Vec<f64>,
    ss: Vec<f64>,
    wt: Vec<f64>,
    wn: Vec<f64>,
    snd: Vec<f64>,
    z: Vec<f64>,
    r: Vec<f64>,
    d: Vec<f64>,
    t: Vec<f64>,
    xp: Vec<f64>,
    /// `wa[0..2m]`: `p` of `cauchy`, the result of `bmv` in `cmprlb`, `wv` of `subsm`.
    wa_p: Vec<f64>,
    /// `wa[2m..4m]`: `c` of `cauchy`.
    wa_c: Vec<f64>,
    /// `wa[4m..6m]`: `wbp` of `cauchy`.
    wa_wbp: Vec<f64>,
    /// `wa[6m..8m]`: `v` of `cauchy`.
    wa_v: Vec<f64>,
    // The integer workspace `iwa`.
    index: Vec<usize>,
    iwhere: Vec<i32>,
    indx2: Vec<usize>,

    // The variables `mainlb` saves in `lsave`, `isave` and `dsave`.
    cnstnd: bool,
    boxed: bool,
    updatd: bool,
    nintol: usize,
    iback: i32,
    nskip: usize,
    head: usize,
    col: usize,
    itail: usize,
    iter: usize,
    iupdat: usize,
    nseg: usize,
    nfgv: i32,
    info: i32,
    ifun: i32,
    iword: i32,
    nfree: usize,
    nact: usize,
    ileave: usize,
    nenter: usize,
    theta: f64,
    fold: f64,
    tol: f64,
    dnorm: f64,
    gd: f64,
    stpmx: f64,
    sbgnrm: f64,
    stp: f64,
    gdold: f64,
    dtd: f64,
    search: LineSearch,
}

impl Lbfgsb {
    /// Sets up a run for `lower.len()` variables.
    ///
    /// A bound that is infinite is no bound, as scipy's driver decides it
    /// (`_lbfgsb_py.py:_minimize_lbfgsb`). `maxcor` is the number of corrections kept.
    ///
    /// # Errors
    ///
    /// [`NotPorted::Maxcor`] if `maxcor` is above [`crate::openblas::MAX_ROWS_MANY_SIDES`]:
    /// the linear algebra is only ported up to that size; scipy runs with it, or raises
    /// when numpy cannot create the work array of that size.
    ///
    /// # Panics
    ///
    /// If `lower` and `upper` differ in length.
    pub fn new(
        lower: &[f64],
        upper: &[f64],
        maxcor: usize,
        factr: f64,
        pgtol: f64,
        maxls: i32,
    ) -> Result<Self, NotPorted> {
        assert!(lower.len() == upper.len(), "bounds of different lengths");
        if maxcor > crate::openblas::MAX_ROWS_MANY_SIDES {
            return Err(NotPorted::Maxcor { maxcor });
        }
        let n = lower.len();
        let m = maxcor;
        let mut l = vec![0.0; n];
        let mut u = vec![0.0; n];
        let mut nbd = vec![BoundKind::Free; n];
        for i in 0..n {
            let has_lower = !lower[i].is_infinite();
            let has_upper = !upper[i].is_infinite();
            if has_lower {
                l[i] = lower[i];
            }
            if has_upper {
                u[i] = upper[i];
            }
            nbd[i] = match (has_lower, has_upper) {
                (false, false) => BoundKind::Free,
                (true, false) => BoundKind::Lower,
                (true, true) => BoundKind::Both,
                (false, true) => BoundKind::Upper,
            };
        }
        Ok(Self {
            n,
            m,
            l,
            u,
            nbd,
            factr,
            pgtol,
            maxls,
            task: Task::Start,
            task_msg: Message::None,
            ln_task: Task::Start,
            ws: vec![0.0; m * n],
            wy: vec![0.0; m * n],
            sy: vec![0.0; m * m],
            ss: vec![0.0; m * m],
            wt: vec![0.0; m * m],
            wn: vec![0.0; 4 * m * m],
            snd: vec![0.0; 4 * m * m],
            z: vec![0.0; n],
            r: vec![0.0; n],
            d: vec![0.0; n],
            t: vec![0.0; n],
            xp: vec![0.0; n],
            wa_p: vec![0.0; 2 * m],
            wa_c: vec![0.0; 2 * m],
            wa_wbp: vec![0.0; 2 * m],
            wa_v: vec![0.0; 2 * m],
            index: vec![0; n],
            iwhere: vec![0; n],
            indx2: vec![0; n],
            cnstnd: false,
            boxed: false,
            updatd: false,
            nintol: 0,
            iback: 0,
            nskip: 0,
            head: 0,
            col: 0,
            itail: 0,
            iter: 0,
            iupdat: 0,
            nseg: 0,
            nfgv: 0,
            info: 0,
            ifun: 0,
            iword: 0,
            nfree: 0,
            nact: 0,
            ileave: 0,
            nenter: 0,
            theta: 0.0,
            fold: 0.0,
            tol: 0.0,
            dnorm: 0.0,
            gd: 0.0,
            stpmx: 0.0,
            sbgnrm: 0.0,
            stp: 0.0,
            gdold: 0.0,
            dtd: 0.0,
            search: LineSearch::default(),
        })
    }

    /// Returns what the caller has to do.
    #[must_use]
    pub fn task(&self) -> Task {
        self.task
    }

    /// Returns the detail of [`Lbfgsb::task`].
    #[must_use]
    pub fn message(&self) -> Message {
        self.task_msg
    }

    /// Asks the solver to stop at its next call, as scipy's driver writes `task`.
    pub fn stop(&mut self, message: Message) {
        self.task = Task::Stop;
        self.task_msg = message;
    }

    /// Returns the number of iterations done.
    #[must_use]
    pub fn iterations(&self) -> usize {
        self.iter
    }

    /// Drops the memory: `col`, `head`, `theta`, `iupdat` and `updatd` as at the start.
    fn refresh(&mut self) {
        self.info = 0;
        self.col = 0;
        self.head = 0;
        self.theta = 1.0;
        self.iupdat = 0;
        self.updatd = false;
    }

    /// Runs the solver until it needs the caller: `setulb` and `mainlb`.
    ///
    /// `x` is the iterate and `g` the gradient at `x`; both are read and written. `f` is
    /// the function value at `x`. scipy passes it by value, so the solver cannot hand a
    /// value back: when it returns to an earlier iterate after a failed line search, `x`
    /// and `g` are restored and the caller keeps the `f` of the last evaluation.
    ///
    /// # Panics
    ///
    /// If `x` or `g` do not have one element per variable.
    #[allow(clippy::too_many_lines)] // one function in the C code, tied together by gotos
    pub fn setulb(&mut self, x: &mut [f64], f: f64, g: &mut [f64]) {
        assert!(
            x.len() == self.n && g.len() == self.n,
            "x and g need {} elements",
            self.n
        );
        let n = self.n;
        let mut f = f;
        let mut wrk = false;
        let entry = if self.task == Task::Start {
            self.col = 0;
            self.head = 0;
            self.theta = 1.0;
            self.iupdat = 0;
            self.updatd = false;
            self.iback = 0;
            self.itail = 0;
            self.iword = 0;
            self.nact = 0;
            self.ileave = 0;
            self.nenter = 0;
            self.fold = 0.0;
            self.dnorm = 0.0;
            self.gd = 0.0;
            self.sbgnrm = 0.0;
            self.stp = 0.0;
            self.gdold = 0.0;
            self.dtd = 0.0;
            self.iter = 0;
            self.nfgv = 0;
            self.nseg = 0;
            self.nintol = 0;
            self.nskip = 0;
            self.nfree = n;
            self.ifun = 0;
            self.tol = self.factr * EPSMACH;
            self.info = 0;
            self.errclb();
            if self.task == Task::Error {
                return;
            }
            self.active(x);
            None
        } else if self.task == Task::Fg && self.task_msg == Message::FgLnsrch {
            Some(Label::L666)
        } else if self.task == Task::NewX {
            Some(Label::L777)
        } else if self.task == Task::Fg && self.task_msg == Message::FgStart {
            Some(Label::L111)
        } else if self.task == Task::Stop {
            if self.task_msg == Message::StopCpu {
                x.copy_from_slice(&self.t);
                g.copy_from_slice(&self.r);
            }
            return;
        } else {
            None
        };
        let Some(mut label) = entry else {
            self.task = Task::Fg;
            self.task_msg = Message::FgStart;
            return;
        };

        loop {
            match label {
                Label::L111 => {
                    self.nfgv = 1;
                    self.sbgnrm = self.projgr(x, g);
                    if self.sbgnrm <= self.pgtol {
                        self.task = Task::Convergence;
                        self.task_msg = Message::ConvGrad;
                        return;
                    }
                    label = Label::L222;
                }
                Label::L222 => {
                    self.iword = -1;
                    if !self.cnstnd && self.col > 0 {
                        // Skip the search for the generalized Cauchy point.
                        self.z.copy_from_slice(x);
                        wrk = self.updatd;
                        self.nseg = 0;
                        label = Label::L333;
                        continue;
                    }
                    self.cauchy(x, g);
                    if self.info != 0 {
                        // Singular triangular system: refresh the memory and restart.
                        self.refresh();
                        continue;
                    }
                    self.nintol += self.nseg;
                    wrk = self.freev();
                    self.nact = n - self.nfree;
                    label = Label::L333;
                }
                Label::L333 => {
                    if self.nfree == 0 || self.col == 0 {
                        label = Label::L555;
                        continue;
                    }
                    if wrk {
                        self.formk();
                    }
                    if self.info != 0 {
                        // The matrix K is not positive definite.
                        self.refresh();
                        label = Label::L222;
                        continue;
                    }
                    self.cmprlb(x, g);
                    if self.info == 0 {
                        self.subsm(x, g);
                    }
                    if self.info != 0 {
                        self.refresh();
                        label = Label::L222;
                        continue;
                    }
                    label = Label::L555;
                }
                Label::L555 => {
                    for i in 0..n {
                        self.d[i] = self.z[i] - x[i];
                    }
                    label = Label::L666;
                }
                Label::L666 => {
                    self.lnsrlb(x, f, g);
                    if self.info != 0 || self.iback >= self.maxls {
                        // Restore the previous iterate.
                        x.copy_from_slice(&self.t);
                        g.copy_from_slice(&self.r);
                        if self.col == 0 {
                            // Abnormal termination.
                            if self.info == 0 {
                                self.info = -9;
                                self.nfgv -= 1;
                                self.ifun -= 1;
                                self.iback -= 1;
                            }
                            self.task = Task::Abnormal;
                            self.task_msg = Message::None;
                            self.iter += 1;
                            return;
                        }
                        // Refresh the memory and restart the iteration.
                        if self.info == 0 {
                            self.nfgv -= 1;
                        }
                        f = self.fold;
                        self.refresh();
                        self.task = Task::Restart;
                        self.task_msg = Message::None;
                        label = Label::L222;
                        continue;
                    }
                    if self.task == Task::Fg && self.task_msg == Message::FgLnsrch {
                        // Return to the caller for the function and the gradient.
                        return;
                    }
                    // A new iterate.
                    self.iter += 1;
                    self.sbgnrm = self.projgr(x, g);
                    return;
                }
                Label::L777 => {
                    if self.sbgnrm <= self.pgtol {
                        self.task = Task::Convergence;
                        self.task_msg = Message::ConvGrad;
                        return;
                    }
                    let ddum = fmax(fmax(f.abs(), self.fold.abs()), 1.0);
                    if (self.fold - f) <= self.tol * ddum {
                        self.task = Task::Convergence;
                        self.task_msg = Message::ConvF;
                        if self.iback >= 10 {
                            self.info = -5;
                        }
                        return;
                    }
                    for i in 0..n {
                        self.r[i] = g[i] - self.r[i];
                    }
                    let rnorm = dnrm2(&self.r);
                    let rr = rnorm * rnorm;
                    let dr;
                    let ddum;
                    #[allow(clippy::float_cmp)]
                    if self.stp == 1.0 {
                        dr = self.gd - self.gdold;
                        ddum = -self.gdold;
                    } else {
                        dr = (self.gd - self.gdold) * self.stp;
                        dscal(self.stp, &mut self.d);
                        ddum = -self.gdold * self.stp;
                    }
                    label = Label::L222;
                    if dr <= EPSMACH * ddum {
                        // Skip the update of the memory.
                        self.nskip += 1;
                        self.updatd = false;
                        continue;
                    }
                    self.updatd = true;
                    self.iupdat += 1;
                    self.matupd(rr, dr);
                    self.formt();
                    if self.info != 0 {
                        self.refresh();
                    }
                }
            }
        }
    }

    /// Projects the start point onto the bounds and classifies the variables: `active`.
    fn active(&mut self, x: &mut [f64]) {
        self.cnstnd = false;
        self.boxed = true;
        for i in 0..self.n {
            if self.nbd[i] != BoundKind::Free {
                if self.nbd[i].has_lower() && x[i] <= self.l[i] {
                    if x[i] < self.l[i] {
                        x[i] = self.l[i];
                    }
                } else if self.nbd[i].has_upper() && x[i] >= self.u[i] && x[i] > self.u[i] {
                    x[i] = self.u[i];
                }
            }
        }
        for i in 0..self.n {
            if self.nbd[i] != BoundKind::Both {
                self.boxed = false;
            }
            if self.nbd[i] == BoundKind::Free {
                self.iwhere[i] = -1;
            } else {
                self.cnstnd = true;
                self.iwhere[i] = if self.nbd[i] == BoundKind::Both && self.u[i] - self.l[i] <= 0.0 {
                    3
                } else {
                    0
                };
            }
        }
    }

    /// Checks the input: `errclb`.
    fn errclb(&mut self) {
        if self.n == 0 {
            self.task = Task::Error;
            self.task_msg = Message::ErrorN;
        }
        if self.m == 0 {
            self.task = Task::Error;
            self.task_msg = Message::ErrorM;
        }
        if self.factr < 0.0 {
            self.task = Task::Error;
            self.task_msg = Message::ErrorFactr;
        }
        for i in 0..self.n {
            if self.nbd[i] == BoundKind::Both && self.l[i] > self.u[i] {
                self.task = Task::Error;
                self.task_msg = Message::ErrorNoFeas;
                self.info = -7;
            }
        }
    }

    /// Computes the generalized Cauchy point along the projected gradient direction into
    /// `z`: `cauchy`.
    #[allow(clippy::too_many_lines)] // one function in the C code
    fn cauchy(&mut self, x: &[f64], g: &[f64]) {
        let (n, m, col, head, theta) = (self.n, self.m, self.col, self.head, self.theta);
        if self.sbgnrm <= 0.0 {
            self.z.copy_from_slice(x);
            return;
        }
        let mut bnded = true;
        let mut nfree = n;
        // The index of the last breakpoint, -1 if there is none.
        let mut nbreak: isize = -1;
        let mut ibkmin: usize = 0;
        let mut bkmin = 0.0;
        let col2 = 2 * col;
        let mut f1 = 0.0;
        let mut tl = 0.0;
        let mut tu = 0.0;
        self.wa_p[..col2].fill(0.0);

        // For the variables whose bounds matter, the breakpoints, and p = W'd.
        for i in 0..n {
            let neggi = -g[i];
            if self.iwhere[i] != 3 && self.iwhere[i] != -1 {
                // The variable is not always fixed and has bounds.
                if self.nbd[i] <= BoundKind::Both {
                    tl = x[i] - self.l[i];
                }
                if self.nbd[i] >= BoundKind::Both {
                    tu = self.u[i] - x[i];
                }
                let xlower = self.nbd[i] <= BoundKind::Both && tl <= 0.0;
                let xupper = self.nbd[i] >= BoundKind::Both && tu <= 0.0;
                self.iwhere[i] = 0;
                if xlower {
                    if neggi <= 0.0 {
                        self.iwhere[i] = 1;
                    }
                } else if xupper {
                    if neggi >= 0.0 {
                        self.iwhere[i] = 2;
                    }
                } else if neggi.abs() <= 0.0 {
                    self.iwhere[i] = -3;
                }
            }
            let mut pointr = head;
            if self.iwhere[i] != 0 && self.iwhere[i] != -1 {
                self.d[i] = 0.0;
            } else {
                self.d[i] = neggi;
                f1 -= neggi * neggi;
                for j in 0..col {
                    self.wa_p[j] += self.wy[i + n * pointr] * neggi;
                    self.wa_p[col + j] += self.ws[i + n * pointr] * neggi;
                    pointr = (pointr + 1) % m;
                }
                if self.nbd[i] <= BoundKind::Both && self.nbd[i] != BoundKind::Free && neggi < 0.0 {
                    // x(i) + d(i) is bounded below.
                    nbreak += 1;
                    let at = nbreak.cast_unsigned();
                    self.indx2[at] = i;
                    self.t[at] = tl / (-neggi);
                    if nbreak == 0 || self.t[at] < bkmin {
                        bkmin = self.t[at];
                        ibkmin = at;
                    }
                } else if self.nbd[i] >= BoundKind::Both && neggi > 0.0 {
                    // x(i) + d(i) is bounded above.
                    nbreak += 1;
                    let at = nbreak.cast_unsigned();
                    self.indx2[at] = i;
                    self.t[at] = tu / neggi;
                    if nbreak == 0 || self.t[at] < bkmin {
                        bkmin = self.t[at];
                        ibkmin = at;
                    }
                } else {
                    // x(i) + d(i) is not bounded.
                    nfree -= 1;
                    self.indx2[nfree] = i;
                    if neggi.abs() > 0.0 {
                        bnded = false;
                    }
                }
            }
        }

        #[allow(clippy::float_cmp)]
        if theta != 1.0 {
            dscal(theta, &mut self.wa_p[col..col2]);
        }
        self.z.copy_from_slice(x);
        if nbreak == -1 && nfree == n {
            // d is zero: the Cauchy point is x.
            return;
        }
        self.wa_c[..col2].fill(0.0);

        let mut f2 = -theta * f1;
        let f2_org = f2;
        if col > 0 {
            self.info = bmv(m, &self.sy, &self.wt, col, &self.wa_p, &mut self.wa_v);
            if self.info != 0 {
                return;
            }
            f2 -= ddot(&self.wa_v[..col2], &self.wa_p[..col2]);
        }
        let mut dtm = -f1 / f2;
        let mut tsum = 0.0;
        self.nseg = 1;

        // Whether the loop over the breakpoints ended by "goto LINE999".
        let mut skip_last_segment = false;
        if nbreak != -1 {
            let mut nleft = nbreak;
            let mut iter: usize = 0;
            let mut tj = 0.0;
            loop {
                // The next breakpoint: the smallest of those left.
                let tj0 = tj;
                let ibp;
                if iter == 0 {
                    tj = bkmin;
                    ibp = self.indx2[ibkmin];
                } else {
                    let last = nbreak.cast_unsigned();
                    if iter == 1 && ibkmin != last {
                        // Replace the already used breakpoint with the last one.
                        self.t[ibkmin] = self.t[last];
                        self.indx2[ibkmin] = self.indx2[last];
                    }
                    let left = nleft.cast_unsigned();
                    hpsolb(left, &mut self.t, &mut self.indx2, iter - 1);
                    tj = self.t[left];
                    ibp = self.indx2[left];
                }
                let dt = tj - tj0;
                if dtm < dt {
                    // The minimizer is within this interval.
                    break;
                }
                // Otherwise fix one variable and go on.
                tsum += dt;
                nleft -= 1;
                iter += 1;
                let mut dibp = self.d[ibp];
                self.d[ibp] = 0.0;
                let zibp;
                if dibp > 0.0 {
                    zibp = self.u[ibp] - x[ibp];
                    self.z[ibp] = self.u[ibp];
                    self.iwhere[ibp] = 2;
                } else {
                    zibp = self.l[ibp] - x[ibp];
                    self.z[ibp] = self.l[ibp];
                    self.iwhere[ibp] = 1;
                }
                // The C code compares the index of the last breakpoint with n, which it
                // never reaches.
                if nleft == -1 && nbreak.cast_unsigned() == n {
                    dtm = dt;
                    skip_last_segment = true;
                    break;
                }
                // Update the derivative information.
                self.nseg += 1;
                let dibp2 = dibp * dibp;
                f1 = f1 + dt * f2 + dibp2 - theta * dibp * zibp;
                f2 -= theta * dibp2;
                if col > 0 {
                    daxpy(dt, &self.wa_p[..col2], &mut self.wa_c[..col2]);
                    // The row of W for the breakpoint.
                    let mut pointr = head;
                    for j in 0..col {
                        self.wa_wbp[j] = self.wy[ibp + n * pointr];
                        self.wa_wbp[col + j] = theta * self.ws[ibp + n * pointr];
                        pointr = (pointr + 1) % m;
                    }
                    self.info = bmv(m, &self.sy, &self.wt, col, &self.wa_wbp, &mut self.wa_v);
                    if self.info != 0 {
                        return;
                    }
                    let wmc = ddot(&self.wa_c[..col2], &self.wa_v[..col2]);
                    let wmp = ddot(&self.wa_p[..col2], &self.wa_v[..col2]);
                    let wmw = ddot(&self.wa_wbp[..col2], &self.wa_v[..col2]);
                    dibp = -dibp;
                    daxpy(dibp, &self.wa_wbp[..col2], &mut self.wa_p[..col2]);
                    dibp = -dibp;
                    f1 += dibp * wmc;
                    f2 = f2 + dibp * 2.0 * wmp - dibp2 * wmw;
                }
                f2 = fmax(EPSMACH * f2_org, f2);
                if nleft >= 0 {
                    dtm = -f1 / f2;
                } else if bnded {
                    dtm = 0.0;
                    break;
                } else {
                    dtm = -f1 / f2;
                    break;
                }
            }
        }
        if !skip_last_segment {
            if dtm <= 0.0 {
                dtm = 0.0;
            }
            tsum += dtm;
            // Move free variables and those whose breakpoints were not reached.
            daxpy(tsum, &self.d, &mut self.z);
        }
        if col > 0 {
            daxpy(dtm, &self.wa_p[..col2], &mut self.wa_c[..col2]);
        }
    }

    /// Computes the reduced gradient `r = -Z'B(xcp - xk) - Z'g` for the free variables at
    /// the Cauchy point: `cmprlb`.
    fn cmprlb(&mut self, x: &[f64], g: &[f64]) {
        let (n, m, col, theta) = (self.n, self.m, self.col, self.theta);
        if !self.cnstnd && col > 0 {
            for i in 0..n {
                self.r[i] = -g[i];
            }
            return;
        }
        for i in 0..self.nfree {
            let k = self.index[i];
            self.r[i] = -theta * (self.z[k] - x[k]) - g[k];
        }
        if bmv(m, &self.sy, &self.wt, col, &self.wa_c, &mut self.wa_p) != 0 {
            self.info = -8;
            return;
        }
        let mut pointr = self.head;
        for j in 0..col {
            let a1 = self.wa_p[j];
            let a2 = theta * self.wa_p[col + j];
            for i in 0..self.nfree {
                let k = self.index[i];
                self.r[i] = self.r[i] + self.wy[k + n * pointr] * a1 + self.ws[k + n * pointr] * a2;
            }
            pointr = (pointr + 1) % m;
        }
    }

    /// Forms the LEL^T factorization of the indefinite matrix K of the subspace
    /// minimization in `wn`, from the inner products kept in `snd` (`wn1`): `formk`.
    #[allow(clippy::too_many_lines)] // one function in the C code
    fn formk(&mut self) {
        let (n, m, col, head, theta) = (self.n, self.m, self.col, self.head, self.theta);
        let (nsub, nenter, ileave) = (self.nfree, self.nenter, self.ileave);
        let m2 = 2 * m;
        let upcl = if self.updatd { col - 1 } else { col };
        if self.updatd {
            if self.iupdat > m {
                // Shift the old part of wn1.
                for jy in 0..m - 1 {
                    let js = m + jy;
                    let count = m - (jy + 1);
                    let from = (jy + 1) + m2 * (jy + 1);
                    self.snd.copy_within(from..from + count, jy + m2 * jy);
                    let from = (js + 1) + m2 * (js + 1);
                    self.snd.copy_within(from..from + count, js + m2 * js);
                    let from = (m + 1) + m2 * (jy + 1);
                    self.snd.copy_within(from..from + (m - 1), m + m2 * jy);
                }
            }
            // The new row of blocks (1,1), (2,1) and (2,2).
            let iy = col - 1;
            let is = m + col - 1;
            let mut ipntr = head + col - 1;
            if ipntr >= m {
                ipntr -= m;
            }
            let mut jpntr = head;
            for jy in 0..col {
                let js = m + jy;
                let mut temp1 = 0.0;
                let mut temp2 = 0.0;
                let mut temp3 = 0.0;
                for &k1 in &self.index[..nsub] {
                    temp1 += self.wy[k1 + n * ipntr] * self.wy[k1 + n * jpntr];
                }
                for &k1 in &self.index[nsub..n] {
                    temp2 += self.ws[k1 + n * ipntr] * self.ws[k1 + n * jpntr];
                    temp3 += self.ws[k1 + n * ipntr] * self.wy[k1 + n * jpntr];
                }
                self.snd[iy + m2 * jy] = temp1;
                self.snd[is + m2 * js] = temp2;
                self.snd[is + m2 * jy] = temp3;
                jpntr = (jpntr + 1) % m;
            }
            // The new column in block (2,1).
            let jy = col - 1;
            let mut jpntr = head + col - 1;
            if jpntr >= m {
                jpntr -= m;
            }
            let mut ipntr = head;
            for i in 0..col {
                let is = m + i;
                let mut temp3 = 0.0;
                for &k1 in &self.index[..nsub] {
                    temp3 += self.ws[k1 + n * ipntr] * self.wy[k1 + n * jpntr];
                }
                ipntr = (ipntr + 1) % m;
                self.snd[is + m2 * jy] = temp3;
            }
        }

        // Modify the old parts in blocks (1,1) and (2,2) for the changed free set.
        let mut ipntr = head;
        for iy in 0..upcl {
            let is = m + iy;
            let mut jpntr = head;
            for jy in 0..=iy {
                let js = m + jy;
                let mut temp1 = 0.0;
                let mut temp2 = 0.0;
                let mut temp3 = 0.0;
                let mut temp4 = 0.0;
                for &k1 in &self.indx2[..nenter] {
                    temp1 += self.wy[k1 + n * ipntr] * self.wy[k1 + n * jpntr];
                    temp2 += self.ws[k1 + n * ipntr] * self.ws[k1 + n * jpntr];
                }
                for &k1 in &self.indx2[ileave..n] {
                    temp3 += self.wy[k1 + n * ipntr] * self.wy[k1 + n * jpntr];
                    temp4 += self.ws[k1 + n * ipntr] * self.ws[k1 + n * jpntr];
                }
                self.snd[iy + m2 * jy] = self.snd[iy + m2 * jy] + temp1 - temp3;
                self.snd[is + m2 * js] = self.snd[is + m2 * js] - temp2 + temp4;
                jpntr = (jpntr + 1) % m;
            }
            ipntr = (ipntr + 1) % m;
        }
        // Modify the old parts in block (2,1).
        let mut ipntr = head;
        for is in m..m + upcl {
            let mut jpntr = head;
            for jy in 0..upcl {
                let mut temp1 = 0.0;
                let mut temp3 = 0.0;
                for &k1 in &self.indx2[..nenter] {
                    temp1 += self.ws[k1 + n * ipntr] * self.wy[k1 + n * jpntr];
                }
                for &k1 in &self.indx2[ileave..n] {
                    temp3 += self.ws[k1 + n * ipntr] * self.wy[k1 + n * jpntr];
                }
                if is <= jy + m {
                    self.snd[is + m2 * jy] = self.snd[is + m2 * jy] + temp1 - temp3;
                } else {
                    self.snd[is + m2 * jy] = self.snd[is + m2 * jy] - temp1 + temp3;
                }
                jpntr = (jpntr + 1) % m;
            }
            ipntr = (ipntr + 1) % m;
        }

        // The upper triangle of wn.
        for iy in 0..col {
            let is = col + iy;
            let is1 = m + iy;
            for jy in 0..=iy {
                let js = col + jy;
                let js1 = m + jy;
                self.wn[jy + m2 * iy] = self.snd[iy + m2 * jy] / theta;
                self.wn[js + m2 * is] = self.snd[is1 + m2 * js1] * theta;
            }
            for jy in 0..iy {
                self.wn[jy + m2 * is] = -self.snd[is1 + m2 * jy];
            }
            for jy in iy..col {
                self.wn[jy + m2 * is] = self.snd[is1 + m2 * jy];
            }
            self.wn[iy + m2 * iy] += self.sy[iy + m * iy];
        }

        // Factor block (1,1), solve for block (1,2), form and factor block (2,2).
        if dpotrf_upper(col, &mut self.wn, m2) != 0 {
            self.info = -1;
            return;
        }
        let col2 = 2 * col;
        let (factor, sides) = self.wn.split_at_mut(m2 * col);
        // The C code does not look at the info of this call.
        if col == 1 {
            dtrtrs_upper(true, col, factor, m2, sides);
        } else {
            dtrtrs_upper_transposed(col, col, factor, m2, sides, m2);
        }
        for is in col..col2 {
            for js in is..col2 {
                let product = ddot(
                    &self.wn[m2 * is..m2 * is + col],
                    &self.wn[m2 * js..m2 * js + col],
                );
                self.wn[is + m2 * js] += product;
            }
        }
        if dpotrf_upper(col, &mut self.wn[col + m2 * col..], m2) != 0 {
            self.info = -2;
        }
    }

    /// Forms the upper half of `T = theta * S'S + L D^-1 L'` in `wt` and factors it:
    /// `formt`.
    fn formt(&mut self) {
        let (m, col, theta) = (self.m, self.col, self.theta);
        for j in 0..col {
            self.wt[m * j] = theta * self.ss[m * j];
        }
        for i in 1..col {
            for j in i..col {
                let mut ddum = 0.0;
                for k in 0..i {
                    ddum += (self.sy[i + m * k] * self.sy[j + m * k]) / self.sy[k + m * k];
                }
                self.wt[i + m * j] = ddum + theta * self.ss[i + m * j];
            }
        }
        if dpotrf_upper(col, &mut self.wt, m) != 0 {
            self.info = -3;
        }
    }

    /// Counts the variables that enter and leave the free set and lists the free ones in
    /// `index`: `freev`. Returns whether the matrix K has to be formed again (`wrk`).
    fn freev(&mut self) -> bool {
        let n = self.n;
        self.nenter = 0;
        self.ileave = n;
        if self.iter > 0 && self.cnstnd {
            // Count the entering and leaving variables.
            for i in 0..self.nfree {
                let k = self.index[i];
                if self.iwhere[k] > 0 {
                    self.ileave -= 1;
                    self.indx2[self.ileave] = k;
                }
            }
            for i in self.nfree..n {
                let k = self.index[i];
                if self.iwhere[k] <= 0 {
                    self.indx2[self.nenter] = k;
                    self.nenter += 1;
                }
            }
        }
        let wrk = self.ileave < n || self.nenter > 0 || self.updatd;
        // The index set of the free and the active variables at the Cauchy point.
        self.nfree = 0;
        let mut iact = n;
        for i in 0..n {
            if self.iwhere[i] <= 0 {
                self.index[self.nfree] = i;
                self.nfree += 1;
            } else {
                iact -= 1;
                self.index[iact] = i;
            }
        }
        wrk
    }

    /// Does one step of the line search along `d` and writes the next trial point into
    /// `x`: `lnsrlb`.
    fn lnsrlb(&mut self, x: &mut [f64], f: f64, g: &[f64]) {
        let n = self.n;
        if self.task_msg != Message::FgLnsrch {
            // A new line search.
            self.dnorm = dnrm2(&self.d);
            self.dtd = self.dnorm * self.dnorm;
            // The largest step.
            self.stpmx = 1.0e10;
            if self.cnstnd {
                if self.iter == 0 {
                    self.stpmx = 1.0;
                } else {
                    for i in 0..n {
                        let a1 = self.d[i];
                        if self.nbd[i] != BoundKind::Free {
                            if a1 < 0.0 && self.nbd[i] <= BoundKind::Both {
                                let a2 = self.l[i] - x[i];
                                if a2 >= 0.0 {
                                    self.stpmx = 0.0;
                                } else if a1 * self.stpmx < a2 {
                                    self.stpmx = a2 / a1;
                                }
                            } else if a1 > 0.0 && self.nbd[i] >= BoundKind::Both {
                                let a2 = self.u[i] - x[i];
                                if a2 <= 0.0 {
                                    self.stpmx = 0.0;
                                } else if a1 * self.stpmx > a2 {
                                    self.stpmx = a2 / a1;
                                }
                            }
                        }
                    }
                }
            }
            self.stp = if self.iter == 0 && !self.boxed {
                fmin(1.0 / self.dnorm, self.stpmx)
            } else {
                1.0
            };
            self.t.copy_from_slice(x);
            self.r.copy_from_slice(g);
            self.fold = f;
            self.ifun = 0;
            self.iback = 0;
            self.ln_task = Task::Start;
        }
        self.gd = ddot(g, &self.d);
        if self.ifun == 0 {
            self.gdold = self.gd;
            if self.gd >= 0.0 {
                // The direction does not descend.
                self.info = -4;
                return;
            }
        }
        dcsrch(
            f,
            self.gd,
            &mut self.stp,
            1e-3,
            0.9,
            0.1,
            0.0,
            self.stpmx,
            &mut self.ln_task,
            &mut self.search,
        );
        if self.ln_task != Task::Convergence && self.ln_task != Task::Warning {
            self.task = Task::Fg;
            self.task_msg = Message::FgLnsrch;
            self.ifun += 1;
            self.nfgv += 1;
            self.iback = self.ifun - 1;
            #[allow(clippy::float_cmp)]
            if self.stp == 1.0 {
                x.copy_from_slice(&self.z);
            } else {
                for i in 0..n {
                    x[i] = self.stp * self.d[i] + self.t[i];
                    // Keep the point inside the bounds whatever the rounding.
                    if self.nbd[i].has_lower() {
                        x[i] = fmax(x[i], self.l[i]);
                    }
                    if self.nbd[i].has_upper() {
                        x[i] = fmin(self.u[i], x[i]);
                    }
                }
            }
        } else {
            self.task = Task::NewX;
            self.task_msg = Message::None;
        }
    }

    /// Stores the new correction pair and updates `S'Y` and `S'S`: `matupd`.
    fn matupd(&mut self, rr: f64, dr: f64) {
        let (n, m) = (self.n, self.m);
        // Where the new columns go.
        if self.iupdat <= m {
            self.col = self.iupdat;
            self.itail = (self.head + self.iupdat - 1) % m;
        } else {
            self.itail = (self.itail + 1) % m;
            self.head = (self.head + 1) % m;
        }
        let col = self.col;
        self.ws[self.itail * n..(self.itail + 1) * n].copy_from_slice(&self.d);
        self.wy[self.itail * n..(self.itail + 1) * n].copy_from_slice(&self.r);
        self.theta = rr / dr;
        if self.iupdat > m {
            // Move the old information.
            for j in 1..col {
                self.ss.copy_within(1 + m * j..1 + m * j + j, m * (j - 1));
                self.sy
                    .copy_within(j + m * j..j + m * j + (col - j), (j - 1) + m * (j - 1));
            }
        }
        // The new row of S'Y and the new column of S'S.
        let mut pointr = self.head;
        for j in 0..col - 1 {
            self.sy[col - 1 + m * j] = ddot(&self.d, &self.wy[pointr * n..(pointr + 1) * n]);
            self.ss[j + m * (col - 1)] = ddot(&self.ws[pointr * n..(pointr + 1) * n], &self.d);
            pointr = (pointr + 1) % m;
        }
        #[allow(clippy::float_cmp)]
        let last = if self.stp == 1.0 {
            self.dtd
        } else {
            self.stp * self.stp * self.dtd
        };
        self.ss[(col - 1) + m * (col - 1)] = last;
        self.sy[(col - 1) + m * (col - 1)] = dr;
    }

    /// Returns the infinity norm of the projected gradient: `projgr`. The first NaN of
    /// the gradient is returned as it is.
    fn projgr(&self, x: &[f64], g: &[f64]) -> f64 {
        let mut sbgnrm = 0.0;
        for i in 0..self.n {
            let mut gi = g[i];
            if gi.is_nan() {
                return gi;
            }
            if self.nbd[i] != BoundKind::Free {
                if gi < 0.0 {
                    if self.nbd[i] >= BoundKind::Both {
                        gi = fmax(x[i] - self.u[i], gi);
                    }
                } else if self.nbd[i] <= BoundKind::Both {
                    gi = fmin(x[i] - self.l[i], gi);
                }
            }
            sbgnrm = fmax(gi.abs(), sbgnrm);
        }
        sbgnrm
    }

    /// Minimizes the quadratic model over the free variables from the Cauchy point `z`,
    /// with a projection onto the bounds: `subsm`. The reduced gradient `r` becomes the
    /// direction, `z` the minimizer.
    #[allow(clippy::too_many_lines)] // one function in the C code
    fn subsm(&mut self, xx: &[f64], gg: &[f64]) {
        let (n, m, col, head, theta, nsub) =
            (self.n, self.m, self.col, self.head, self.theta, self.nfree);
        if nsub == 0 {
            return;
        }
        // wv = W'Zd.
        let mut pointr = head;
        for i in 0..col {
            let mut temp1 = 0.0;
            let mut temp2 = 0.0;
            for j in 0..nsub {
                let k = self.index[j];
                temp1 += self.wy[k + n * pointr] * self.r[j];
                temp2 += self.ws[k + n * pointr] * self.r[j];
            }
            self.wa_p[i] = temp1;
            self.wa_p[col + i] = theta * temp2;
            pointr = (pointr + 1) % m;
        }
        // wv := K^-1 wv.
        let m2 = 2 * m;
        let col2 = 2 * col;
        self.info = info_of(dtrtrs_upper(true, col2, &self.wn, m2, &mut self.wa_p));
        if self.info != 0 {
            return;
        }
        for value in &mut self.wa_p[..col] {
            *value = -*value;
        }
        self.info = info_of(dtrtrs_upper(false, col2, &self.wn, m2, &mut self.wa_p));
        if self.info != 0 {
            return;
        }
        // d = (1/theta) d + (1/theta^2) Z'W wv.
        let mut pointr = head;
        for jy in 0..col {
            let js = col + jy;
            for i in 0..nsub {
                let k = self.index[i];
                self.r[i] = self.r[i]
                    + (self.wy[k + n * pointr] * self.wa_p[jy] / theta)
                    + (self.ws[k + n * pointr] * self.wa_p[js]);
            }
            pointr = (pointr + 1) % m;
        }
        dscal(1.0 / theta, &mut self.r[..nsub]);

        // Try the projection of the subspace minimizer.
        self.iword = 0;
        self.xp.copy_from_slice(&self.z);
        for i in 0..nsub {
            let k = self.index[i];
            let dk = self.r[i];
            let xk = self.z[k];
            match self.nbd[k] {
                BoundKind::Free => self.z[k] = xk + dk,
                BoundKind::Lower => {
                    self.z[k] = fmax(xk + dk, self.l[k]);
                    if self.z[k] == self.l[k] {
                        self.iword = 1;
                    }
                }
                BoundKind::Both => {
                    let xk = fmax(xk + dk, self.l[k]);
                    self.z[k] = fmin(xk, self.u[k]);
                    if self.z[k] == self.l[k] || self.z[k] == self.u[k] {
                        self.iword = 1;
                    }
                }
                BoundKind::Upper => {
                    self.z[k] = fmin(xk + dk, self.u[k]);
                    if self.z[k] == self.u[k] {
                        self.iword = 1;
                    }
                }
            }
        }
        if self.iword == 0 {
            return;
        }
        // Check the sign of the directional derivative.
        let mut dd_p = 0.0;
        for i in 0..n {
            dd_p += (self.z[i] - xx[i]) * gg[i];
        }
        if dd_p > 0.0 {
            self.z.copy_from_slice(&self.xp);
        } else {
            return;
        }
        // Otherwise a line search back to the bounds.
        let mut alpha = 1.0;
        let mut temp1 = 1.0;
        let mut ibd = 0;
        for i in 0..nsub {
            let k = self.index[i];
            let dk = self.r[i];
            if self.nbd[k] != BoundKind::Free {
                if dk < 0.0 && self.nbd[k] <= BoundKind::Both {
                    let temp2 = self.l[k] - self.z[k];
                    if temp2 >= 0.0 {
                        temp1 = 0.0;
                    } else if dk * alpha < temp2 {
                        temp1 = temp2 / dk;
                    }
                } else if dk > 0.0 && self.nbd[k] >= BoundKind::Both {
                    let temp2 = self.u[k] - self.z[k];
                    if temp2 <= 0.0 {
                        temp1 = 0.0;
                    } else if dk * alpha > temp2 {
                        temp1 = temp2 / dk;
                    }
                }
                if temp1 < alpha {
                    alpha = temp1;
                    ibd = i;
                }
            }
        }
        if alpha < 1.0 {
            let dk = self.r[ibd];
            let k = self.index[ibd];
            if dk > 0.0 {
                self.z[k] = self.u[k];
                self.r[ibd] = 0.0;
            } else if dk < 0.0 {
                self.z[k] = self.l[k];
                self.r[ibd] = 0.0;
            }
        }
        for i in 0..nsub {
            let k = self.index[i];
            self.z[k] += alpha * self.r[i];
        }
    }
}

/// Returns the `info` of a LAPACK call as the C code holds it.
fn info_of(info: usize) -> i32 {
    i32::try_from(info).expect("info is at most the number of rows")
}

/// Computes the product of the 2m x 2m middle matrix of the compact L-BFGS formula with a
/// vector `v` into `p`: `bmv`. Returns `info` of the triangular solves.
fn bmv(m: usize, sy: &[f64], wt: &[f64], col: usize, v: &[f64], p: &mut [f64]) -> i32 {
    if col == 0 {
        return 0;
    }
    // Part 1: solve [ D^(1/2) 0; -L D^(-1/2) J ] [p1; p2] = [v1; v2].
    p[col] = v[col];
    for i in 1..col {
        let i2 = col + i;
        let mut ssum = 0.0;
        for k in 0..i {
            ssum += sy[i + m * k] * v[k] / sy[k + m * k];
        }
        p[i2] = v[i2] + ssum;
    }
    let info = info_of(dtrtrs_upper(true, col, wt, m, &mut p[col..2 * col]));
    if info != 0 {
        return info;
    }
    for i in 0..col {
        p[i] = v[i] / sy[i + m * i].sqrt();
    }
    // Part 2: solve [ -D^(1/2) D^(-1/2) L'; 0 J' ] [p1; p2] = [p1; p2].
    let info = info_of(dtrtrs_upper(false, col, wt, m, &mut p[col..2 * col]));
    if info != 0 {
        return info;
    }
    for i in 0..col {
        p[i] = -p[i] / sy[i + m * i].sqrt();
    }
    for i in 0..col {
        let mut ssum = 0.0;
        for k in i + 1..col {
            ssum += sy[k + m * i] * p[col + k] / sy[i + m * i];
        }
        p[i] += ssum;
    }
    0
}

/// Sorts out the least element of `t[0..=n]` and puts it at `t[n]`, with a heap; `iorder`
/// moves along: `hpsolb`. With `iheap == 0` the heap is built first.
fn hpsolb(n: usize, t: &mut [f64], iorder: &mut [usize], iheap: usize) {
    if iheap == 0 {
        // Rearrange the elements t[0] to t[n] to form a heap.
        for k in 2..=n + 1 {
            let ddum = t[k - 1];
            let indxin = iorder[k - 1];
            // Add ddum to the heap.
            let mut i = k;
            while i > 1 {
                let j = i / 2;
                if ddum < t[j - 1] {
                    t[i - 1] = t[j - 1];
                    iorder[i - 1] = iorder[j - 1];
                    i = j;
                } else {
                    break;
                }
            }
            t[i - 1] = ddum;
            iorder[i - 1] = indxin;
        }
    }
    // Assign to "out" the least member of the heap, rebuild the heap of the others and
    // put "out" at the end.
    if n > 0 {
        let mut i = 1;
        let out = t[0];
        let indxout = iorder[0];
        let ddum = t[n];
        let indxin = iorder[n];
        loop {
            let mut j = i + i;
            if j > n {
                break;
            }
            if t[j] < t[j - 1] {
                j += 1;
            }
            if t[j - 1] < ddum {
                t[i - 1] = t[j - 1];
                iorder[i - 1] = iorder[j - 1];
                i = j;
            } else {
                break;
            }
        }
        t[i - 1] = ddum;
        iorder[i - 1] = indxin;
        t[n] = out;
        iorder[n] = indxout;
    }
}

/// Finds a step that satisfies the sufficient decrease and the curvature condition, by
/// reverse communication: `dcsrch` of Moré and Thuente.
///
/// A start with wrong input sets the task to `Error` and leaves the saved state as it is;
/// `lnsrlb` then goes on as if a trial step was asked, and the state of the line search
/// before decides the steps after. With finite values the start is wrong where the first
/// step of 1 lies above `stpmax`: the subspace step ended a rounding error outside a bound,
/// and the trial point is that step. Through scipy's driver ([`crate::minimize`]) the
/// finite-difference gradient raises "`x0` violates bound constraints." at that point,
/// before the old state is read (golden call "step that ends outside a bound" of
/// `minimize_lbfgsb`). A caller of [`Lbfgsb::setulb`] that answers there gets the steps of
/// the old state: with finite answers (call "line search reset, finite answers" of
/// `setulb_script`) or after a signalling NaN bound (call "line search with wrong input").
#[allow(clippy::too_many_arguments)] // the parameters of the C function
fn dcsrch(
    f: f64,
    g: f64,
    stp: &mut f64,
    ftol: f64,
    gtol: f64,
    xtol: f64,
    stpmin: f64,
    stpmax: f64,
    task: &mut Task,
    state: &mut LineSearch,
) {
    const XTRAPL: f64 = 1.1;
    const XTRAPU: f64 = 4.0;
    if *task == Task::Start {
        // Check the input.
        if *stp < stpmin
            || *stp > stpmax
            || g >= 0.0
            || ftol < 0.0
            || gtol < 0.0
            || xtol < 0.0
            || stpmin < 0.0
            || stpmax < stpmin
        {
            *task = Task::Error;
            return;
        }
        state.brackt = false;
        state.stage = 1;
        state.finit = f;
        state.ginit = g;
        state.gtest = ftol * state.ginit;
        state.width = stpmax - stpmin;
        state.width1 = state.width / 0.5;
        // stx is the best step, sty the other end point of the interval of uncertainty.
        state.stx = 0.0;
        state.fx = state.finit;
        state.gx = state.ginit;
        state.sty = 0.0;
        state.fy = state.finit;
        state.gy = state.ginit;
        state.stmin = 0.0;
        state.stmax = *stp + XTRAPU * *stp;
        *task = Task::Fg;
        return;
    }
    // If psi(stp) <= 0 and f'(stp) >= 0 for some step, the algorithm enters stage 2.
    let ftest = state.finit + *stp * state.gtest;
    if state.stage == 1 && f <= ftest && g >= 0.0 {
        state.stage = 2;
    }
    // Warnings.
    if state.brackt && (*stp <= state.stmin || *stp >= state.stmax) {
        *task = Task::Warning;
    }
    if state.brackt && (state.stmax - state.stmin) <= xtol * state.stmax {
        *task = Task::Warning;
    }
    #[allow(clippy::float_cmp)]
    if *stp == stpmax && f <= ftest && g <= state.gtest {
        *task = Task::Warning;
    }
    #[allow(clippy::float_cmp)]
    if *stp == stpmin && (f > ftest || g >= state.gtest) {
        *task = Task::Warning;
    }
    // Convergence.
    if f <= ftest && g.abs() <= gtol * (-state.ginit) {
        *task = Task::Convergence;
    }
    if *task == Task::Warning || *task == Task::Convergence {
        return;
    }
    // A modified function is used to predict the step during the first stage if a lower
    // function value has been obtained but the decrease is not sufficient.
    if state.stage == 1 && f <= state.fx && f > ftest {
        let fm = f - *stp * state.gtest;
        let mut fxm = state.fx - state.stx * state.gtest;
        let mut fym = state.fy - state.sty * state.gtest;
        let gm = g - state.gtest;
        let mut gxm = state.gx - state.gtest;
        let mut gym = state.gy - state.gtest;
        dcstep(
            &mut state.stx,
            &mut fxm,
            &mut gxm,
            &mut state.sty,
            &mut fym,
            &mut gym,
            stp,
            fm,
            gm,
            &mut state.brackt,
            state.stmin,
            state.stmax,
        );
        state.fx = fxm + state.stx * state.gtest;
        state.fy = fym + state.sty * state.gtest;
        state.gx = gxm + state.gtest;
        state.gy = gym + state.gtest;
    } else {
        dcstep(
            &mut state.stx,
            &mut state.fx,
            &mut state.gx,
            &mut state.sty,
            &mut state.fy,
            &mut state.gy,
            stp,
            f,
            g,
            &mut state.brackt,
            state.stmin,
            state.stmax,
        );
    }
    // Decide if a bisection step is needed.
    if state.brackt {
        if (state.sty - state.stx).abs() >= 0.66 * state.width1 {
            *stp = state.stx + 0.5 * (state.sty - state.stx);
        }
        state.width1 = state.width;
        state.width = (state.sty - state.stx).abs();
    }
    // The minimum and maximum steps allowed for stp.
    if state.brackt {
        state.stmin = fmin(state.sty, state.stx);
        state.stmax = fmax(state.sty, state.stx);
    } else {
        state.stmin = *stp + XTRAPL * (*stp - state.stx);
        state.stmax = *stp + XTRAPU * (*stp - state.stx);
    }
    // Force the step to be within the bounds stpmax and stpmin.
    *stp = fmax(*stp, stpmin);
    *stp = fmin(*stp, stpmax);
    // If further progress is not possible, let stp be the best point obtained.
    if (state.brackt && (*stp <= state.stmin || *stp >= state.stmax))
        || (state.brackt && (state.stmax - state.stmin <= xtol * state.stmax))
    {
        *stp = state.stx;
    }
    *task = Task::Fg;
}

/// Computes a safeguarded step for the line search and updates the interval that holds a
/// step satisfying the conditions: `dcstep`.
#[allow(clippy::too_many_arguments)] // the parameters of the C function
fn dcstep(
    stx: &mut f64,
    fx: &mut f64,
    dx: &mut f64,
    sty: &mut f64,
    fy: &mut f64,
    dy: &mut f64,
    stp: &mut f64,
    fp: f64,
    dp: f64,
    brackt: &mut bool,
    stpmin: f64,
    stpmax: f64,
) {
    let sgnd = dp * (*dx / dx.abs());
    let stpf;
    if fp > *fx {
        // Case 1: a higher function value. The minimum is bracketed.
        let theta = 3.0 * (*fx - fp) / (*stp - *stx) + *dx + dp;
        let s = fmax(fmax(dx.abs(), dp.abs()), theta.abs());
        let mut gamma = s * ((theta / s) * (theta / s) - (*dx / s) * (dp / s)).sqrt();
        if *stp < *stx {
            gamma = -gamma;
        }
        let p = (gamma - *dx) + theta;
        let q = ((gamma - *dx) + gamma) + dp;
        let r = p / q;
        let stpc = *stx + r * (*stp - *stx);
        let stpq = *stx + ((*dx / ((*fx - fp) / (*stp - *stx) + *dx)) / 2.0) * (*stp - *stx);
        stpf = if (stpc - *stx).abs() < (stpq - *stx).abs() {
            stpc
        } else {
            stpc + (stpq - stpc) / 2.0
        };
        *brackt = true;
    } else if sgnd < 0.0 {
        // Case 2: a lower function value and derivatives of opposite sign.
        let theta = 3.0 * (*fx - fp) / (*stp - *stx) + *dx + dp;
        let s = fmax(fmax(dx.abs(), dp.abs()), theta.abs());
        let mut gamma = s * ((theta / s) * (theta / s) - (*dx / s) * (dp / s)).sqrt();
        if *stp > *stx {
            gamma = -gamma;
        }
        let p = (gamma - dp) + theta;
        let q = ((gamma - dp) + gamma) + *dx;
        let r = p / q;
        let stpc = *stp + r * (*stx - *stp);
        let stpq = *stp + (dp / (dp - *dx)) * (*stx - *stp);
        stpf = if (stpc - *stp).abs() > (stpq - *stp).abs() {
            stpc
        } else {
            stpq
        };
        *brackt = true;
    } else if dp.abs() < dx.abs() {
        // Case 3: a lower function value, derivatives of the same sign, and the magnitude
        // of the derivative decreases.
        let theta = 3.0 * (*fx - fp) / (*stp - *stx) + *dx + dp;
        let s = fmax(fmax(dx.abs(), dp.abs()), theta.abs());
        let mut gamma = s * fmax((theta / s) * (theta / s) - (*dx / s) * (dp / s), 0.0).sqrt();
        if *stp > *stx {
            gamma = -gamma;
        }
        let p = (gamma - dp) + theta;
        let q = (gamma + (*dx - dp)) + gamma;
        let r = p / q;
        let stpc = if r < 0.0 && gamma != 0.0 {
            *stp + r * (*stx - *stp)
        } else if *stp > *stx {
            stpmax
        } else {
            stpmin
        };
        let stpq = *stp + (dp / (dp - *dx)) * (*stx - *stp);
        if *brackt {
            // A minimizer has been bracketed.
            let closer = if (stpc - *stp).abs() < (stpq - *stp).abs() {
                stpc
            } else {
                stpq
            };
            stpf = if *stp > *stx {
                fmin(closer, *stp + 0.66 * (*sty - *stp))
            } else {
                fmax(closer, *stp + 0.66 * (*sty - *stp))
            };
        } else {
            let farther = if (stpc - *stp).abs() > (stpq - *stp).abs() {
                stpc
            } else {
                stpq
            };
            stpf = fmax(stpmin, fmin(farther, stpmax));
        }
    } else if *brackt {
        // Case 4: a lower function value, derivatives of the same sign, and the magnitude
        // of the derivative does not decrease.
        let theta = 3.0 * (fp - *fy) / (*sty - *stp) + *dy + dp;
        let s = fmax(fmax(dy.abs(), dp.abs()), theta.abs());
        let mut gamma = s * ((theta / s) * (theta / s) - (*dy / s) * (dp / s)).sqrt();
        if *stp > *sty {
            gamma = -gamma;
        }
        let p = (gamma - dp) + theta;
        let q = ((gamma - dp) + gamma) + *dy;
        let r = p / q;
        stpf = *stp + r * (*sty - *stp);
    } else if *stp > *stx {
        stpf = stpmax;
    } else {
        stpf = stpmin;
    }
    // Update the interval which contains a minimizer.
    if fp > *fx {
        *sty = *stp;
        *fy = fp;
        *dy = dp;
    } else {
        if sgnd < 0.0 {
            *sty = *stx;
            *fy = *fx;
            *dy = *dx;
        }
        *stx = *stp;
        *fx = fp;
        *dx = dp;
    }
    *stp = stpf;
}
