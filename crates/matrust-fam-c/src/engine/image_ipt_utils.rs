//! Image Processing Toolbox utilities, implemented from the public MathWorks function pages:
//! iptcheckconn, iptcheckmap, iptnum2ordinal, iptgetpref and iptsetpref.
//! References (SciPy connectivity structures, NumPy flips and dtype checks, English
//! ordinals): tool/refs/image/image_ipt_utils.py -> tests/fixtures/image/image_ipt_utils.json.
//! Settings live in a session-scoped store on the engine; no display function reads them yet.
use std::borrow::Cow;
use std::sync::Arc;

use super::image_basic as basic;
use super::{Engine, Execution, Value};
use crate::{Array, LogicalMatrix, Matrix, Result, StructArray};

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "iptcheckconn" | "iptcheckmap" | "iptnum2ordinal" | "iptgetpref" | "iptsetpref"
    )
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let value = match name {
        "iptcheckconn" => {
            check_conn(e, a)?;
            Value::Void
        }
        "iptcheckmap" => {
            check_map(e, a)?;
            Value::Void
        }
        "iptnum2ordinal" => {
            let [n] = a else {
                return Err("iptnum2ordinal: expected one input argument".into());
            };
            let digits = positive_integer(n)
                .ok_or("iptnum2ordinal: NUMBER must be a positive integer scalar")?;
            Value::Text(ordinal(&digits))
        }
        "iptgetpref" => get_pref(e, a)?,
        "iptsetpref" => {
            set_pref(e, a, out)?;
            Value::Void
        }
        _ => return Err(format!("{name}: not an image utility function")),
    };
    Ok(vec![value])
}

// ---- iptcheckconn / iptcheckmap ----------------------------------------------------------

/// Message context of the documented form: FUNC_NAME (upper case), VAR_NAME, ARG_POS.
struct Context {
    func: String,
    var: String,
    pos: String,
}

impl Context {
    fn lead(&self, what: &str) -> String {
        format!(
            "Function {} expected input number {}, {}, to be a valid {what}.",
            self.func, self.pos, self.var
        )
    }
}

fn context(e: &Engine, name: &str, a: &[Value]) -> Result<Context> {
    if a.len() != 4 {
        return Err(format!(
            "{name}: expected 4 input arguments ({name}(X, func_name, var_name, arg_pos))"
        ));
    }
    let text = |v: &Value, what: &str| {
        basic::text(e, v)
            .map(|s| clip(&s))
            .ok_or_else(|| format!("{name}: {what} must be a character vector or string scalar"))
    };
    let func = text(&a[1], "FUNC_NAME")?.to_uppercase();
    let var = text(&a[2], "VAR_NAME")?;
    let pos = positive_integer(&a[3])
        .ok_or_else(|| format!("{name}: ARG_POS must be a positive integer"))?;
    Ok(Context { func, var, pos })
}

const CONN_TYPE: &str = "A connectivity specifier must be a real, full numeric or logical array.";
const CONN_SCALAR: &str = "A scalar connectivity specifier must be 1, 4, 6, 8, 18, or 26.";
const CONN_SIZE: &str = "A nonscalar connectivity specifier must be 3-by-3-by- ... -by-3.";
const CONN_VALUES: &str = "A nonscalar connectivity specifier must contain only 0s and 1s.";
const CONN_CENTER: &str = "The central element of a connectivity specifier must be nonzero.";
const CONN_SYMMETRY: &str = "A connectivity specifier must be symmetric about its center.";

fn check_conn(e: &Engine, a: &[Value]) -> Result<()> {
    let cx = context(e, "iptcheckconn", a)?;
    match conn_problem(e, &a[0])? {
        None => Ok(()),
        Some(reason) => Err(format!("{} {reason}", cx.lead("connectivity specifier"))),
    }
}

/// Values of a real, full numeric or logical array; `None` for every other class.
fn reals<'a>(e: &Engine, v: &'a Value) -> Result<Option<Cow<'a, [f64]>>> {
    Ok(match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Some(Cow::Borrowed(m.data())),
        Value::Logical(l) | Value::Container(Array::Logical(l)) => {
            Some(Cow::Owned(l.data().iter().map(|&b| f64::from(b)).collect()))
        }
        Value::Container(Array::Typed(t)) => {
            e.check_cancel()?;
            Some(Cow::Owned(t.to_f64_vec()?))
        }
        _ => None,
    })
}

fn conn_problem(e: &Engine, v: &Value) -> Result<Option<&'static str>> {
    let numeric = matches!(
        v,
        Value::Matrix(_)
            | Value::Logical(_)
            | Value::Container(Array::Numeric(_) | Array::Logical(_) | Array::Typed(_))
    );
    if !numeric {
        return Ok(Some(CONN_TYPE));
    }
    let dims = v.dims();
    if dims.iter().all(|&d| d == 1) {
        let x = reals(e, v)?.map_or(f64::NAN, |x| x[0]);
        return Ok((![1., 4., 6., 8., 18., 26.].contains(&x)).then_some(CONN_SCALAR));
    }
    // Size first: only 3-by-...-by-3 arrays are read, so the scan is bounded by 3^ndims.
    if dims.iter().any(|&d| d != 3) {
        return Ok(Some(CONN_SIZE));
    }
    let Some(x) = reals(e, v)? else {
        return Ok(Some(CONN_TYPE));
    };
    for (i, chunk) in x.chunks(1 << 16).enumerate() {
        if i > 0 {
            e.check_cancel()?;
        }
        if chunk.iter().any(|&c| c != 0. && c != 1.) {
            return Ok(Some(CONN_VALUES));
        }
    }
    let n = x.len();
    if x[n / 2] == 0. {
        return Ok(Some(CONN_CENTER));
    }
    // Reversing the column-major index flips every dimension of a 3-by-...-by-3 array.
    for i in 0..n / 2 {
        if i % (1 << 16) == 0 {
            e.check_cancel()?;
        }
        if x[i] != x[n - 1 - i] {
            return Ok(Some(CONN_SYMMETRY));
        }
    }
    Ok(None)
}

fn check_map(e: &Engine, a: &[Value]) -> Result<()> {
    let cx = context(e, "iptcheckmap", a)?;
    let lead = cx.lead("colormap");
    let map = match &a[0] {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Some(m),
        _ => None,
    };
    let Some(map) = map.filter(|m| !m.is_empty() && m.dims().len() == 2 && m.cols() == 3) else {
        return Err(format!(
            "{lead} Valid colormaps must be nonempty, double, 2-D matrices with 3 columns."
        ));
    };
    // NaN is outside [0,1] as well.
    if map.data().iter().any(|x| !(0. ..=1.).contains(x)) {
        return Err(format!(
            "{lead} Valid colormaps cannot have values outside the range [0,1]."
        ));
    }
    Ok(())
}

// ---- iptnum2ordinal ------------------------------------------------------------------------

/// Exact decimal digits of a real numeric positive integer scalar.
fn positive_integer(v: &Value) -> Option<String> {
    let whole = |x: f64| (x.is_finite() && x >= 1. && x.fract() == 0.).then(|| format!("{x:.0}"));
    match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) if m.len() == 1 => {
            whole(m.data()[0])
        }
        Value::Container(Array::Typed(t)) if t.len() == 1 => {
            if t.is_integer() {
                let n = t.int(0);
                (n >= 1).then(|| n.to_string())
            } else {
                whole(t.real(0))
            }
        }
        _ => None,
    }
}

const ORDINAL_WORDS: [&str; 20] = [
    "first",
    "second",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
    "thirteenth",
    "fourteenth",
    "fifteenth",
    "sixteenth",
    "seventeenth",
    "eighteenth",
    "nineteenth",
    "twentieth",
];

/// Words up to twenty, then the numeral with st/nd/rd/th (11-13 in any hundred take th).
fn ordinal(digits: &str) -> String {
    if let Ok(n) = digits.parse::<usize>()
        && (1..=20).contains(&n)
    {
        return ORDINAL_WORDS[n - 1].into();
    }
    let b = digits.as_bytes();
    let last = b[b.len() - 1];
    let tens = if b.len() > 1 { b[b.len() - 2] } else { b'0' };
    let suffix = match (tens, last) {
        (b'1', _) => "th",
        (_, b'1') => "st",
        (_, b'2') => "nd",
        (_, b'3') => "rd",
        _ => "th",
    };
    format!("{digits}{suffix}")
}

// ---- iptgetpref / iptsetpref ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pref {
    Text(&'static str),
    Number(f64),
    Flag(bool),
}

#[derive(Clone, Copy)]
enum Rule {
    /// One of these words (case-insensitive).
    Choice(&'static [&'static str]),
    /// One of these words or a positive numeric scalar, in percent.
    Magnification(&'static [&'static str]),
    /// A logical scalar (numeric 0 or 1 is accepted and stored as logical).
    Flag,
}

struct Setting {
    name: &'static str,
    rule: Rule,
    default: Pref,
}

/// The documented settings, in the order of the iptgetpref page.
const SETTINGS: [Setting; 7] = [
    Setting {
        name: "ImshowAxesVisible",
        rule: Rule::Choice(&["on", "off"]),
        default: Pref::Text("off"),
    },
    Setting {
        name: "ImshowBorder",
        rule: Rule::Choice(&["loose", "tight"]),
        default: Pref::Text("loose"),
    },
    Setting {
        name: "ImshowInitialMagnification",
        rule: Rule::Magnification(&["fit"]),
        default: Pref::Number(100.),
    },
    Setting {
        name: "ImtoolInitialMagnification",
        rule: Rule::Magnification(&["adaptive", "fit"]),
        default: Pref::Text("adaptive"),
    },
    Setting {
        name: "ImtoolStartWithOverview",
        rule: Rule::Flag,
        default: Pref::Flag(false),
    },
    Setting {
        name: "VolumeViewerUseHardware",
        rule: Rule::Flag,
        default: Pref::Flag(true),
    },
    Setting {
        name: "UseIPPL",
        rule: Rule::Flag,
        default: Pref::Flag(true),
    },
];

/// Session-scoped Image Processing Toolbox settings (one store per engine).
#[derive(Clone, Debug)]
pub struct IptPrefs([Pref; SETTINGS.len()]);

impl Default for IptPrefs {
    fn default() -> Self {
        Self(std::array::from_fn(|i| SETTINGS[i].default))
    }
}

impl IptPrefs {
    pub(crate) fn imshow_border_tight(&self) -> bool {
        matches!(self.0[1], Pref::Text("tight"))
    }

    /// `None` means `'fit'`, `Some(percent)` is a positive percentage.
    pub(crate) fn imshow_initial_magnification(&self) -> Option<f64> {
        match self.0[2] {
            Pref::Number(x) => Some(x),
            _ => None,
        }
    }
}

pub fn imshow_border_tight(e: &Engine) -> bool {
    e.ext_ref::<IptPrefs>().imshow_border_tight()
}

pub fn imshow_initial_magnification(e: &Engine) -> Option<f64> {
    e.ext_ref::<IptPrefs>().imshow_initial_magnification()
}

fn pref_value(p: Pref) -> Value {
    match p {
        Pref::Text(s) => Value::Text(s.into()),
        Pref::Number(x) => Value::Matrix(Matrix::scalar(x)),
        Pref::Flag(b) => Value::Logical(LogicalMatrix::scalar(b)),
    }
}

/// Keep user text in messages short.
fn clip(s: &str) -> String {
    match s.char_indices().nth(64) {
        Some((at, _)) => format!("{}...", &s[..at]),
        None => s.into(),
    }
}

fn names(list: &[usize]) -> String {
    list.iter()
        .map(|&i| SETTINGS[i].name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Setting index; names are case-insensitive and may be abbreviated (unique prefix).
fn setting(e: &Engine, fname: &str, v: &Value) -> Result<usize> {
    let name = basic::text(e, v).ok_or_else(|| {
        format!("{fname}: setting name must be a character vector or string scalar")
    })?;
    if let Some(i) = SETTINGS
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case(&name))
    {
        return Ok(i);
    }
    let lower = name.to_ascii_lowercase();
    let hits: Vec<usize> = (0..SETTINGS.len())
        .filter(|&i| !lower.is_empty() && SETTINGS[i].name.to_ascii_lowercase().starts_with(&lower))
        .collect();
    match hits.as_slice() {
        [i] => Ok(*i),
        [] => Err(format!(
            "{fname}: unknown Image Processing Toolbox setting '{}'. Valid settings: {}",
            clip(&name),
            names(&(0..SETTINGS.len()).collect::<Vec<_>>())
        )),
        many => Err(format!(
            "{fname}: ambiguous setting name '{}' (matches {})",
            clip(&name),
            names(many)
        )),
    }
}

fn get_pref(e: &Engine, a: &[Value]) -> Result<Value> {
    match a {
        [] => {
            let mut slots = Vec::with_capacity(SETTINGS.len());
            for &p in &e.ext_ref::<IptPrefs>().0 {
                slots.push(Arc::new(pref_value(p).array(&e.cancel)?));
            }
            let fields = SETTINGS.iter().map(|s| s.name.to_owned()).collect();
            Ok(Value::Container(Array::Struct(StructArray::from_slots(
                1, 1, fields, slots, &e.cancel,
            )?)))
        }
        [n] => Ok(pref_value(
            e.ext_ref::<IptPrefs>().0[setting(e, "iptgetpref", n)?],
        )),
        _ => Err("iptgetpref: expected iptgetpref or iptgetpref(prefname)".into()),
    }
}

fn describe(rule: Rule) -> String {
    let quoted = |w: &[&str]| w.iter().map(|w| format!("'{w}'")).collect::<Vec<_>>();
    match rule {
        Rule::Choice(w) => quoted(w).join(" or "),
        Rule::Magnification(w) => {
            let mut parts = quoted(w);
            parts.push("a positive numeric scalar (percent)".into());
            let last = parts.pop().unwrap_or_default();
            format!("{} or {last}", parts.join(", "))
        }
        Rule::Flag => "true or false".into(),
    }
}

/// `[ {default} | other ]` as `set` lists property values, plus the numeric form.
fn allowed_line(i: usize) -> String {
    let s = &SETTINGS[i];
    let mark = |w: String, p: Pref| {
        if p == s.default {
            format!("{{{w}}}")
        } else {
            w
        }
    };
    let words = |w: &[&'static str]| -> Vec<String> {
        w.iter().map(|&w| mark(w.into(), Pref::Text(w))).collect()
    };
    match s.rule {
        Rule::Choice(w) => format!("{}: [ {} ]", s.name, words(w).join(" | ")),
        Rule::Magnification(w) => {
            let mut parts = words(w);
            if let Pref::Number(x) = s.default {
                parts.insert(0, format!("{{{x}}}"));
            }
            format!(
                "{}: [ {} ] or a positive numeric scalar (percent)",
                s.name,
                parts.join(" | ")
            )
        }
        Rule::Flag => format!(
            "{}: [ {} | {} ]",
            s.name,
            mark("true".into(), Pref::Flag(true)),
            mark("false".into(), Pref::Flag(false))
        ),
    }
}

/// Real numeric (not logical) scalar as a double.
fn numeric_scalar(v: &Value) -> Option<f64> {
    match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) if m.len() == 1 => Some(m.data()[0]),
        Value::Container(Array::Typed(t)) if t.len() == 1 => Some(t.real(0)),
        _ => None,
    }
}

fn parse_pref(e: &Engine, i: usize, v: &Value) -> Option<Pref> {
    let word = |w: &[&'static str]| {
        let t = basic::text(e, v)?;
        w.iter()
            .find(|w| w.eq_ignore_ascii_case(&t))
            .map(|&w| Pref::Text(w))
    };
    match SETTINGS[i].rule {
        Rule::Choice(w) => word(w),
        Rule::Magnification(w) => word(w).or_else(|| {
            numeric_scalar(v)
                .filter(|x| x.is_finite() && *x > 0.)
                .map(Pref::Number)
        }),
        Rule::Flag => match v {
            Value::Logical(l) | Value::Container(Array::Logical(l)) if l.len() == 1 => {
                Some(Pref::Flag(l.data()[0] != 0))
            }
            _ => match numeric_scalar(v) {
                Some(x) if x == 0. || x == 1. => Some(Pref::Flag(x == 1.)),
                _ => None,
            },
        },
    }
}

fn set_pref(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<()> {
    match a {
        [n] => {
            let i = setting(e, "iptsetpref", n)?;
            e.emit(out, allowed_line(i))
        }
        [n, v] => {
            let i = setting(e, "iptsetpref", n)?;
            let p = parse_pref(e, i, v).ok_or_else(|| {
                format!(
                    "iptsetpref: invalid value for setting '{}'; valid values are {}",
                    SETTINGS[i].name,
                    describe(SETTINGS[i].rule)
                )
            })?;
            e.ext_or_default::<IptPrefs>().0[i] = p;
            Ok(())
        }
        _ => Err(
            "iptsetpref: expected iptsetpref(prefname) or iptsetpref(prefname, prefvalue)".into(),
        ),
    }
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_ipt_utils` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_ipt_utils};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_ipt_utils::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        return image_ipt_utils::call(engine, name, &values, count, out).map(Some);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinal_suffixes_follow_the_last_two_digits() {
        for (n, want) in [
            ("1", "first"),
            ("20", "twentieth"),
            ("21", "21st"),
            ("111", "111th"),
            ("112", "112th"),
            ("113", "113th"),
            ("122", "122nd"),
            ("1001", "1001st"),
        ] {
            assert_eq!(ordinal(n), want);
        }
    }

    #[test]
    fn listing_marks_the_default() {
        assert_eq!(allowed_line(1), "ImshowBorder: [ {loose} | tight ]");
        assert_eq!(
            allowed_line(2),
            "ImshowInitialMagnification: [ {100} | fit ] or a positive numeric scalar (percent)"
        );
        assert_eq!(allowed_line(6), "UseIPPL: [ {true} | false ]");
    }
}
