//! BRISQUE: Mittal, Moorthy & Bovik, IEEE TIP 21(12), 2012, 4695-4708.
//! Behaviour from public MathWorks documentation only. Default regression data:
//! OpenCV-contrib 4.12.0 LIVE model, Apache-2.0 (assets/image/models/BRISQUE-NOTICE.txt).
//! All buffers and support-vector matrices use column-major storage.
use super::image_basic::{self as basic, Kind};
use super::image_color::{arity, bounded, nums, pairs, scalar};
use super::{Engine, Execution, Value};
use crate::syntax::{Expr, PathStep};
use crate::{Array, CellArray, CharacterRow, LogicalMatrix, Matrix, NumericClass, Result};
use std::sync::{Arc, OnceLock};

const P: usize = 36;
const MAX_PIXELS: usize = 4_194_304;
const MAX_TRAIN: usize = 512;
const MAX_SV: usize = 16_384;
pub(super) const PROPERTIES: &[&str] = &[
    "Alpha",
    "Bias",
    "SupportVectors",
    "Kernel",
    "Scale",
    "FeatureRanges",
];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Model {
    alpha: Arc<[f64]>,
    bias: f64,
    sv: Arc<[f64]>,
    scale: f64,
    ranges: [[f64; P]; 2],
}
impl Model {
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + 8 * (self.alpha.len() + self.sv.len())
    }
    pub(super) fn body(&self) -> String {
        format!(
            "  brisqueModel with properties:\n    Alpha: [{}x1 double]\n    Bias: {}\n    SupportVectors: [{}x36 double]\n    Kernel: gaussian\n    Scale: {}\n    FeatureRanges: [2x36 double]\n",
            self.alpha.len(),
            self.bias,
            self.alpha.len(),
            self.scale
        )
    }
}

pub fn handles(name: &str) -> bool {
    matches!(name, "brisque" | "brisqueModel" | "fitbrisque")
}
pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let v = match name {
        "brisque" => {
            arity(name, a, 1, 2)?;
            let model = if a.len() == 2 {
                brisque_value(e, &a[1]).ok_or("brisque: model must be a brisqueModel object")?
            } else {
                default_model()
            };
            let f = features(e, name, &a[0])?;
            Value::Matrix(Matrix::scalar(predict(e, &model, &f)?.max(0.)))
        }
        "brisqueModel" => {
            let m = if a.is_empty() {
                default_model()
            } else {
                // A fifth range matrix is an extension for lossless reconstruction
                // of fitted models; the documented four-argument form is unscaled.
                arity(name, a, 4, 5)?;
                let alpha = vector(name, &a[0])?;
                let bias = scalar(name, &a[1])?;
                let sv = support_vectors(e, &a[2], alpha.len())?;
                let scale = scale(&a[3])?;
                let ranges = if a.len() == 5 {
                    ranges(&a[4])?
                } else {
                    [[-1.; P], [1.; P]]
                };
                Arc::new(Model {
                    alpha: alpha.into(),
                    bias,
                    sv: sv.into(),
                    scale,
                    ranges,
                })
            };
            brisque_new(e, m)?
        }
        "fitbrisque" => {
            let model = Arc::new(train(e, a)?);
            brisque_new(e, model)?
        }
        _ => unreachable!(),
    };
    e.check_cancel()?;
    Ok(vec![v])
}

fn default_model() -> Arc<Model> {
    static MODEL: OnceLock<Arc<Model>> = OnceLock::new();
    MODEL
        .get_or_init(|| {
            let data = include_bytes!("../../../../assets/image/models/brisque_live.bin");
            assert_eq!(&data[..8], b"BRISQUE1");
            let n = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
            let mut at = 12;
            let mut next = || {
                let v = f64::from_le_bytes(data[at..at + 8].try_into().unwrap());
                at += 8;
                v
            };
            let bias = next();
            let scale = next();
            let mut ranges = [[0.; P]; 2];
            for row in &mut ranges {
                for x in row {
                    *x = next();
                }
            }
            let alpha = (0..n).map(|_| next()).collect::<Vec<_>>().into();
            let sv = (0..n * P).map(|_| next()).collect::<Vec<_>>().into();
            Arc::new(Model {
                alpha,
                bias,
                sv,
                scale,
                ranges,
            })
        })
        .clone()
}

fn vector(name: &str, v: &Value) -> Result<Vec<f64>> {
    let d = v.dims();
    if d.len() != 2 || (d[0] != 1 && d[1] != 1) {
        return Err(format!("{name}: expected a nonempty numeric vector"));
    }
    let x = nums(name, v)?;
    if x.is_empty() || x.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: expected a nonempty finite numeric vector"));
    }
    Ok(x)
}
fn scale(v: &Value) -> Result<f64> {
    let x = scalar("brisqueModel: Scale", v)?;
    if x <= 0. {
        return Err("brisqueModel: Scale must be positive and finite".into());
    }
    Ok(x)
}
fn support_vectors(e: &Engine, v: &Value, n: usize) -> Result<Vec<f64>> {
    if n == 0 || n > MAX_SV {
        return Err("brisqueModel: support-vector limit is 16384".into());
    }
    if v.dims().as_ref() != [n, P] {
        return Err(
            "brisqueModel: SupportVectors must have 36 columns and one row per Alpha".into(),
        );
    }
    bounded(e, "brisqueModel", n * P, 2)?;
    let x = nums("brisqueModel: SupportVectors", v)?;
    if x.iter().any(|x| !x.is_finite()) {
        return Err("brisqueModel: SupportVectors must be finite".into());
    }
    Ok(x)
}
fn ranges(v: &Value) -> Result<[[f64; P]; 2]> {
    if v.dims().as_ref() != [2, P] {
        return Err("brisqueModel: FeatureRanges must be 2-by-36".into());
    }
    let x = nums("brisqueModel: FeatureRanges", v)?;
    let mut r = [[0.; P]; 2];
    for j in 0..P {
        let (lo, hi) = (x[2 * j], x[2 * j + 1]);
        if !lo.is_finite() || !hi.is_finite() || hi < lo || !(hi - lo).is_finite() {
            return Err("brisqueModel: FeatureRanges must contain finite minima <= maxima".into());
        }
        r[0][j] = lo;
        r[1][j] = hi;
    }
    Ok(r)
}
fn scaled(f: &[f64; P], r: &[[f64; P]; 2]) -> [f64; P] {
    std::array::from_fn(|j| {
        if r[1][j] == r[0][j] {
            0.
        } else {
            -1. + 2. * ((f[j] - r[0][j]) / (r[1][j] - r[0][j]))
        }
    })
}
fn predict(e: &Engine, m: &Model, f: &[f64; P]) -> Result<f64> {
    let x = scaled(f, &m.ranges);
    let n = m.alpha.len();
    let mut y = m.bias;
    for i in 0..n {
        if i % 256 == 0 {
            e.check_cancel()?;
        }
        let d = (0..P)
            .map(|j| ((x[j] - m.sv[i + j * n]) / m.scale).powi(2))
            .sum::<f64>();
        y += m.alpha[i] * (-d).exp();
    }
    if !y.is_finite() {
        return Err("brisque: prediction overflow; rescale the model".into());
    }
    Ok(y)
}

// Inputs are converted to 8-bit intensity units without quantizing floating
// images. RGB conversion rounds in the original integer class, like rgb2gray.
fn features(e: &Engine, name: &str, v: &Value) -> Result<[f64; P]> {
    let d = v.dims();
    let h = d[0];
    let w = d[1];
    if d.len() > 3 || (d.len() == 3 && d[2] != 3) || h < 2 || w < 2 {
        return Err(format!(
            "{name}: expected a grayscale or RGB image with at least 2 rows and columns"
        ));
    }
    let n = h.saturating_mul(w);
    if n > MAX_PIXELS {
        return Err(format!("{name}: image limit is 4194304 pixels"));
    }
    bounded(e, name, n, 12)?;
    let im = basic::image(e, name, v)?;
    if !matches!(
        im.kind,
        Kind::Double
            | Kind::Typed(
                NumericClass::Single
                    | NumericClass::Uint8
                    | NumericClass::Uint16
                    | NumericClass::Int16
            )
    ) {
        return Err(format!(
            "{name}: image must be double, single, uint8, uint16 or int16"
        ));
    }
    if im.data.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: image must contain finite values"));
    }
    if matches!(im.kind, Kind::Double | Kind::Typed(NumericClass::Single))
        && im.data.iter().any(|x| !(0. ..=1.).contains(x))
    {
        return Err(format!("{name}: floating image values must be in [0,1]"));
    }
    let mut gray = vec![0.; n];
    for (i, gray_pixel) in gray.iter_mut().enumerate() {
        if i % 16384 == 0 {
            e.check_cancel()?;
        }
        let mut x = if im.c == 3 {
            0.298936021293775 * im.data[i]
                + 0.587043074451121 * im.data[n + i]
                + 0.114020904255103 * im.data[2 * n + i]
        } else {
            im.data[i]
        };
        if im.c == 3
            && matches!(
                im.kind,
                Kind::Typed(NumericClass::Uint8 | NumericClass::Uint16 | NumericClass::Int16)
            )
        {
            x = x.round();
        }
        if im.c == 3 && matches!(im.kind, Kind::Typed(NumericClass::Single)) {
            x = f64::from(x as f32);
        }
        *gray_pixel = match im.kind {
            Kind::Typed(NumericClass::Uint8) => x,
            Kind::Typed(NumericClass::Uint16) => x * (255. / 65535.),
            Kind::Typed(NumericClass::Int16) => (x + 32768.) * (255. / 65535.),
            _ => {
                if !(0. ..=1.).contains(&x) {
                    return Err(format!("{name}: floating image values must be in [0,1]"));
                }
                x * 255.
            }
        };
    }
    drop(im);
    let mut result = [0.; P];
    let mut width = w;
    let mut height = h;
    for level in 0..2 {
        if level == 1 {
            gray = half(e, &gray, height, width)?;
            height /= 2;
            width /= 2;
        }
        let mu = gaussian(e, &gray, height, width)?;
        let sq = gray.iter().map(|x| x * x).collect::<Vec<_>>();
        let var = gaussian(e, &sq, height, width)?;
        let mscn = gray
            .iter()
            .enumerate()
            .map(|(i, x)| (x - mu[i]) / ((var[i] - mu[i] * mu[i]).max(0.).sqrt() + 1.))
            .collect::<Vec<_>>();
        let fit = aggd(e, mscn.iter().copied())?;
        let base = level * 18;
        result[base] = fit[0];
        result[base + 1] = (fit[2] + fit[3]) * 0.5;
        for (direction, (dy, dx)) in [(0isize, 1isize), (1, 0), (1, 1), (-1, 1)]
            .into_iter()
            .enumerate()
        {
            let iter = (0..width)
                .flat_map(|c| (0..height).map(move |r| (r, c)))
                .map(|(r, c)| {
                    let y = r as isize + dy;
                    let x = c as isize + dx;
                    if y < 0 || x < 0 || y >= height as isize || x >= width as isize {
                        0.
                    } else {
                        mscn[r + c * height] * mscn[y as usize + x as usize * height]
                    }
                });
            result[base + 2 + 4 * direction..base + 6 + 4 * direction]
                .copy_from_slice(&aggd(e, iter)?);
        }
    }
    Ok(result)
}

fn gaussian(e: &Engine, a: &[f64], h: usize, w: usize) -> Result<Vec<f64>> {
    let mut k = [0.; 7];
    for (j, x) in k.iter_mut().enumerate() {
        *x = (-((j as f64 - 3.) / (7. / 6.)).powi(2) * 0.5).exp();
    }
    let sum = k.iter().sum::<f64>();
    for x in &mut k {
        *x /= sum;
    }
    let mut tmp = vec![0.; a.len()];
    let mut out = vec![0.; a.len()];
    for c in 0..w {
        if c % 32 == 0 {
            e.check_cancel()?;
        }
        for r in 0..h {
            tmp[r + c * h] = (0..7)
                .map(|j| {
                    k[j] * a
                        [(r as isize + j as isize - 3).clamp(0, h as isize - 1) as usize + c * h]
                })
                .sum();
        }
    }
    for c in 0..w {
        if c % 32 == 0 {
            e.check_cancel()?;
        }
        for r in 0..h {
            out[r + c * h] = (0..7)
                .map(|j| {
                    k[j] * tmp
                        [r + (c as isize + j as isize - 3).clamp(0, w as isize - 1) as usize * h]
                })
                .sum();
        }
    }
    Ok(out)
}
fn cubic(t: f64) -> f64 {
    let t = t.abs();
    if t <= 1. {
        1.25 * t * t * t - 2.25 * t * t + 1.
    } else if t < 2. {
        -0.75 * t * t * t + 3.75 * t * t - 6. * t + 3.
    } else {
        0.
    }
}
fn half(e: &Engine, a: &[f64], h: usize, w: usize) -> Result<Vec<f64>> {
    let (oh, ow) = (h / 2, w / 2);
    let mut out = vec![0.; oh * ow];
    for c in 0..ow {
        if c % 32 == 0 {
            e.check_cancel()?;
        }
        let x = (c as f64 + 0.5) * w as f64 / ow as f64 - 0.5;
        for r in 0..oh {
            let y = (r as f64 + 0.5) * h as f64 / oh as f64 - 0.5;
            for dx in -1..=2 {
                for dy in -1..=2 {
                    let ix = x.floor() as isize + dx;
                    let iy = y.floor() as isize + dy;
                    out[r + c * oh] += a[iy.clamp(0, h as isize - 1) as usize
                        + ix.clamp(0, w as isize - 1) as usize * h]
                        * cubic(x - ix as f64)
                        * cubic(y - iy as f64);
                }
            }
        }
    }
    Ok(out)
}
fn aggd(e: &Engine, values: impl Iterator<Item = f64>) -> Result<[f64; 4]> {
    let (mut neg, mut pos, mut abs, mut nl, mut nr, mut n) = (0., 0., 0., 0usize, 0usize, 0usize);
    for (i, x) in values.enumerate() {
        if i % 16384 == 0 {
            e.check_cancel()?;
        }
        n += 1;
        abs += x.abs();
        if x < 0. {
            neg += x * x;
            nl += 1;
        } else if x > 0. {
            pos += x * x;
            nr += 1;
        }
    }
    if neg + pos == 0. {
        return Ok([0.2, 0., 0., 0.]);
    }
    let lv = neg / nl.max(1) as f64;
    let rv = pos / nr.max(1) as f64;
    let l = lv.sqrt();
    let r = rv.sqrt();
    let ratio = abs * abs / (n as f64 * (neg + pos)) * (l * l * l + r * r * r) * (l + r)
        / (lv + rv).powi(2);
    static RATIOS: OnceLock<Vec<f64>> = OnceLock::new();
    let ratios = RATIOS.get_or_init(|| {
        (200..=10000)
            .map(|i| {
                let a = i as f64 / 1000.;
                libm::tgamma(2. / a).powi(2) / (libm::tgamma(1. / a) * libm::tgamma(3. / a))
            })
            .collect()
    });
    let i = ratios.partition_point(|&x| x < ratio);
    let i = if i == 0 {
        0
    } else if i == ratios.len() || (ratios[i - 1] - ratio).abs() <= (ratios[i] - ratio).abs() {
        i - 1
    } else {
        i
    };
    let shape = (i + 200) as f64 / 1000.;
    let mean = (r - l) * libm::tgamma(2. / shape)
        / (libm::tgamma(1. / shape) * libm::tgamma(3. / shape)).sqrt();
    Ok([shape, mean, lv, rv])
}

fn train(e: &Engine, a: &[Value]) -> Result<Model> {
    arity("fitbrisque", a, 2, 4)?;
    for (key, v) in pairs(e, "fitbrisque", &a[2..])? {
        if key != "useparallel" {
            return Err(format!("fitbrisque: unknown option '{key}'"));
        }
        let flag = nums("fitbrisque: UseParallel", v)?;
        if flag.len() != 1 || !matches!(flag[0], 0. | 1.) {
            return Err("fitbrisque: UseParallel must be a logical scalar".into());
        }
        // A portable scheduling hint. Bounded workloads run serially; no pool
        // is created, including when called from a parfor worker.
    }
    let Value::Container(Array::Cell(images)) = &a[0] else {
        return Err(
            "fitbrisque: expected a cell array of images (imageDatastore input is not supported)"
                .into(),
        );
    };
    let n = images.len();
    if !(1..=MAX_TRAIN).contains(&n) {
        return Err("fitbrisque: training requires 1 to 512 images".into());
    }
    let y = vector("fitbrisque: opinionScores", &a[1])?;
    if y.len() != n || y.iter().any(|x| !(0. ..=100.).contains(x)) {
        return Err("fitbrisque: opinionScores must have one value in [0,100] per image".into());
    }
    bounded(e, "fitbrisque", n * n + n * P, 3)?;
    let mut fs = Vec::with_capacity(n);
    let mut pixels = 0usize;
    for i in 0..n {
        let v = Value::from(images.get_linear(i)?.as_ref().clone());
        let d = v.dims();
        pixels = pixels.saturating_add(d[0].saturating_mul(d[1]));
        if pixels > 16_777_216 {
            return Err("fitbrisque: total training image limit is 16777216 pixels".into());
        }
        fs.push(features(e, "fitbrisque", &v)?);
    }
    let mut ranges = [[f64::INFINITY; P], [f64::NEG_INFINITY; P]];
    for f in &fs {
        for j in 0..P {
            ranges[0][j] = ranges[0][j].min(f[j]);
            ranges[1][j] = ranges[1][j].max(f[j]);
        }
    }
    let z = fs.iter().map(|f| scaled(f, &ranges)).collect::<Vec<_>>();
    let mut gram = vec![0.; n * n];
    for i in 0..n {
        e.check_cancel()?;
        for j in 0..=i {
            let k = (-0.05 * (0..P).map(|p| (z[i][p] - z[j][p]).powi(2)).sum::<f64>()).exp();
            gram[i * n + j] = k;
            gram[j * n + i] = k;
        }
    }
    let (coeff, bias) = smo(e, &gram, &y)?;
    let mut ids = (0..n)
        .filter(|&i| coeff[i].abs() > 1e-10)
        .collect::<Vec<_>>();
    if ids.is_empty() {
        ids.push(0);
    }
    let mut sv = Vec::with_capacity(ids.len() * P);
    // Feature-major: all support vectors' feature 0, then feature 1, ...
    let (z, ids) = (&z, &ids);
    sv.extend((0..P).flat_map(|p| ids.iter().map(move |&i| z[i][p])));
    Ok(Model {
        alpha: ids.iter().map(|&i| coeff[i]).collect::<Vec<_>>().into(),
        bias,
        sv: sv.into(),
        scale: 1. / 0.05f64.sqrt(),
        ranges,
    })
}

// Hand-written two-multiplier SMO for the epsilon-SVR dual, with signed
// equality sum(s_i*a_i)=0 and 0<=a_i<=C. Same parameters as the LIVE model:
// libsvm -s 3 -t 2 -c 1024 -g 0.05 -p 0.1 -e 0.001; no shrinking.
fn smo(e: &Engine, k: &[f64], y: &[f64]) -> Result<(Vec<f64>, f64)> {
    let n = y.len();
    let mut a = vec![0.; 2 * n];
    let mut f = vec![0.; n];
    for iteration in 0..200_000 {
        if iteration % 64 == 0 {
            e.check_cancel()?;
        }
        let (mut up, mut down, mut hi, mut lo) = (0usize, 0usize, f64::NEG_INFINITY, f64::INFINITY);
        for i in 0..2 * n {
            let s = if i < n { 1. } else { -1. };
            let value = y[i % n] - f[i % n] - s * 0.1;
            if ((s > 0. && a[i] < 1024.) || (s < 0. && a[i] > 0.)) && value > hi {
                hi = value;
                up = i;
            }
            if ((s > 0. && a[i] > 0.) || (s < 0. && a[i] < 1024.)) && value < lo {
                lo = value;
                down = i;
            }
        }
        if hi - lo <= 0.001 {
            return Ok(((0..n).map(|i| a[i] - a[i + n]).collect(), (hi + lo) * 0.5));
        }
        let si = if up < n { 1. } else { -1. };
        let sj = if down < n { 1. } else { -1. };
        let cap = (if si > 0. { 1024. - a[up] } else { a[up] }).min(if sj > 0. {
            a[down]
        } else {
            1024. - a[down]
        });
        let eta = (k[(up % n) * n + up % n] + k[(down % n) * n + down % n]
            - 2. * k[(up % n) * n + down % n])
            .max(0.);
        let step = if eta > 0. {
            ((hi - lo) / eta).min(cap)
        } else {
            cap
        };
        a[up] = (a[up] + si * step).clamp(0., 1024.);
        a[down] = (a[down] - sj * step).clamp(0., 1024.);
        for p in 0..n {
            f[p] += step * (k[p * n + up % n] - k[p * n + down % n]);
        }
    }
    Err("fitbrisque: SMO did not converge within 200000 iterations".into())
}

pub(super) fn property(m: &Model, name: &str) -> Result<Value> {
    Ok(match name {
        "Alpha" => Value::Matrix(Matrix::from_column_vec(m.alpha.len(), 1, m.alpha.to_vec())?),
        "Bias" => Value::Matrix(Matrix::scalar(m.bias)),
        "SupportVectors" => {
            Value::Matrix(Matrix::from_column_vec(m.alpha.len(), P, m.sv.to_vec())?)
        }
        "Kernel" => Value::Text("gaussian".into()),
        "Scale" => Value::Matrix(Matrix::scalar(m.scale)),
        "FeatureRanges" => Value::Matrix(Matrix::from_column_vec(
            2,
            P,
            (0..P)
                .flat_map(|p| [m.ranges[0][p], m.ranges[1][p]])
                .collect(),
        )?),
        _ => return Err(format!("brisqueModel: unrecognized property '{name}'")),
    })
}
pub(super) fn member(
    e: &mut Engine,
    m: &Model,
    name: &str,
    args: Option<&[Expr]>,
    out: &mut Execution,
) -> Result<Value> {
    let v = property(m, name)?;
    match args {
        Some(args) if !args.is_empty() => e.index_value(v, args, out),
        _ => Ok(v),
    }
}
pub(super) fn object_method(
    e: &Engine,
    m: &Model,
    name: &str,
    rest: &[Value],
) -> Result<Option<Value>> {
    let logical = |b| Ok(Some(Value::Logical(LogicalMatrix::scalar(b))));
    match name {
        "class" if rest.is_empty() => Ok(Some(Value::Text("brisqueModel".into()))),
        "isa" if rest.len() == 1 => {
            logical(basic::text(e, &rest[0]).as_deref() == Some("brisqueModel"))
        }
        "isobject" if rest.is_empty() => logical(true),
        "isstruct" | "iscell" | "isnumeric" | "ischar" | "islogical" | "isfloat"
            if rest.is_empty() =>
        {
            logical(false)
        }
        "isprop" if rest.len() == 1 => {
            logical(basic::text(e, &rest[0]).is_some_and(|n| PROPERTIES.contains(&n.as_str())))
        }
        "ismethod" if rest.len() == 1 => logical(false),
        "properties" | "fieldnames" | "methods" if rest.is_empty() => {
            let names = if name == "methods" {
                &[][..]
            } else {
                PROPERTIES
            };
            let values = names
                .iter()
                .map(|s| {
                    CharacterRow::from_text(s, &e.cancel).map(|v| Arc::new(Array::Character(v)))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Some(Value::Container(Array::Cell(CellArray::from_shared(
                names.len(),
                1,
                values,
                &e.cancel,
            )?))))
        }
        "disp" | "display" if rest.is_empty() => {
            let _ = m;
            Ok(None)
        }
        _ => Ok(None),
    }
}
pub(super) fn assign(
    e: &mut Engine,
    m: &Model,
    steps: &[PathStep],
    value: Value,
    out: &mut Execution,
) -> Result<Model> {
    let name = match steps.first() {
        Some(PathStep::Field(n)) => n.clone(),
        Some(PathStep::Dynamic(expr)) => e.dynamic_field_name(expr, out)?,
        _ => return Err("brisqueModel: use property assignment".into()),
    };
    if name == "Kernel" {
        return Err("brisqueModel: Kernel is read-only".into());
    }
    let value = if steps.len() == 1 {
        value
    } else {
        let current = property(m, &name)?.array(&e.cancel)?;
        Value::from(e.assign_step(
            Some(current),
            &steps[1..],
            value.array(&e.cancel)?,
            false,
            out,
        )?)
    };
    let mut changed = m.clone();
    match name.as_str() {
        "Alpha" => {
            let a = vector("brisqueModel: Alpha", &value)?;
            if a.len() != m.alpha.len() {
                return Err("brisqueModel: Alpha length must match SupportVectors rows".into());
            }
            changed.alpha = a.into();
        }
        "Bias" => changed.bias = scalar("brisqueModel: Bias", &value)?,
        "SupportVectors" => changed.sv = support_vectors(e, &value, m.alpha.len())?.into(),
        "Scale" => changed.scale = scale(&value)?,
        "FeatureRanges" => changed.ranges = ranges(&value)?,
        _ => return Err(format!("brisqueModel: unrecognized property '{name}'")),
    }
    Ok(changed)
}

use crate::engine::objects::{
    ObjExtMember, ObjExtMethod, ObjExtValueAssign, ObjRhs, SharedObjectState,
};

/// The brisqueModel object an argument holds, if any.
pub(in crate::engine) fn brisque_value(
    e: &crate::engine::Engine,
    v: &crate::engine::Value,
) -> Option<std::sync::Arc<Model>> {
    crate::engine::objects::obj_ext::<std::sync::Arc<Model>>(e, v).cloned()
}
/// A new brisqueModel object (a fresh entry: value semantics).
pub(in crate::engine) fn brisque_new(
    e: &mut crate::engine::Engine,
    x: std::sync::Arc<Model>,
) -> crate::Result<crate::engine::Value> {
    crate::engine::objects::obj_new_ext(e, Box::new(x))
}

/// brisqueModel object: value semantics.
impl SharedObjectState for Model {
    fn class_name(&self) -> &'static str {
        "brisqueModel"
    }
    fn bytes(&self) -> usize {
        Model::bytes(self)
    }
    fn equal_shared(&self, other: &Self) -> Option<bool> {
        Some(self == other)
    }
    fn property(
        &self,
        e: &crate::engine::Engine,
        name: &str,
    ) -> crate::Result<crate::engine::Value> {
        let _ = e;
        property(self, name)
    }
    fn member(&self) -> Option<ObjExtMember> {
        Some(brisque_member)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(brisque_method)
    }
    fn value_assign(&self) -> Option<ObjExtValueAssign> {
        Some(brisque_value_assign)
    }
    fn body(&self, e: &crate::engine::Engine) -> String {
        let _ = e;
        Model::body(self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(self.class_name())
    }
    fn value_class(&self) -> Option<&'static str> {
        Some(self.class_name())
    }
}

fn brisque_member(
    e: &mut crate::engine::Engine,
    id: u64,
    name: &str,
    args: Option<&[crate::syntax::Expr]>,
    out: &mut crate::engine::Execution,
) -> crate::Result<crate::engine::Value> {
    let x = crate::engine::objects::obj_ext_any::<std::sync::Arc<Model>>(e, id)
        .cloned()
        .ok_or(crate::engine::objects::PARSER_DELETED)?;
    member(e, &x, name, args, out)
}

fn brisque_method(
    e: &mut crate::engine::Engine,
    _this: &crate::engine::Value,
    id: u64,
    name: &str,
    rest: &[crate::engine::Value],
    _out: &mut crate::engine::Execution,
) -> crate::Result<Option<Option<crate::engine::Value>>> {
    let Some(x) = crate::engine::objects::obj_ext_any::<std::sync::Arc<Model>>(e, id).cloned()
    else {
        return Ok(None);
    };
    Ok(object_method(e, &x, name, rest)?.map(Some))
}

fn brisque_value_assign(
    e: &mut crate::engine::Engine,
    id: u64,
    steps: &[crate::syntax::PathStep],
    rhs: ObjRhs<'_>,
    out: &mut crate::engine::Execution,
) -> crate::Result<Option<crate::engine::Value>> {
    let Some(x) = crate::engine::objects::obj_ext_any::<std::sync::Arc<Model>>(e, id).cloned()
    else {
        return Ok(None);
    };
    let value = match rhs {
        ObjRhs::Expr(expr) => e.eval(expr, None, out)?,
        ObjRhs::Array(value) => crate::engine::Value::from(value.clone()),
    };
    let changed = assign(e, &x, steps, value, out)?;
    brisque_new(e, std::sync::Arc::new(changed)).map(Some)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_brisque` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_brisque};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_brisque::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        return image_brisque::call(engine, name, &values, count, out).map(Some);
    }
    Ok(None)
}

/// `graphics_call_with_line_defaults` object query pre-hook for `brisqueModel`.
pub fn object_call_hook(
    engine: &mut super::Engine,
    name: &str,
    args: &[super::Value],
    out: &mut super::Execution,
) -> crate::Result<Option<super::Value>> {
    if matches!(
        name,
        "isprop" | "ismethod" | "properties" | "methods" | "fieldnames"
    ) && args
        .first()
        .is_some_and(|v| brisque_value(engine, v).is_some())
        && engine.resolve_function(name)?.is_none()
    {
        return engine
            .obj_call(name, args, out)?
            .ok_or_else(|| format!("brisqueModel: invalid {name} query"))
            .map(Some);
    }
    Ok(None)
}
