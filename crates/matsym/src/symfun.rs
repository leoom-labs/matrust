//! Symbolic functions (symfun doc page): a body with named arguments, plus `sympref` storage.
//!
//! A symfun value travels as an ordinary `SymArray` whose storage is registered here: the
//! registry keeps a weak pointer to the body storage and the argument names, so every copy of
//! the value (assignment shares storage) stays a symfun while new results are plain sym.

use std::sync::{Arc, Mutex, Weak};

use crate::SymError;
use crate::array::SymArray;
use crate::eval::Context;
use crate::expr::Expr;
use crate::funcs::{Arg, Out};

/// `f(x, y) = body`.
#[derive(Clone, Debug, PartialEq)]
pub struct SymFun {
    pub args: Vec<Arc<str>>,
    pub body: SymArray,
}

type Entry = (Weak<[Expr]>, Arc<[Arc<str>]>);
static REGISTRY: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn is_name(t: &str) -> bool {
    let mut c = t.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic())
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

impl SymFun {
    /// Distinct variable names are required (symfun doc page).
    pub fn new(args: Vec<Arc<str>>, body: SymArray) -> Result<SymFun, SymError> {
        if args.is_empty() {
            return Err(invalid("A symbolic function needs at least one argument."));
        }
        for (k, a) in args.iter().enumerate() {
            if !is_name(a) {
                return Err(invalid(
                    "Symbolic function arguments must be symbolic variables.",
                ));
            }
            if args[..k].contains(a) {
                return Err(invalid("Symbolic function arguments must be unique."));
            }
        }
        Ok(SymFun { args, body })
    }

    /// The value form: fresh storage registered as this symfun.
    pub fn into_value(self) -> SymArray {
        let data: Arc<[Expr]> = Arc::from(self.body.data.to_vec());
        let mut reg = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        reg.retain(|(w, _)| w.strong_count() > 0);
        reg.push((Arc::downgrade(&data), Arc::from(self.args)));
        SymArray {
            dims: self.body.dims,
            data,
        }
    }

    /// The symfun a value stands for, `None` for a plain sym.
    pub fn of(s: &SymArray) -> Option<SymFun> {
        let reg = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        let p = Arc::as_ptr(&s.data);
        reg.iter()
            .find(|(w, _)| std::ptr::addr_eq(w.as_ptr(), p) && w.strong_count() > 0)
            .map(|(_, a)| SymFun {
                args: a.to_vec(),
                body: s.clone(),
            })
    }

    /// `f(a, b)`: the body with each argument replaced (scalar or array values).
    pub fn call(&self, values: &[Arg], ctx: &mut Context) -> Result<SymArray, SymError> {
        if values.len() != self.args.len() {
            return Err(invalid(&format!(
                "Symbolic function expected {} input arguments but received {}.",
                self.args.len(),
                values.len()
            )));
        }
        let olds: Vec<Arg> = self
            .args
            .iter()
            .map(|a| Arg::Sym(SymArray::scalar(Expr::sym(a))))
            .collect();
        let call = if values.len() == 1 {
            [
                Arg::Sym(self.body.clone()),
                olds[0].clone(),
                values[0].clone(),
            ]
        } else {
            [
                Arg::Sym(self.body.clone()),
                Arg::List(olds),
                Arg::List(values.to_vec()),
            ]
        };
        let r = crate::subs::subs(&call, ctx)?;
        // Fresh storage: the result is a plain sym even if nothing was replaced.
        Ok(SymArray {
            dims: r.dims.clone(),
            data: Arc::from(r.data.to_vec()),
        })
    }

    /// `argnames(f)`: a row of the argument variables.
    pub fn argnames(&self) -> SymArray {
        SymArray::row(self.args.iter().map(|a| Expr::sym(a)).collect())
    }

    /// `formula(f)`: the body as a plain sym.
    pub fn formula(&self) -> SymArray {
        SymArray {
            dims: self.body.dims.clone(),
            data: Arc::from(self.body.data.to_vec()),
        }
    }
}

/// Arguments of the result of `a op b` when either side is a symfun; both must agree.
pub fn common_args(
    a: Option<&SymFun>,
    b: Option<&SymFun>,
) -> Result<Option<Vec<Arc<str>>>, SymError> {
    match (a, b) {
        (Some(f), Some(g)) if f.args != g.args => {
            Err(invalid("Symbolic function arguments must be the same."))
        }
        (Some(f), _) => Ok(Some(f.args.clone())),
        (None, Some(g)) => Ok(Some(g.args.clone())),
        (None, None) => Ok(None),
    }
}

fn sym_arg(args: &[Arg], name: &str) -> Result<SymArray, SymError> {
    match args {
        [Arg::Sym(s)] => Ok(s.clone()),
        [_] => Err(invalid(&format!(
            "{name}: input must be a symbolic function."
        ))),
        _ => Err(invalid("Wrong number of input arguments.")),
    }
}

/// `argnames(f)` registry entry.
pub fn argnames_fn(args: &[Arg]) -> Result<Vec<Out>, SymError> {
    let s = sym_arg(args, "argnames")?;
    match SymFun::of(&s) {
        Some(f) => Ok(vec![Arg::Sym(f.argnames())]),
        None => Err(invalid("argnames: input must be a symbolic function.")),
    }
}

/// `formula(f)` registry entry; a plain sym is its own formula.
pub fn formula_fn(args: &[Arg]) -> Result<Vec<Out>, SymError> {
    let s = sym_arg(args, "formula")?;
    Ok(vec![Arg::Sym(match SymFun::of(&s) {
        Some(f) => f.formula(),
        None => s,
    })])
}

// ---- sympref

/// Symbolic preferences (sympref doc page). AbbreviateOutput and FloatingPointOutput are stored
/// but do not change printing yet; HeavisideAtOrigin is stored for heaviside; FourierParameters
/// is stored for fourier and ifourier.
#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub floating_point_output: bool,
    pub abbreviate_output: bool,
    pub heaviside_at_origin: Expr,
    pub fourier_parameters: [Expr; 2],
}

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs {
            floating_point_output: false,
            abbreviate_output: true,
            heaviside_at_origin: Expr::rational(1, 2),
            fourier_parameters: [Expr::int(1), Expr::int(-1)],
        }
    }
}

/// Preference names in `sympref()` order.
pub const PREF_NAMES: &[&str] = &[
    "FloatingPointOutput",
    "HeavisideAtOrigin",
    "AbbreviateOutput",
    "FourierParameters",
];

fn canonical(name: &str) -> Result<&'static str, SymError> {
    PREF_NAMES
        .iter()
        .find(|p| p.eq_ignore_ascii_case(name))
        .copied()
        .ok_or_else(|| invalid(&format!("Invalid preference '{name}'.")))
}

fn validate_fourier_params(value: &Arg, ctx: &Context) -> Result<[Expr; 2], SymError> {
    let arr = crate::funcs::to_sym(value, ctx)?;
    let is_vec2 = arr.dims.len() == 2 && arr.numel() == 2 && (arr.dims[0] == 1 || arr.dims[1] == 1);
    if !is_vec2 {
        return Err(invalid(
            "Value of preference 'FourierParameters' must be a 2-element vector [c, s].",
        ));
    }
    let c = arr.data[0].clone();
    let s = arr.data[1].clone();
    if c.is_nan() || c.inf_sign().is_some() || s.is_nan() || s.inf_sign().is_some() {
        return Err(invalid(
            "Value of preference 'FourierParameters' must have finite parameters [c, s].",
        ));
    }
    // Reject zero `c` (inverse transform divides by `c`).
    let c_is_zero = c.is_zero()
        || crate::assume::is_zero(&c, ctx) == Some(true)
        || crate::convert::to_complex(&c, &ctx.limits).is_ok_and(|(re, im)| re == 0.0 && im == 0.0);
    if c_is_zero {
        return Err(invalid("First Fourier parameter c must be nonzero."));
    }
    // Reject non-real concrete `s` (or provably non-real `s`).
    let s_concrete_nonreal = s.as_number().is_some_and(|n| !n.is_real())
        || (crate::array::is_constant_expr(&s) && crate::assume::is_real(&s, ctx) == Some(false))
        || crate::convert::to_complex(&s, &ctx.limits).is_ok_and(|(_, im)| im != 0.0);
    if s_concrete_nonreal || crate::assume::is_real(&s, ctx) == Some(false) {
        return Err(invalid(
            "Second Fourier parameter s must be a nonzero real value.",
        ));
    }
    // Reject zero `s`.
    let s_is_zero = s.is_zero()
        || crate::assume::is_zero(&s, ctx) == Some(true)
        || crate::convert::to_complex(&s, &ctx.limits).is_ok_and(|(re, im)| re == 0.0 && im == 0.0);
    if s_is_zero {
        return Err(invalid("Second Fourier parameter s must be nonzero."));
    }
    Ok([c, s])
}

impl Prefs {
    pub fn get(&self, name: &str) -> Result<Arg, SymError> {
        Ok(match canonical(name)? {
            "FloatingPointOutput" => Arg::logical(self.floating_point_output),
            "AbbreviateOutput" => Arg::logical(self.abbreviate_output),
            "FourierParameters" => Arg::Sym(SymArray::row(vec![
                self.fourier_parameters[0].clone(),
                self.fourier_parameters[1].clone(),
            ])),
            _ => Arg::Sym(SymArray::scalar(self.heaviside_at_origin.clone())),
        })
    }

    /// Sets one preference ('default' restores it) and returns the previous value.
    pub fn set(&mut self, name: &str, value: &Arg, ctx: &Context) -> Result<Arg, SymError> {
        let key = canonical(name)?;
        let old = self.get(key)?;
        let default = matches!(value, Arg::Text(t) if t.eq_ignore_ascii_case("default"));
        let d = Prefs::default();
        match key {
            "FloatingPointOutput" | "AbbreviateOutput" => {
                let b = if default {
                    if key == "AbbreviateOutput" {
                        d.abbreviate_output
                    } else {
                        d.floating_point_output
                    }
                } else {
                    match value {
                        Arg::Logical { data, .. } if data.len() == 1 => data[0],
                        Arg::Double { re, im: None, .. } if re.len() == 1 => re[0] != 0.0,
                        _ => {
                            return Err(invalid(&format!(
                                "Value of preference '{key}' must be true or false."
                            )));
                        }
                    }
                };
                if key == "AbbreviateOutput" {
                    self.abbreviate_output = b;
                } else {
                    self.floating_point_output = b;
                }
            }
            "FourierParameters" => {
                self.fourier_parameters = if default {
                    d.fourier_parameters
                } else {
                    validate_fourier_params(value, ctx)?
                };
            }
            _ => {
                self.heaviside_at_origin = if default {
                    d.heaviside_at_origin
                } else {
                    let s = crate::funcs::to_sym(value, ctx)?;
                    if !s.is_scalar() || !crate::array::is_constant_expr(&s.data[0]) {
                        return Err(invalid(
                            "Value of preference 'HeavisideAtOrigin' must be a scalar number.",
                        ));
                    }
                    s.data[0].clone()
                };
            }
        }
        Ok(old)
    }

    /// `sympref()` listing: (name, value) in doc order.
    pub fn entries(&self) -> Vec<(&'static str, Arg)> {
        PREF_NAMES
            .iter()
            .map(|n| (*n, self.get(n).unwrap_or(Arg::logical(false))))
            .collect()
    }
}
