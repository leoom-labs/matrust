//! Symbolic maths engine for MatRust: see docs/ref/symbolic-engine.md.
//! Pure Rust, no dependency on the interpreter; the glue lives in src/engine/sym*.rs.

use std::fmt;

pub mod array;
pub mod assume;
pub mod convert;
pub mod elem;
pub mod eval;
pub mod expr;
pub mod factor;
pub mod float;
pub mod funcs;
pub mod logic;
pub mod num;
pub mod parse;
pub mod poly;
pub mod print;
pub mod subs;

pub use array::SymArray;
pub use eval::{Context, eval_str, eval_str_value};
pub use funcs::{Arg, Out};

pub use expr::{
    Const, Expr, Func, LogicOp, Node, RelOp, add, add_all, div, mul, mul_all, neg, pow, sub,
    try_add, try_add_all, try_div, try_mul, try_mul_all, try_pow, try_sub,
};
pub use num::Number;
pub use print::{array_rows, to_matlab};

/// Hard bounds for symbolic work; exceeding one gives `Err(SymError)`, never a panic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Max nodes in one expression built by a fallible constructor.
    pub max_nodes: usize,
    /// Max |n| of an integer power evaluated on numbers.
    pub max_pow_exp: u64,
    /// Max bits of a big integer result.
    pub max_bits: usize,
    /// Max depth for recursive walkers (iterative walkers have no depth bound).
    pub max_depth: usize,
    /// Trial division bound when extracting perfect powers from radicals.
    pub trial_division_bound: u32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_nodes: 1_000_000,
            max_pow_exp: 100_000,
            max_bits: 1_000_000,
            max_depth: 128,
            trial_division_bound: 10_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SymError {
    ExponentTooLarge { limit: u64 },
    NumberTooLarge { limit_bits: usize },
    TooManyNodes { limit: usize },
    TooDeep { limit: usize },
    Cancelled,
    Invalid(String),
}

impl fmt::Display for SymError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SymError::ExponentTooLarge { limit } => {
                write!(f, "Exponent is too large. The maximum exponent is {limit}.")
            }
            SymError::NumberTooLarge { limit_bits } => {
                write!(
                    f,
                    "Result is too large. The maximum size of a number is {limit_bits} bits."
                )
            }
            SymError::TooManyNodes { limit } => {
                write!(
                    f,
                    "Expression is too large. The maximum size is {limit} nodes."
                )
            }
            SymError::TooDeep { limit } => {
                write!(
                    f,
                    "Expression is nested too deeply. The maximum depth is {limit}."
                )
            }
            SymError::Cancelled => write!(f, "Operation terminated by user."),
            SymError::Invalid(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for SymError {}

// c6 simplify, combine, rewrite
pub mod simplify;

// g2 array builtins on sym values
pub mod arrayfns;
pub mod pretty;
pub mod symfun;

// d1 diff and vector calculus
pub mod diff;

// g1 stage 2: MATLAB code (matlabFunction), equationsToMatrix
pub mod mcode;

// i1 int and vpaintegral
pub mod integrate;

// i2 int: rational functions, exp/log towers of height 1
pub mod integrate_rat;

// l1 limit
pub mod limit;

// t1 taylor, series, symsum, symprod
pub mod series;
pub mod sums;

// a1 square det, inv, mldivide, mrdivide
pub mod linsolve;

// r1 stage 3: quorem, partfrac, poles, root objects
pub mod ratfun;
pub mod rootof;

// s1 stage 3: solve (one equation), isolate, finverse
pub mod solve;

// a1 stage 3: rank, rref, null, colspace, orth, adjoint, charpoly, pinv, norm, cond, linsolve
pub mod linalg;

// s2 stage 3: solve for systems of equations, vpasolve
pub mod solve_sys;

// a2 stage 3: eig, lu, qr, chol, expm
pub mod eigen;

// o1 stage 3: dsolve, odeToVectorField
pub mod dsolve;

// t1 stage 4: heaviside, dirac, kroneckerDelta, rectangularPulse, triangularPulse, piecewise
pub mod piecewise;

// t2 stage 4: gamma family (gammaln, igamma, pochhammer, beta) + erf family (erf, erfc, erfi, erfinv, erfcinv, dawson)
pub mod specfn;

// t3 stage 4: laplace and ilaplace
pub mod laplace;
// t5 stage 4: ztrans, iztrans
pub mod ztrans;
// t4 stage 4: fourier, ifourier (and sympref FourierParameters)
pub mod fourier;

// p1 stage 5: latex, mathml, texlabel
pub mod markup;
