//! Clean-room makecform/applycform. Behaviour: MathWorks reference text;
//! maths: CIE 1931/1960/1976, IEC sRGB and ICC.1 curve/LUT conventions.
//! Independent NumPy fixtures: tool/refs/image/image_cform.py.
use super::image_basic::Kind;
use super::image_color::xyz::{output_kind, reference_white};
use super::image_color::{
    BRADFORD, D65, SRGB, arity, bounded, encode, kind, lab_f, lab_inv, linearize, nums, pairs,
    store, text,
};
use super::{Engine, Execution, Value};
use crate::{Array, CellArray, FunctionHandle, NumericClass, Result, StructArray};
use nalgebra::{Const, LU, Matrix3, Vector3};
use std::sync::Arc;

const NAME: &str = "makecform";
const ICC_WHITE: [f64; 3] = [31595. / 32768., 1., 27030. / 32768.];
const MAX_MODEL: usize = 2 * 1024 * 1024;

pub fn handles(n: &str) -> bool {
    matches!(n, "makecform" | "applycform")
}
pub fn call(
    e: &mut Engine,
    n: &str,
    a: &[Value],
    count: usize,
    _: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{n}: too many output arguments"));
    }
    let value = if n == NAME { make(e, a)? } else { apply(e, a)? };
    e.check_cancel()?;
    Ok(vec![value])
}
fn field<'a>(a: &'a Array, n: &str) -> Result<&'a Array> {
    let Array::Struct(s) = a else {
        return Err(format!("{NAME}: expected scalar structure"));
    };
    if s.len() != 1 {
        return Err(format!("{NAME}: expected scalar structure"));
    }
    Ok(s.get(
        s.field_index(n)
            .ok_or_else(|| format!("{NAME}: missing field {n}"))?,
        0,
    )?
    .as_ref())
}
fn has(a: &Array, n: &str) -> bool {
    field(a, n).is_ok()
}
fn structure(e: &Engine, fields: Vec<(&str, Array)>) -> Result<Array> {
    let (names, slots) = fields
        .into_iter()
        .map(|(n, v)| (n.to_owned(), Arc::new(v)))
        .unzip();
    Ok(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?))
}
fn string(e: &Engine, s: &str) -> Result<Array> {
    Value::Text(s.into()).array(&e.cancel)
}
fn array_text(e: &Engine, a: &Array) -> Result<String> {
    text(e, NAME, &Value::Container(a.clone()))
}
fn numbers(e: &Engine, a: &Array) -> Result<Vec<f64>> {
    let len = a
        .dims()
        .iter()
        .try_fold(1usize, |v, &d| v.checked_mul(d))
        .ok_or("makecform: dimensions overflow")?;
    if len > MAX_MODEL {
        return Err("makecform: profile model exceeds 2097152 values".into());
    }
    bounded(e, NAME, len, 4)?;
    let v = nums(NAME, &Value::Container(a.clone()))?;
    for (i, x) in v.iter().enumerate() {
        if i % 4096 == 0 {
            e.check_cancel()?;
        }
        if !x.is_finite() {
            return Err("makecform: profile model must be finite".into());
        }
    }
    Ok(v)
}
fn triple(e: &Engine, a: &Array) -> Result<Vector3<f64>> {
    let v = numbers(e, a)?;
    if v.len() != 3 {
        return Err("makecform: expected three coordinates".into());
    }
    Ok(Vector3::from_row_slice(&v))
}
fn matrix(e: &Engine, a: &Array) -> Result<Matrix3<f64>> {
    if a.dims().as_ref() != [3, 3] {
        return Err("makecform: expected 3-by-3 matrix".into());
    }
    Ok(Matrix3::from_column_slice(&numbers(e, a)?))
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Space {
    Rgb,
    Cmyk,
    Gray,
    Xyz,
    Lab,
    Lch,
    Xyl,
    Uvl,
    Upvpl,
    Device(usize),
}
impl Space {
    fn channels(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::Cmyk => 4,
            Self::Device(n) => n,
            _ => 3,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Rgb => "rgb",
            Self::Cmyk => "cmyk",
            Self::Gray => "gray",
            Self::Xyz => "xyz",
            Self::Lab => "lab",
            Self::Lch => "lch",
            Self::Xyl => "xyl",
            Self::Uvl => "uvl",
            Self::Upvpl => "upvpl",
            Self::Device(_) => "device",
        }
    }
    fn float_only(self) -> bool {
        matches!(self, Self::Lch | Self::Xyl | Self::Uvl | Self::Upvpl)
    }
}
fn profile_spaces(e: &Engine, p: &Array) -> Result<(Space, Space)> {
    let h = field(p, "Header")?;
    let space = |key| -> Result<Space> {
        let n = array_text(e, field(h, key)?)?;
        Ok(match n.as_str() {
            "rgb" => Space::Rgb,
            "cmyk" => Space::Cmyk,
            "gray" => Space::Gray,
            "xyz" => Space::Xyz,
            "lab" => Space::Lab,
            _ if n.ends_with("clr") && n.len() == 4 => Space::Device(
                usize::from_str_radix(&n[..1], 16)
                    .map_err(|_| "makecform: invalid ICC color space")?,
            ),
            _ => return Err(format!("makecform: unsupported ICC color space '{n}'")),
        })
    };
    let (i, o) = (space("ColorSpace")?, space("ConnectionSpace")?);
    if !matches!(o, Space::Xyz | Space::Lab) || i.channels() == 0 {
        return Err("makecform: ICC PCS must be XYZ or Lab".into());
    }
    Ok((i, o))
}
#[derive(Clone)]
enum Curve {
    Identity,
    Gamma(f64),
    Samples(Vec<f64>),
    Param(usize, Vec<f64>),
}
impl Curve {
    fn read(e: &Engine, a: &Array) -> Result<Self> {
        let c = if matches!(a, Array::Struct(_)) {
            let f = numbers(e, field(a, "FunctionType")?)?;
            let p = numbers(e, field(a, "Parameters")?)?;
            if f.len() != 1
                || f[0].fract() != 0.
                || !(0. ..=4.).contains(&f[0])
                || p.len() != [1, 3, 4, 5, 7][f[0] as usize]
            {
                return Err("makecform: invalid ICC parametric curve".into());
            }
            if p[0] <= 0. || (p.len() > 1 && p[1] <= 0.) {
                return Err("makecform: invalid ICC curve exponent or scale".into());
            }
            Self::Param(f[0] as usize, p)
        } else {
            let v = numbers(e, a)?;
            if a.dims().len() > 2 || (a.rows() != 1 && a.cols() != 1 && !v.is_empty()) {
                return Err("makecform: TRC must be a vector".into());
            }
            match v.len() {
                0 => Self::Identity,
                1 if v[0] > 0. => Self::Gamma(v[0]),
                1 => return Err("makecform: TRC gamma must be positive".into()),
                _ => {
                    let scale = match a {
                        Array::Typed(t) if t.class() == NumericClass::Uint16 => 65535.,
                        Array::Typed(t) if t.class() == NumericClass::Uint8 => 255.,
                        _ => 1.,
                    };
                    let v: Vec<_> = v.into_iter().map(|x| x / scale).collect();
                    if v.iter().any(|x| !(0. ..=1.).contains(x))
                        || v.windows(2).any(|w| w[1] < w[0])
                    {
                        return Err("makecform: TRC samples must be monotone in [0,1]".into());
                    }
                    Self::Samples(v)
                }
            }
        };
        let mut prev = c.forward(0.);
        for k in 1..=1024 {
            let v = c.forward(k as f64 / 1024.);
            if !v.is_finite() || v + 1e-10 < prev {
                return Err("makecform: TRC must be finite and monotone".into());
            }
            prev = v;
        }
        Ok(c)
    }
    fn forward(&self, x: f64) -> f64 {
        let x = x.clamp(0., 1.);
        match self {
            Self::Identity => x,
            Self::Gamma(g) => x.powf(*g),
            Self::Samples(v) => interp(v, x),
            Self::Param(f, p) => {
                let power = || (p[1] * x + p[2]).max(0.).powf(p[0]);
                let y = match f {
                    0 => x.powf(p[0]),
                    1 => {
                        if x >= -p[2] / p[1] {
                            power()
                        } else {
                            0.
                        }
                    }
                    2 => {
                        if x >= -p[2] / p[1] {
                            power() + p[3]
                        } else {
                            p[3]
                        }
                    }
                    3 => {
                        if x >= p[4] {
                            power()
                        } else {
                            p[3] * x
                        }
                    }
                    _ => {
                        if x >= p[4] {
                            power() + p[5]
                        } else {
                            p[3] * x + p[6]
                        }
                    }
                };
                y.clamp(0., 1.)
            }
        }
    }
    fn eval(&self, x: f64, inverse: bool) -> f64 {
        if !inverse {
            return self.forward(x);
        }
        match self {
            Self::Identity => x.clamp(0., 1.),
            Self::Gamma(g) => x.clamp(0., 1.).powf(1. / g),
            Self::Samples(v) => {
                if x < v[0] {
                    return 0.;
                }
                if x >= v[v.len() - 1] {
                    return 1.;
                }
                let hi = v.partition_point(|&y| y <= x);
                let lo = hi.saturating_sub(1);
                (lo as f64 + (x - v[lo]) / (v[hi] - v[lo])) / (v.len() - 1) as f64
            }
            Self::Param(..) => {
                let (mut lo, mut hi) = (0., 1.);
                for _ in 0..48 {
                    let mid = (lo + hi) / 2.;
                    if self.forward(mid) <= x {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                (lo + hi) / 2.
            }
        }
    }
}
fn interp(v: &[f64], x: f64) -> f64 {
    let at = x.clamp(0., 1.) * (v.len() - 1) as f64;
    let lo = (at.floor() as usize).min(v.len() - 2);
    v[lo] + (at - lo as f64) * (v[lo + 1] - v[lo])
}
struct Linear {
    m: Matrix3<f64>,
    lu: LU<f64, Const<3>, Const<3>>,
    inverse: bool,
}
impl Linear {
    fn new(m: Matrix3<f64>, inverse: bool) -> Result<Self> {
        let lu = m.lu();
        if !lu.is_invertible() {
            return Err("makecform: singular color matrix".into());
        }
        Ok(Self { m, lu, inverse })
    }
    fn eval(&self, v: Vector3<f64>) -> Vector3<f64> {
        if self.inverse {
            self.lu.solve(&v).expect("validated matrix")
        } else {
            self.m * v
        }
    }
}
enum Op {
    Transfer(bool),
    Linear(Linear),
    Offset(Vector3<f64>),
    Scale(Vector3<f64>),
    Adapt(Linear, Vector3<f64>),
    Lab(bool, Vector3<f64>),
    Polar(bool),
    Coords(Space, bool),
    Curves(Vec<Curve>, bool),
    Gray(bool, Space, Vector3<f64>, Curve),
    LutCodec(Space, bool, f64, f64),
    Grid(Grid),
}
impl Op {
    fn eval(&self, e: &Engine, v: &mut [f64; 15]) -> Result<()> {
        let p = Vector3::new(v[0], v[1], v[2]);
        let q = match self {
            Self::Transfer(inv) => p.map(|x| {
                if *inv {
                    encode(x, "srgb").clamp(0., 1.)
                } else {
                    linearize(x.clamp(0., 1.), "srgb")
                }
            }),
            Self::Linear(m) => m.eval(p),
            Self::Offset(o) => p + o,
            Self::Scale(s) => p.component_mul(s),
            Self::Adapt(m, r) => {
                m.lu.solve(&(m.m * p).component_mul(r))
                    .ok_or("makecform: singular adaptation")?
            }
            Self::Lab(inv, w) => {
                if *inv {
                    let f = (p[0] + 16.) / 116.;
                    Vector3::new(
                        lab_inv(f + p[1] / 500.),
                        lab_inv(f),
                        lab_inv(f - p[2] / 200.),
                    )
                    .component_mul(w)
                } else {
                    let f = p.component_div(w).map(lab_f);
                    Vector3::new(
                        116. * f[1] - 16.,
                        500. * (f[0] - f[1]),
                        200. * (f[1] - f[2]),
                    )
                }
            }
            Self::Polar(inv) => {
                if *inv {
                    Vector3::new(
                        p[0],
                        p[1] * p[2].to_radians().cos(),
                        p[1] * p[2].to_radians().sin(),
                    )
                } else {
                    Vector3::new(
                        p[0],
                        p[1].hypot(p[2]),
                        p[2].atan2(p[1]).to_degrees().rem_euclid(360.),
                    )
                }
            }
            Self::Coords(s, inv) => {
                if *inv {
                    let (x, y, l) = (p[0], p[1], p[2]);
                    if y == 0. {
                        Vector3::zeros()
                    } else {
                        match s {
                            Space::Xyl => Vector3::new(x * l / y, l, (1. - x - y) * l / y),
                            Space::Uvl => {
                                Vector3::new(1.5 * x * l / y, l, (4. - x - 10. * y) * l / (2. * y))
                            }
                            _ => Vector3::new(
                                9. * x * l / (4. * y),
                                l,
                                (12. - 3. * x - 20. * y) * l / (4. * y),
                            ),
                        }
                    }
                } else {
                    let d = if *s == Space::Xyl {
                        p.sum()
                    } else {
                        p[0] + 15. * p[1] + 3. * p[2]
                    };
                    if d == 0. {
                        Vector3::new(0., 0., p[1])
                    } else {
                        match s {
                            Space::Xyl => Vector3::new(p[0] / d, p[1] / d, p[1]),
                            Space::Uvl => Vector3::new(4. * p[0] / d, 6. * p[1] / d, p[1]),
                            _ => Vector3::new(4. * p[0] / d, 9. * p[1] / d, p[1]),
                        }
                    }
                }
            }
            Self::Curves(c, inv) => {
                for (x, c) in v.iter_mut().zip(c) {
                    *x = c.eval(*x, *inv);
                }
                return Ok(());
            }
            Self::Gray(inv, pcs, w, c) => {
                if *inv {
                    let y = if *pcs == Space::Lab {
                        lab_inv((p[0] + 16.) / 116.)
                    } else {
                        p[1] / w[1]
                    };
                    v[0] = c.eval(y, true);
                    return Ok(());
                } else {
                    let y = c.eval(v[0], false);
                    if *pcs == Space::Lab {
                        Vector3::new(116. * lab_f(y) - 16., 0., 0.)
                    } else {
                        w * y
                    }
                }
            }
            Self::LutCodec(s, decode, lab_scale, xyz_scale) => {
                for (k, x) in v.iter_mut().enumerate().take(s.channels()) {
                    *x = if *s == Space::Xyz {
                        if *decode {
                            *x * xyz_scale
                        } else {
                            *x / xyz_scale
                        }
                    } else if *s == Space::Lab {
                        let scale = *lab_scale;
                        if *decode {
                            if k == 0 {
                                *x * 100. / scale
                            } else {
                                *x * 255. / scale - 128.
                            }
                        } else if k == 0 {
                            *x * scale / 100.
                        } else {
                            (*x + 128.) * scale / 255.
                        }
                    } else {
                        *x
                    };
                }
                return Ok(());
            }
            Self::Grid(g) => {
                g.eval(e, v)?;
                return Ok(());
            }
        };
        v[..3].copy_from_slice(q.as_slice());
        Ok(())
    }
}
struct Grid {
    grid: Vec<usize>,
    outputs: usize,
    table: Vec<f64>,
}
impl Grid {
    fn new(e: &Engine, grid: Vec<usize>, outputs: usize, a: &Array) -> Result<Self> {
        if grid.is_empty()
            || grid.len() > 15
            || !(1..=15).contains(&outputs)
            || grid.iter().any(|&x| !(2..=255).contains(&x))
        {
            return Err("makecform: invalid CLUT dimensions".into());
        }
        let nodes = grid
            .iter()
            .try_fold(1usize, |v, &g| v.checked_mul(g))
            .ok_or("makecform: CLUT overflow")?;
        if a.dims().as_ref() != [nodes, outputs] {
            return Err("makecform: CLUT table shape does not match grid".into());
        }
        Ok(Self {
            grid,
            outputs,
            table: normalized(e, a)?,
        })
    }
    fn eval(&self, e: &Engine, v: &mut [f64; 15]) -> Result<()> {
        let n = self.grid.len();
        let mut lo = [0; 15];
        let mut frac = [0.; 15];
        for k in 0..n {
            let x = v[k].clamp(0., 1.) * (self.grid[k] - 1) as f64;
            lo[k] = (x.floor() as usize).min(self.grid[k] - 2);
            frac[k] = x - lo[k] as f64;
        }
        let nodes = self.table.len() / self.outputs;
        let mut out = [0.; 15];
        let index = |at: &[usize; 15]| {
            let mut j = 0;
            for (k, g) in self.grid.iter().enumerate() {
                j = j * g + at[k];
            }
            j
        };
        if n == 3 {
            // Tetrahedral interpolation: four vertices in the enclosing cube.
            let mut order = [0, 1, 2];
            order.sort_by(|&a, &b| frac[b].total_cmp(&frac[a]));
            let mut at = lo;
            let mut previous = 1.;
            for step in 0..=3 {
                let next = if step < 3 { frac[order[step]] } else { 0. };
                let w = previous - next;
                let j = index(&at);
                for (k, x) in out.iter_mut().enumerate().take(self.outputs) {
                    *x += w * self.table[j + k * nodes];
                }
                if step < 3 {
                    at[order[step]] += 1;
                }
                previous = next;
            }
        } else {
            for corner in 0..1usize << n {
                if corner % 1024 == 0 {
                    e.check_cancel()?;
                }
                let mut at = lo;
                let mut w = 1.;
                for k in 0..n {
                    if corner >> k & 1 == 1 {
                        at[k] += 1;
                        w *= frac[k];
                    } else {
                        w *= 1. - frac[k];
                    }
                }
                let j = index(&at);
                for (k, x) in out.iter_mut().enumerate().take(self.outputs) {
                    *x += w * self.table[j + k * nodes];
                }
            }
        }
        *v = out;
        Ok(())
    }
}
fn normalized(e: &Engine, a: &Array) -> Result<Vec<f64>> {
    let mut v = numbers(e, a)?;
    let scale = match a {
        Array::Typed(t) if t.class() == NumericClass::Uint8 => 255.,
        Array::Typed(t) if t.class() == NumericClass::Uint16 => 65535.,
        _ => 1.,
    };
    for (i, x) in v.iter_mut().enumerate() {
        if i % 4096 == 0 {
            e.check_cancel()?;
        }
        *x /= scale;
        if !(0. ..=1.).contains(x) {
            return Err("makecform: LUT samples must be in [0,1]".into());
        }
    }
    Ok(v)
}
struct Form {
    input: Space,
    output: Space,
    ops: Vec<Op>,
}
fn adapt(from: [f64; 3], to: [f64; 3], model: &str) -> Result<Op> {
    let m = if model == "vonkries" {
        Matrix3::from_row_slice(&[
            0.40024, 0.7076, -0.08081, -0.2263, 1.16532, 0.0457, 0., 0., 0.91822,
        ])
    } else {
        Matrix3::from_row_slice(&BRADFORD)
    };
    let start = m * Vector3::from_row_slice(&from);
    let end = m * Vector3::from_row_slice(&to);
    if start.iter().any(|x| x.abs() < 1e-14) {
        return Err("makecform: whitepoint has zero cone response".into());
    }
    Ok(Op::Adapt(Linear::new(m, false)?, end.component_div(&start)))
}
fn table_curves(e: &Engine, a: &Array, channels: usize) -> Result<Vec<Curve>> {
    if a.dims().len() != 2 || a.cols() != channels || a.rows() < 2 {
        return Err("makecform: invalid LUT shaper table".into());
    }
    let v = normalized(e, a)?;
    let rows = a.rows();
    Ok((0..channels)
        .map(|k| Curve::Samples(v[k * rows..(k + 1) * rows].to_vec()))
        .collect())
}
fn cell_curves(e: &Engine, a: &Array, n: usize) -> Result<Vec<Curve>> {
    let Array::Cell(c) = a else {
        return Err("makecform: expected ICC curve cell array".into());
    };
    if c.len() != n {
        return Err("makecform: ICC curve channel mismatch".into());
    }
    (0..n)
        .map(|k| Curve::read(e, c.get_linear(k)?.as_ref()))
        .collect()
}
fn lut(e: &Engine, p: &Array, key: &str) -> Result<Form> {
    let (device, pcs) = profile_spaces(e, p)?;
    let (input, output) = if key.starts_with("AToB") {
        (device, pcs)
    } else if key.starts_with("BToA") {
        (pcs, device)
    } else if key == "Gamut" {
        (pcs, Space::Gray)
    } else if key.starts_with("Preview") {
        (pcs, pcs)
    } else {
        return Err(format!("makecform: unsupported LUTtype '{key}'"));
    };
    let a = field(p, key)?;
    let typ = array_text(e, field(a, "Type")?)?;
    let scalar = |key| -> Result<usize> {
        let v = numbers(e, field(a, key)?)?;
        if v.len() != 1 || v[0].fract() != 0. || !(1. ..=255.).contains(&v[0]) {
            return Err("makecform: invalid LUT channel/grid count".into());
        }
        Ok(v[0] as usize)
    };
    if scalar("InputChannels")? != input.channels()
        || scalar("OutputChannels")? != output.channels()
    {
        return Err("makecform: LUT channels disagree with profile header".into());
    }
    let lab_scale = if typ == "mft2" { 65280. / 65535. } else { 1. };
    let xyz_scale = if typ == "mft1" {
        255. / 128.
    } else {
        65535. / 32768.
    };
    let mut ops = vec![Op::LutCodec(input, false, lab_scale, xyz_scale)];
    match typ.as_str() {
        "mft1" | "mft2" => {
            // ICC LUT matrix is applicable only when the input space is XYZ.
            if input == Space::Xyz {
                ops.push(Op::Linear(Linear::new(
                    matrix(e, field(a, "Matrix")?)?,
                    false,
                )?));
            }
            ops.push(Op::Curves(
                table_curves(e, field(a, "InputTable")?, input.channels())?,
                false,
            ));
            ops.push(Op::Grid(Grid::new(
                e,
                vec![scalar("GridPoints")?; input.channels()],
                output.channels(),
                field(a, "CLUT")?,
            )?));
            ops.push(Op::Curves(
                table_curves(e, field(a, "OutputTable")?, output.channels())?,
                false,
            ));
        }
        "mab" | "mba" => {
            let stages = if typ == "mab" {
                ["ACurves", "CLUT", "MCurves", "Matrix", "BCurves"]
            } else {
                ["BCurves", "Matrix", "MCurves", "CLUT", "ACurves"]
            };
            let mut channels = input.channels();
            for stage in stages {
                if !has(a, stage) {
                    continue;
                }
                match stage {
                    "CLUT" => {
                        let c = field(a, stage)?;
                        let grid = numbers(e, field(c, "GridPoints")?)?;
                        if grid.len() != channels || grid.iter().any(|x| x.fract() != 0.) {
                            return Err("makecform: invalid ICC grid".into());
                        }
                        ops.push(Op::Grid(Grid::new(
                            e,
                            grid.iter().map(|x| *x as usize).collect(),
                            output.channels(),
                            field(c, "Table")?,
                        )?));
                        channels = output.channels();
                    }
                    "Matrix" => {
                        if channels != 3 {
                            return Err("makecform: ICC matrix requires three channels".into());
                        }
                        ops.push(Op::Linear(Linear::new(
                            matrix(e, field(a, stage)?)?,
                            false,
                        )?));
                        ops.push(Op::Offset(triple(e, field(a, "MatrixOffsets")?)?));
                    }
                    _ => ops.push(Op::Curves(
                        cell_curves(e, field(a, stage)?, channels)?,
                        false,
                    )),
                }
            }
            if channels != output.channels() {
                return Err("makecform: missing ICC channel conversion stage".into());
            }
        }
        _ => return Err(format!("makecform: unsupported ICC LUT type '{typ}'")),
    }
    ops.push(Op::LutCodec(output, true, lab_scale, xyz_scale));
    Ok(Form { input, output, ops })
}
fn model(e: &Engine, p: &Array, gray: bool, inverse: bool, absolute: bool) -> Result<Form> {
    let profile = has(p, "Header");
    let (device, pcs) = if profile {
        profile_spaces(e, p)?
    } else {
        (if gray { Space::Gray } else { Space::Rgb }, Space::Xyz)
    };
    if device != if gray { Space::Gray } else { Space::Rgb } || (!gray && pcs != Space::Xyz) {
        return Err("makecform: profile is not a compatible matrix/TRC model".into());
    }
    let white = Vector3::from_row_slice(&ICC_WHITE);
    let scale = if absolute {
        if !profile {
            return Err("makecform: absolute intent requires an ICC profile".into());
        }
        let media = triple(e, field(p, "MediaWhitePoint")?)?;
        if media.iter().any(|x| *x <= 0.) {
            return Err("makecform: invalid media whitepoint".into());
        }
        media.component_div(&white)
    } else {
        Vector3::repeat(1.)
    };
    let mut ops = Vec::new();
    if inverse && absolute {
        if pcs == Space::Lab {
            ops.push(Op::Lab(true, white));
        }
        ops.push(Op::Scale(scale.map(|x| 1. / x)));
        if pcs == Space::Lab {
            ops.push(Op::Lab(false, white));
        }
    }
    if gray {
        ops.push(Op::Gray(
            inverse,
            pcs,
            white,
            Curve::read(e, field(p, "GrayTRC")?)?,
        ));
    } else {
        let m = if profile { field(p, "MatTRC")? } else { p };
        let mat = Matrix3::from_columns(&[
            triple(e, field(m, "RedColorant")?)?,
            triple(e, field(m, "GreenColorant")?)?,
            triple(e, field(m, "BlueColorant")?)?,
        ]);
        let curves = ["RedTRC", "GreenTRC", "BlueTRC"]
            .iter()
            .map(|n| Curve::read(e, field(m, n)?))
            .collect::<Result<Vec<_>>>()?;
        let linear = Op::Linear(Linear::new(mat, inverse)?);
        if inverse {
            ops.push(linear);
            ops.push(Op::Curves(curves, true));
        } else {
            ops.push(Op::Curves(curves, false));
            ops.push(linear);
        }
    }
    if !inverse && absolute {
        if pcs == Space::Lab {
            ops.push(Op::Lab(true, white));
        }
        ops.push(Op::Scale(scale));
        if pcs == Space::Lab {
            ops.push(Op::Lab(false, white));
        }
    }
    Ok(Form {
        input: if inverse { pcs } else { device },
        output: if inverse { device } else { pcs },
        ops,
    })
}
fn intent(e: &Engine, v: &Value) -> Result<usize> {
    Ok(match text(e, NAME, v)?.as_str() {
        "perceptual" => 0,
        "relativecolorimetric" => 1,
        "saturation" => 2,
        "absolutecolorimetric" => 3,
        s => return Err(format!("makecform: invalid rendering intent '{s}'")),
    })
}
fn profile_form(e: &Engine, p: &Array, inverse: bool, intent: usize) -> Result<Form> {
    let prefix = if inverse { "BToA" } else { "AToB" };
    let selected = format!(
        "{prefix}{}",
        if intent == 3 && !has(p, &format!("{prefix}3")) {
            1
        } else {
            intent
        }
    );
    let key = if has(p, &selected) {
        selected
    } else {
        format!("{prefix}0")
    };
    if has(p, &key) {
        let mut form = lut(e, p, &key)?;
        if intent == 3 && !has(p, &format!("{prefix}3")) {
            let (_, pcs) = profile_spaces(e, p)?;
            let white = Vector3::from_row_slice(&ICC_WHITE);
            let media = triple(e, field(p, "MediaWhitePoint")?)?;
            if media.iter().any(|x| *x <= 0.) {
                return Err("makecform: invalid media whitepoint".into());
            }
            let mut scale = Vec::new();
            if pcs == Space::Lab {
                scale.push(Op::Lab(true, white));
            }
            scale.push(Op::Scale(if inverse {
                white.component_div(&media)
            } else {
                media.component_div(&white)
            }));
            if pcs == Space::Lab {
                scale.push(Op::Lab(false, white));
            }
            if inverse {
                scale.append(&mut form.ops);
                form.ops = scale;
            } else {
                form.ops.extend(scale);
            }
        }
        Ok(form)
    } else {
        let (device, _) = profile_spaces(e, p)?;
        model(e, p, device == Space::Gray, inverse, intent == 3)
    }
}
fn compose(mut a: Form, b: Form) -> Result<Form> {
    if a.output != b.input {
        match (a.output, b.input) {
            (Space::Lab, Space::Xyz) => a
                .ops
                .push(Op::Lab(true, Vector3::from_row_slice(&ICC_WHITE))),
            (Space::Xyz, Space::Lab) => a
                .ops
                .push(Op::Lab(false, Vector3::from_row_slice(&ICC_WHITE))),
            _ => return Err("makecform: incompatible profile connection spaces".into()),
        }
    }
    a.output = b.output;
    a.ops.extend(b.ops);
    Ok(a)
}
fn canonical_lut(s: &str) -> Option<String> {
    match s {
        "gamut" => Some("Gamut".into()),
        _ if s.len() == 5
            && (s.starts_with("atob") || s.starts_with("btoa"))
            && s.as_bytes()[4].is_ascii_digit()
            && s.as_bytes()[4] <= b'3' =>
        {
            Some(format!(
                "{}{}",
                if s.starts_with("atob") {
                    "AToB"
                } else {
                    "BToA"
                },
                &s[4..]
            ))
        }
        _ if matches!(s, "preview0" | "preview1" | "preview2") => {
            Some(format!("Preview{}", &s[7..]))
        }
        _ => None,
    }
}
fn build(e: &Engine, a: &[Value]) -> Result<Form> {
    arity(NAME, a, 1, 20)?;
    let typ = text(e, NAME, &a[0])?;
    let positional = match typ.as_str() {
        "icc" => 3,
        "mattrc" | "graytrc" => 2,
        "clut" => {
            if a.len() == 2 {
                2
            } else {
                3
            }
        }
        _ => 1,
    };
    if a.len() < positional {
        return Err("makecform: not enough input arguments".into());
    }
    let mut wp = ICC_WHITE;
    let mut start = None;
    let mut end = None;
    let mut adaptation = "bradford".to_owned();
    let mut inverse = false;
    let mut source_intent = 0;
    let mut dest_intent = 0;
    let mut trc_intent = 1;
    let mut seen = std::collections::HashSet::new();
    for (key, v) in pairs(e, NAME, &a[positional..])? {
        if !seen.insert(key.clone()) {
            return Err(format!("makecform: duplicate option '{key}'"));
        }
        match key.as_str() {
            "whitepoint" if matches!(typ.as_str(), "xyz2lab" | "lab2xyz") => {
                wp = reference_white(e, v)?
            }
            "whitepoint" | "whitestart" if typ == "adapt" => start = Some(reference_white(e, v)?),
            "adaptedwhitepoint"
                if matches!(
                    typ.as_str(),
                    "srgb2lab" | "lab2srgb" | "srgb2xyz" | "xyz2srgb"
                ) =>
            {
                wp = reference_white(e, v)?
            }
            "adaptedwhitepoint" | "whiteend" if typ == "adapt" => {
                end = Some(reference_white(e, v)?)
            }
            "adaptmodel" if typ == "adapt" => {
                adaptation = text(e, NAME, v)?;
                if !matches!(adaptation.as_str(), "bradford" | "vonkries") {
                    return Err("makecform: AdaptModel must be Bradford or vonKries".into());
                }
            }
            "direction" if matches!(typ.as_str(), "mattrc" | "graytrc") => {
                inverse = match text(e, NAME, v)?.as_str() {
                    "forward" => false,
                    "inverse" => true,
                    _ => return Err("makecform: Direction must be forward or inverse".into()),
                }
            }
            "sourcerenderingintent" if typ == "icc" => source_intent = intent(e, v)?,
            "destrenderingintent" if typ == "icc" => dest_intent = intent(e, v)?,
            "renderingintent" if matches!(typ.as_str(), "mattrc" | "graytrc") => {
                trc_intent = intent(e, v)?;
                if !matches!(trc_intent, 1 | 3) {
                    return Err("makecform: TRC RenderingIntent must be RelativeColorimetric or AbsoluteColorimetric".into());
                }
            }
            "renderingintent" if matches!(typ.as_str(), "srgb2cmyk" | "cmyk2srgb") => {
                source_intent = intent(e, v)?;
                dest_intent = source_intent;
            }
            _ => return Err(format!("makecform: unsupported option '{key}' for '{typ}'")),
        }
    }
    if (wp[1] - 1.).abs() > 1e-12
        || start.is_some_and(|w| (w[1] - 1.).abs() > 1e-12)
        || end.is_some_and(|w| (w[1] - 1.).abs() > 1e-12)
    {
        return Err("makecform: whitepoint Y must equal 1".into());
    }
    let w = Vector3::from_row_slice(&wp);
    let rgb = || Linear::new(Matrix3::from_row_slice(&SRGB), false);
    let form = match typ.as_str() {
        "srgb2xyz" | "srgb2lab" => Form {
            input: Space::Rgb,
            output: if typ == "srgb2lab" {
                Space::Lab
            } else {
                Space::Xyz
            },
            ops: {
                let mut ops = vec![
                    Op::Transfer(false),
                    Op::Linear(rgb()?),
                    adapt(D65, wp, "bradford")?,
                ];
                if typ == "srgb2lab" {
                    ops.push(Op::Lab(false, w));
                }
                ops
            },
        },
        "xyz2srgb" | "lab2srgb" => Form {
            input: if typ == "lab2srgb" {
                Space::Lab
            } else {
                Space::Xyz
            },
            output: Space::Rgb,
            ops: {
                let mut ops = Vec::new();
                if typ == "lab2srgb" {
                    ops.push(Op::Lab(true, w));
                }
                ops.extend([
                    adapt(wp, D65, "bradford")?,
                    Op::Linear(Linear::new(Matrix3::from_row_slice(&SRGB), true)?),
                    Op::Transfer(true),
                ]);
                ops
            },
        },
        "xyz2lab" => Form {
            input: Space::Xyz,
            output: Space::Lab,
            ops: vec![Op::Lab(false, w)],
        },
        "lab2xyz" => Form {
            input: Space::Lab,
            output: Space::Xyz,
            ops: vec![Op::Lab(true, w)],
        },
        "lab2lch" => Form {
            input: Space::Lab,
            output: Space::Lch,
            ops: vec![Op::Polar(false)],
        },
        "lch2lab" => Form {
            input: Space::Lch,
            output: Space::Lab,
            ops: vec![Op::Polar(true)],
        },
        "xyz2xyl" | "xyz2uvl" | "xyz2upvpl" | "xyl2xyz" | "uvl2xyz" | "upvpl2xyz" => {
            let inverse = typ.ends_with("2xyz");
            let space = if typ.contains("xyl") {
                Space::Xyl
            } else if typ.contains("upvpl") {
                Space::Upvpl
            } else {
                Space::Uvl
            };
            Form {
                input: if inverse { space } else { Space::Xyz },
                output: if inverse { Space::Xyz } else { space },
                ops: vec![Op::Coords(space, inverse)],
            }
        }
        "adapt" => Form {
            input: Space::Xyz,
            output: Space::Xyz,
            ops: vec![adapt(
                start.ok_or("makecform: adapt requires WhiteStart/WhitePoint")?,
                end.ok_or("makecform: adapt requires WhiteEnd/AdaptedWhitePoint")?,
                &adaptation,
            )?],
        },
        "mattrc" | "graytrc" => model(
            e,
            &a[1].clone().array(&e.cancel)?,
            typ == "graytrc",
            inverse,
            trc_intent == 3,
        )?,
        "clut" => {
            let key = if a.len() > 2 {
                canonical_lut(&text(e, NAME, &a[2])?).ok_or("makecform: invalid LUTtype")?
            } else {
                "AToB0".into()
            };
            lut(e, &a[1].clone().array(&e.cancel)?, &key)?
        }
        "icc" => compose(
            profile_form(e, &a[1].clone().array(&e.cancel)?, false, source_intent)?,
            profile_form(e, &a[2].clone().array(&e.cancel)?, true, dest_intent)?,
        )?,
        "srgb2cmyk" | "cmyk2srgb" => {
            let roots = std::iter::once(e.file_path(".", "")?)
                .chain(e.spath_list().iter().cloned())
                .chain([
                    std::path::PathBuf::from("/usr/share/color/icc"),
                    std::path::PathBuf::from("/Library/ColorSync/Profiles"),
                ]);
            let mut found = None;
            for root in roots {
                for name in [
                    "swop.icm",
                    "swop.icc",
                    "USWebCoatedSWOP.icc",
                    "USWebCoatedSWOP.icm",
                ] {
                    let path = root.join(name);
                    if path.is_file() {
                        found = Some(path);
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            let path=found.ok_or("makecform: default SWOP ICC profile is not available; install swop.icm on the search path")?;
            let profile = super::image_icc::read_profile(e, &path)?;
            if profile_spaces(e, &profile)?.0 != Space::Cmyk {
                return Err("makecform: default SWOP profile must have CMYK device space".into());
            }
            let to_xyz = Form {
                input: Space::Rgb,
                output: Space::Xyz,
                ops: vec![
                    Op::Transfer(false),
                    Op::Linear(rgb()?),
                    adapt(D65, ICC_WHITE, "bradford")?,
                ],
            };
            if typ == "srgb2cmyk" {
                compose(to_xyz, profile_form(e, &profile, true, dest_intent)?)?
            } else {
                compose(
                    profile_form(e, &profile, false, source_intent)?,
                    Form {
                        input: Space::Xyz,
                        output: Space::Rgb,
                        ops: vec![
                            adapt(ICC_WHITE, D65, "bradford")?,
                            Op::Linear(Linear::new(Matrix3::from_row_slice(&SRGB), true)?),
                            Op::Transfer(true),
                        ],
                    },
                )?
            }
        }
        _ => return Err(format!("makecform: unsupported conversion type '{typ}'")),
    };
    let values = form
        .ops
        .iter()
        .map(|op| match op {
            Op::Grid(g) => g.table.len(),
            Op::Curves(curves, _) => curves
                .iter()
                .map(|c| match c {
                    Curve::Samples(v) | Curve::Param(_, v) => v.len(),
                    _ => 1,
                })
                .sum(),
            Op::Gray(_, _, _, Curve::Samples(v) | Curve::Param(_, v)) => v.len(),
            _ => 32,
        })
        .try_fold(0usize, |sum, n| sum.checked_add(n))
        .ok_or("makecform: model size overflow")?;
    bounded(e, NAME, values, 4)?;
    Ok(form)
}
fn make(e: &Engine, a: &[Value]) -> Result<Value> {
    let form = build(e, a)?;
    let args = a
        .iter()
        .map(|v| v.clone().array(&e.cancel).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    let data = structure(
        e,
        vec![(
            "Arguments",
            Array::Cell(CellArray::from_shared(1, args.len(), args, &e.cancel)?),
        )],
    )?;
    Ok(Value::Container(structure(
        e,
        vec![
            (
                "c_func",
                Array::Handle(FunctionHandle::named("__image_applycform")),
            ),
            ("ctype", string(e, &text(e, NAME, &a[0])?)?),
            ("cdata", data),
            ("encoding", string(e, "double")?),
            ("ColorSpace_in", string(e, form.input.name())?),
            ("ColorSpace_out", string(e, form.output.name())?),
        ],
    )?))
}
fn decode(x: f64, k: usize, space: Space, kind: Kind) -> f64 {
    match kind {
        Kind::Double => x,
        Kind::Typed(c) => {
            if space == Space::Lab {
                let s = if c == NumericClass::Uint8 { 1. } else { 256. };
                if k == 0 {
                    x * 100. / (255. * s)
                } else {
                    x / s - 128.
                }
            } else if space == Space::Xyz {
                x / 32768.
            } else {
                x / if c == NumericClass::Uint8 {
                    255.
                } else {
                    65535.
                }
            }
        }
        _ => unreachable!(),
    }
}
fn encode_value(x: f64, k: usize, space: Space, kind: Kind) -> f64 {
    match kind {
        Kind::Double => x,
        Kind::Typed(c) => {
            let top = if c == NumericClass::Uint8 {
                255.
            } else {
                65535.
            };
            let v = if space == Space::Lab {
                let s = if c == NumericClass::Uint8 { 1. } else { 256. };
                if k == 0 {
                    x * 255. * s / 100.
                } else {
                    (x + 128.) * s
                }
            } else if space == Space::Xyz {
                x * 32768.
            } else {
                x * top
            };
            v.clamp(0., top).round()
        }
        _ => unreachable!(),
    }
}
fn apply(e: &Engine, a: &[Value]) -> Result<Value> {
    arity("applycform", a, 2, 2)?;
    let c = a[1].clone().array(&e.cancel)?;
    if !matches!(field(&c, "c_func")?, Array::Handle(_))
        || array_text(e, field(&c, "encoding")?)? != "double"
    {
        return Err("applycform: invalid color transformation structure".into());
    }
    let Array::Cell(args) = field(field(&c, "cdata")?, "Arguments")? else {
        return Err("applycform: invalid cdata".into());
    };
    let args = (0..args.len())
        .map(|k| {
            args.get_linear(k)
                .map(|v| Value::Container(v.as_ref().clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let form = build(e, &args)?;
    if array_text(e, field(&c, "ctype")?)? != text(e, NAME, &args[0])?
        || array_text(e, field(&c, "ColorSpace_in")?)? != form.input.name()
        || array_text(e, field(&c, "ColorSpace_out")?)? != form.output.name()
    {
        return Err("applycform: inconsistent color transformation structure".into());
    }
    let input = kind(&a[0]);
    if !matches!(
        input,
        Kind::Double | Kind::Typed(NumericClass::Uint8 | NumericClass::Uint16)
    ) || !matches!(
        &a[0],
        Value::Matrix(_) | Value::Container(Array::Numeric(_) | Array::Typed(_))
    ) {
        return Err("applycform: input must be real uint8, uint16 or double".into());
    }
    if (form.input.float_only() && input != Kind::Double)
        || (form.input == Space::Xyz && input == Kind::Typed(NumericClass::Uint8))
    {
        return Err(format!(
            "applycform: {} has no encoding for this input class",
            form.input.name()
        ));
    }
    let dims = a[0].dims();
    let ni = form.input.channels();
    let no = form.output.channels();
    let gray = ni == 1;
    let pixels = if dims.len() == 2 && gray {
        dims[0].checked_mul(dims[1])
    } else if dims.len() == 2 && dims[1] == ni {
        Some(dims[0])
    } else if dims.len() == 3 && dims[2] == ni {
        dims[0].checked_mul(dims[1])
    } else {
        return Err(format!(
            "applycform: expected P-by-{ni} list or M-by-N-by-{ni} image"
        ));
    }
    .ok_or("applycform: dimensions overflow")?;
    let len = pixels
        .checked_mul(ni.max(no))
        .ok_or("applycform: dimensions overflow")?;
    bounded(e, "applycform", len, 4)?;
    e.preflight_elements(
        pixels
            .checked_mul(no)
            .ok_or("applycform: output overflow")?,
    )?;
    let output = if form.output.float_only() {
        Kind::Double
    } else if form.output == Space::Xyz && input == Kind::Typed(NumericClass::Uint8) {
        output_kind(e, "applycform", &Value::Text("uint16".into()))?
    } else {
        input
    };
    let data = nums("applycform", &a[0])?;
    if data.iter().any(|x| !x.is_finite()) {
        return Err("applycform: input values must be finite".into());
    }
    let mut result = vec![0.; pixels * no];
    for j in 0..pixels {
        if j % 512 == 0 {
            e.check_cancel()?;
        }
        let mut v = [0.; 15];
        for k in 0..ni {
            v[k] = decode(data[j + k * pixels], k, form.input, input);
        }
        for op in &form.ops {
            op.eval(e, &mut v)?;
        }
        for k in 0..no {
            result[j + k * pixels] = encode_value(v[k], k, form.output, output);
        }
    }
    let out_dims = if dims.len() == 3 || (gray && dims.len() == 2 && no > 1) {
        vec![dims[0], dims[1], no]
    } else if gray && no == 1 {
        dims.to_vec()
    } else {
        vec![pixels, no]
    };
    store(e, &out_dims, result, output)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_cform` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_cform, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_cform::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_cform::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
