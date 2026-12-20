//! NIQE (Mittal, Soundararajan & Bovik, SPL 2013) and PIQE (Venkatanath
//! et al., NCC 2015). Clean-room equations; no MathWorks implementation.
//! Independent NumPy/SciPy reference: tool/refs/image/image_niqe.py.
//! The LIVE pristine model and its permissive notice are in assets/image/models.
use super::files_more::FilesMoreExt;
use super::image_basic::{self as basic, Kind};
use super::image_color::{arity, nums, pairs, scalar};
use super::{Engine, Execution, Value};
use crate::syntax::{Expr, PathStep};
use crate::{Array, CellArray, CharacterRow, LogicalMatrix, Matrix, NumericClass, Result};
use nalgebra::{DMatrix, DVector};
use std::path::Path;
use std::sync::{Arc, OnceLock};

const F: usize = 36;
const MAX_PIXELS: usize = 4_194_304;
const MAX_BLOCKS: usize = 65_536;
const MAX_IMAGES: usize = 4096;
const PROPERTIES: [&str; 4] = ["Mean", "Covariance", "BlockSize", "SharpnessThreshold"];
type Cov = DMatrix<f64>;
type Mean = DVector<f64>;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Model {
    mean: Mean,
    cov: Cov,
    block: [usize; 2],
    threshold: f64,
}

/// Immutable objects: assigning a model or datastore shares its storage.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Object {
    Model(Model),
    Datastore(Vec<String>),
}
impl Object {
    pub(super) fn class(&self) -> &'static str {
        match self {
            Self::Model(_) => "niqeModel",
            Self::Datastore(_) => "matlab.io.datastore.ImageDatastore",
        }
    }
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + match self {
                Self::Model(_) => (F + F * F) * 8,
                Self::Datastore(files) => files
                    .iter()
                    .map(|s| s.len() + std::mem::size_of::<String>())
                    .sum(),
            }
    }
    pub(super) fn body(&self) -> String {
        match self {
            Self::Model(m) => format!(
                "  niqeModel with properties:\n    Mean: [1x36 double]\n    Covariance: [36x36 double]\n    BlockSize: [{} {}]\n    SharpnessThreshold: {}\n",
                m.block[0], m.block[1], m.threshold
            ),
            Self::Datastore(files) => format!(
                "  ImageDatastore with properties:\n    Files: [{}x1 cell]\n",
                files.len()
            ),
        }
    }
}

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "niqe" | "niqeModel" | "fitniqe" | "piqe" | "imageDatastore"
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
    if count > if name == "piqe" { 4 } else { 1 } {
        return Err(format!("{name}: too many output arguments"));
    }
    let mut result = match name {
        "niqeModel" => vec![niqe_new(e, Object::Model(construct(a)?))?],
        "imageDatastore" => vec![datastore(e, a)?],
        "fitniqe" => vec![fit(e, a, out)?],
        "niqe" => {
            arity(name, a, 1, 2)?;
            let object = match a.get(1) {
                Some(v) => niqe_value(e, v).ok_or("niqe: model must be a niqeModel object")?,
                None => Arc::new(Object::Model(default_model().clone())),
            };
            let Object::Model(m) = object.as_ref() else {
                return Err("niqe: model must be a niqeModel object".into());
            };
            let (h, w, image) = gray(e, name, &a[0])?;
            // Paper section II-E: do not reject blurry blocks when evaluating.
            let features = features(e, name, image, h, w, m.block, None)?;
            let stats = statistics(e, &features)?;
            let d = &m.mean - stats.0;
            let c = &m.cov * 0.5 + stats.1 * 0.5;
            let scale = c.amax().max(f64::MIN_POSITIVE);
            // Solve by SVD; this also defines the distance for singular fitted models.
            // Never form an inverse. The relative cutoff matches numpy.linalg.pinv.
            let svd = (c / scale)
                .try_svd(true, true, f64::EPSILON, 1000)
                .ok_or("niqe: Gaussian distance SVD did not converge")?;
            let tol = svd.singular_values.max() * 1e-12;
            let x = svd
                .solve(&(&d / scale), tol.max(f64::MIN_POSITIVE))
                .map_err(|_| "niqe: Gaussian distance solve failed")?;
            let squared = d.dot(&x);
            if !squared.is_finite() {
                return Err("niqe: Gaussian distance exceeds the finite numeric range".into());
            }
            vec![num(squared.max(0.).sqrt())]
        }
        "piqe" => {
            arity(name, a, 1, 1)?;
            piqe(e, &a[0], count)?
        }
        _ => unreachable!(),
    };
    e.check_cancel()?;
    result.truncate(count.max(1));
    Ok(result)
}
fn num(x: f64) -> Value {
    Value::Matrix(Matrix::scalar(x))
}
fn row(x: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        1,
        x.len(),
        x.to_vec(),
    )?))
}
fn default_model() -> &'static Model {
    static M: OnceLock<Model> = OnceLock::new();
    M.get_or_init(|| {
        #[derive(serde::Deserialize)]
        struct Params {
            mean: Vec<f64>,
            covariance: Vec<f64>,
        }
        let p: Params = serde_json::from_str(include_str!(
            "../../../../assets/image/models/niqe_image_params.json"
        ))
        .expect("bundled pristine NIQE parameters");
        Model {
            mean: Mean::from_column_slice(&p.mean),
            cov: Cov::from_column_slice(F, F, &p.covariance),
            block: [96, 96],
            threshold: 0.,
        }
    })
}
fn block_size(who: &str, v: &Value) -> Result<[usize; 2]> {
    let x = nums(who, v)?;
    if v.dims().as_ref() != [1, 2]
        || x.len() != 2
        || x.iter()
            .any(|x| !x.is_finite() || *x < 2. || *x > 2048. || x % 2. != 0.)
    {
        return Err(format!(
            "{who}: BlockSize must be a 2-element row vector of positive even integers (maximum 2048)"
        ));
    }
    Ok([x[0] as usize, x[1] as usize])
}
fn threshold(who: &str, v: &Value) -> Result<f64> {
    let x = scalar(who, v)?;
    if !(0. ..=1.).contains(&x) {
        return Err(format!(
            "{who}: SharpnessThreshold must be a scalar in [0,1]"
        ));
    }
    Ok(x)
}
fn mean(v: &Value) -> Result<Mean> {
    if v.dims().as_ref() != [1, F]
        || matches!(v, Value::Logical(_) | Value::Container(Array::Logical(_)))
    {
        return Err("niqeModel: Mean must be a finite 36-element numeric row vector".into());
    }
    let x = nums("niqeModel", v)?;
    if x.len() != F || x.iter().any(|x| !x.is_finite()) {
        return Err("niqeModel: Mean must be a finite 36-element numeric row vector".into());
    }
    Ok(Mean::from_column_slice(&x))
}
fn covariance(v: &Value) -> Result<Cov> {
    if v.dims().as_ref() != [F, F]
        || matches!(v, Value::Logical(_) | Value::Container(Array::Logical(_)))
    {
        return Err("niqeModel: Covariance must be a finite 36-by-36 numeric matrix".into());
    }
    let x = nums("niqeModel", v)?;
    if x.len() != F * F || x.iter().any(|x| !x.is_finite()) {
        return Err("niqeModel: Covariance must be a finite 36-by-36 numeric matrix".into());
    }
    let c = Cov::from_column_slice(F, F, &x);
    let scale = c.amax().max(f64::MIN_POSITIVE);
    let scaled = &c / scale;
    if (&scaled - scaled.transpose()).amax() > 1e-10
        || scaled.symmetric_eigen().eigenvalues.min() < -1e-10
    {
        return Err("niqeModel: Covariance must be symmetric positive semidefinite".into());
    }
    Ok(&c * 0.5 + c.transpose() * 0.5)
}
fn construct(a: &[Value]) -> Result<Model> {
    if a.is_empty() {
        return Ok(default_model().clone());
    }
    if a.len() != 4 {
        return Err(
            "niqeModel: expected zero inputs or (mean,covariance,blockSize,sharpnessThreshold)"
                .into(),
        );
    }
    Ok(Model {
        mean: mean(&a[0])?,
        cov: covariance(&a[1])?,
        block: block_size("niqeModel", &a[2])?,
        threshold: threshold("niqeModel", &a[3])?,
    })
}

pub(super) fn property(e: &Engine, o: &Object, name: &str) -> Result<Value> {
    match (o, name) {
        (Object::Model(m), "Mean") => row(m.mean.as_slice()),
        (Object::Model(m), "Covariance") => Ok(Value::Matrix(Matrix::from_column_vec(
            F,
            F,
            m.cov.as_slice().to_vec(),
        )?)),
        (Object::Model(m), "BlockSize") => row(&[m.block[0] as f64, m.block[1] as f64]),
        (Object::Model(m), "SharpnessThreshold") => Ok(num(m.threshold)),
        (Object::Datastore(files), "Files") => strings(e, files),
        _ => Err(format!("{}: unrecognized property '{name}'", o.class())),
    }
}
fn strings(e: &Engine, names: &[String]) -> Result<Value> {
    let values = names
        .iter()
        .map(|s| CharacterRow::from_text(s, &e.cancel).map(|c| Arc::new(Array::Character(c))))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        names.len(),
        1,
        values,
        &e.cancel,
    )?)))
}
pub(super) fn object_method(
    e: &Engine,
    o: &Object,
    name: &str,
    rest: &[Value],
) -> Result<Option<Value>> {
    if matches!(name, "isa" | "isprop") {
        let [kind] = rest else {
            return Err(format!("{name}: expected an object and a name"));
        };
        let kind = basic::text(e, kind).ok_or_else(|| format!("{name}: expected a text name"))?;
        let yes = if name == "isa" {
            kind == o.class() || (matches!(o, Object::Datastore(_)) && kind == "handle")
        } else {
            match o {
                Object::Model(_) => PROPERTIES.contains(&kind.as_str()),
                Object::Datastore(_) => kind == "Files",
            }
        };
        return Ok(Some(Value::Logical(LogicalMatrix::scalar(yes))));
    }
    if name == "delete" && matches!(o, Object::Model(_)) {
        return Err("niqeModel: delete is not supported for this value object".into());
    }
    if rest.is_empty() && matches!(name, "properties" | "fieldnames" | "methods") {
        let names: Vec<String> = if name == "methods" {
            vec![]
        } else {
            match o {
                Object::Model(_) => PROPERTIES.iter().map(|s| s.to_string()).collect(),
                Object::Datastore(_) => vec!["Files".into()],
            }
        };
        return Ok(Some(strings(e, &names)?));
    }
    Ok(None)
}
pub(super) fn member(
    e: &mut Engine,
    o: &Object,
    name: &str,
    args: Option<&[Expr]>,
    out: &mut Execution,
) -> Result<Value> {
    let v = property(e, o, name)?;
    match args {
        Some(args) if !args.is_empty() => e.index_value(v, args, out),
        _ => Ok(v),
    }
}
pub(super) fn assign(
    e: &mut Engine,
    o: &Object,
    steps: &[PathStep],
    value: Value,
    out: &mut Execution,
) -> Result<Object> {
    let name = match steps.first() {
        Some(PathStep::Field(n)) => n.clone(),
        Some(PathStep::Dynamic(expr)) => e.dynamic_field_name(expr, out)?,
        _ => return Err("niqeModel: use property assignment".into()),
    };
    let Object::Model(m) = o else {
        return Err("imageDatastore: Files is read-only".into());
    };
    let value = if steps.len() == 1 {
        value
    } else {
        let current = property(e, o, &name)?.array(&e.cancel)?;
        Value::from(e.assign_step(
            Some(current),
            &steps[1..],
            value.array(&e.cancel)?,
            false,
            out,
        )?)
    };
    let mut m = m.clone();
    match name.as_str() {
        "Mean" => m.mean = mean(&value)?,
        "Covariance" => m.cov = covariance(&value)?,
        "BlockSize" => m.block = block_size("niqeModel", &value)?,
        "SharpnessThreshold" => m.threshold = threshold("niqeModel", &value)?,
        _ => return Err(format!("niqeModel: unrecognized property '{name}'")),
    }
    Ok(Object::Model(m))
}

fn admit(e: &Engine, who: &str, pixels: usize, blocks: usize) -> Result<()> {
    if pixels > MAX_PIXELS || blocks > MAX_BLOCKS {
        return Err(format!(
            "{who}: work limit exceeded (4194304 pixels, 65536 blocks)"
        ));
    }
    // Peak includes image conversion, convolution scratch, two scales, block
    // features and optional masks. Check before allocating any working image.
    if pixels
        .saturating_mul(10)
        .saturating_add(blocks.saturating_mul(F + 1))
        > super::limits::memory_units(&e.limits)
    {
        return Err(super::limits::memory_error(who, &e.limits));
    }
    Ok(())
}
fn gray(e: &Engine, who: &str, v: &Value) -> Result<(usize, usize, Vec<f64>)> {
    let d = v.dims();
    let n = d
        .iter()
        .try_fold(1usize, |n, x| n.checked_mul(*x))
        .unwrap_or(usize::MAX);
    admit(e, who, n, 0)?;
    let image = basic::image(e, who, v)?;
    if image.h == 0 || image.w == 0 || !matches!(image.c, 1 | 3) {
        return Err(format!(
            "{who}: expected a nonempty 2-D grayscale or RGB image"
        ));
    }
    let (offset, scale) = match image.kind {
        Kind::Double | Kind::Typed(NumericClass::Single) => (0., 255.),
        Kind::Typed(NumericClass::Uint8) => (0., 1.),
        Kind::Typed(NumericClass::Uint16) => (0., 255. / 65535.),
        Kind::Typed(NumericClass::Int16) => (32768., 255. / 65535.),
        _ => {
            return Err(format!(
                "{who}: image class must be single, double, int16, uint8, or uint16"
            ));
        }
    };
    if image.data.iter().any(|x| !x.is_finite()) {
        return Err(format!("{who}: image must contain only finite values"));
    }
    if scale == 255. && image.data.iter().any(|x| !(0. ..=1.).contains(x)) {
        return Err(format!(
            "{who}: floating-point image values must be in [0,1]"
        ));
    }
    let len = image.h * image.w;
    let mut result = vec![0.; len];
    for (i, dest) in result.iter_mut().enumerate() {
        if i % 65536 == 0 {
            e.check_cancel()?;
        }
        let x = if image.c == 1 {
            image.data[i]
        } else {
            0.298936021293775 * image.data[i]
                + 0.587043074451121 * image.data[i + len]
                + 0.114020904255103 * image.data[i + 2 * len]
        };
        *dest = (x + offset) * scale;
    }
    Ok((image.h, image.w, result))
}

/// Replicate-boundary separable 7-tap Gaussian, sigma = 7/6.
fn gaussian(e: &Engine, image: &[f64], h: usize, w: usize, square: bool) -> Result<Vec<f64>> {
    let g: [f64; 7] = std::array::from_fn(|k| (-((k as f64 - 3.) / (7. / 6.)).powi(2) / 2.).exp());
    let sum: f64 = g.iter().sum();
    let g = g.map(|x| x / sum);
    let mut tmp = vec![0.; h * w];
    let mut dest = vec![0.; h * w];
    for c in 0..w {
        if c % 16 == 0 {
            e.check_cancel()?;
        }
        for r in 0..h {
            tmp[r + c * h] = g
                .iter()
                .enumerate()
                .map(|(k, a)| {
                    let rr = (r as isize + k as isize - 3).clamp(0, h as isize - 1) as usize;
                    let x = image[rr + c * h];
                    a * if square { x * x } else { x }
                })
                .sum();
        }
    }
    for c in 0..w {
        if c % 16 == 0 {
            e.check_cancel()?;
        }
        for r in 0..h {
            dest[r + c * h] = g
                .iter()
                .enumerate()
                .map(|(k, a)| {
                    let cc = (c as isize + k as isize - 3).clamp(0, w as isize - 1) as usize;
                    a * tmp[r + cc * h]
                })
                .sum();
        }
    }
    Ok(dest)
}
fn mscn(e: &Engine, image: &[f64], h: usize, w: usize) -> Result<(Vec<f64>, Vec<f64>)> {
    let mu = gaussian(e, image, h, w, false)?;
    let mut sigma = gaussian(e, image, h, w, true)?;
    let mut coeff = vec![0.; h * w];
    for i in 0..h * w {
        if i % 65536 == 0 {
            e.check_cancel()?;
        }
        sigma[i] = (sigma[i] - mu[i] * mu[i]).abs().sqrt();
        coeff[i] = (image[i] - mu[i]) / (sigma[i] + 1.);
    }
    Ok((coeff, sigma))
}
fn symmetric(i: isize, n: usize) -> usize {
    let q = i.rem_euclid((2 * n) as isize) as usize;
    if q < n { q } else { 2 * n - 1 - q }
}
fn half(e: &Engine, image: &[f64], h: usize, w: usize) -> Result<Vec<f64>> {
    // Keys cubic, a=-0.5, expanded for antialiasing at scale 1/2.
    const K: [f64; 8] = [
        -0.01171875,
        -0.03515625,
        0.11328125,
        0.43359375,
        0.43359375,
        0.11328125,
        -0.03515625,
        -0.01171875,
    ];
    let mut tmp = vec![0.; h / 2 * w];
    for c in 0..w {
        if c % 16 == 0 {
            e.check_cancel()?;
        }
        for r in 0..h / 2 {
            tmp[r + c * (h / 2)] = K
                .iter()
                .enumerate()
                .map(|(k, a)| a * image[symmetric(2 * r as isize + k as isize - 3, h) + c * h])
                .sum();
        }
    }
    let mut dest = vec![0.; h / 2 * (w / 2)];
    for c in 0..w / 2 {
        if c % 16 == 0 {
            e.check_cancel()?;
        }
        for r in 0..h / 2 {
            dest[r + c * (h / 2)] = K
                .iter()
                .enumerate()
                .map(|(k, a)| a * tmp[r + symmetric(2 * c as isize + k as isize - 3, w) * (h / 2)])
                .sum();
        }
    }
    Ok(dest)
}

struct Shape {
    alpha: f64,
    ratio: f64,
    scale: f64,
    eta: f64,
}
fn shapes() -> &'static [Shape] {
    static TABLE: OnceLock<Vec<Shape>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (200..=10_000)
            .map(|i| {
                let alpha = i as f64 / 1000.;
                let g1 = libm::tgamma(1. / alpha);
                let g2 = libm::tgamma(2. / alpha);
                let g3 = libm::tgamma(3. / alpha);
                Shape {
                    alpha,
                    ratio: g2 * g2 / (g1 * g3),
                    scale: (g1 / g3).sqrt(),
                    eta: g2 / g1,
                }
            })
            .collect()
    })
}
fn aggd(x: &[f64]) -> [f64; 4] {
    let (mut l, mut r, mut nl, mut nr, mut abs, mut sq) = (0., 0., 0usize, 0usize, 0., 0.);
    for &v in x {
        abs += v.abs();
        sq += v * v;
        if v < 0. {
            l += v * v;
            nl += 1;
        }
        if v > 0. {
            r += v * v;
            nr += 1;
        }
    }
    if sq == 0. {
        return [0.2, 0., 0., 0.];
    }
    l = (l / nl.max(1) as f64).sqrt();
    r = (r / nr.max(1) as f64).sqrt();
    // Stable moment normalization, including one-sided distributions.
    let t = (abs / x.len() as f64).powi(2) / (sq / x.len() as f64)
        * ((l.powi(3) + r.powi(3)) * (l + r))
        / (l * l + r * r).powi(2);
    let table = shapes();
    let index = table.partition_point(|s| s.ratio < t);
    let i = if index == 0 || index == table.len() {
        index.saturating_sub(1)
    } else if (table[index - 1].ratio - t).abs() <= (table[index].ratio - t).abs() {
        index - 1
    } else {
        index
    };
    let s = &table[i];
    let (bl, br) = (l * s.scale, r * s.scale);
    [s.alpha, (br - bl) * s.eta, bl, br]
}
fn patch_features(e: &Engine, x: &[f64], h: usize, w: usize) -> Result<[f64; 18]> {
    let mut f = [0.; 18];
    let p = aggd(x);
    f[0] = p[0];
    f[1] = (p[2] + p[3]) / 2.;
    let mut product = vec![0.; h * w];
    for (i, (dr, dc)) in [(0, 1), (1, 0), (1, 1), (1, -1)].iter().enumerate() {
        for c in 0..w {
            if c % 16 == 0 {
                e.check_cancel()?;
            }
            for r in 0..h {
                let rr = (r as isize + dr).rem_euclid(h as isize) as usize;
                let cc = (c as isize + dc).rem_euclid(w as isize) as usize;
                product[r + c * h] = x[r + c * h] * x[rr + cc * h];
            }
        }
        f[2 + i * 4..6 + i * 4].copy_from_slice(&aggd(&product));
    }
    Ok(f)
}
fn features(
    e: &Engine,
    who: &str,
    image: Vec<f64>,
    h: usize,
    w: usize,
    b: [usize; 2],
    sharp: Option<f64>,
) -> Result<Vec<[f64; F]>> {
    let original_h = h;
    let (nr, nc) = (h / b[0], w / b[1]);
    if nr == 0 || nc == 0 {
        return Err(format!(
            "{who}: image must be at least {}-by-{} pixels",
            b[0], b[1]
        ));
    }
    let (h, w) = (nr * b[0], nc * b[1]);
    admit(e, who, h * w, nr * nc)?;
    // Crop incomplete bottom/right blocks before both scale convolutions.
    let image = if image.len() == h * w && original_h == h {
        image
    } else {
        let mut cropped = vec![0.; h * w];
        for c in 0..w {
            if c % 16 == 0 {
                e.check_cancel()?;
            }
            cropped[c * h..(c + 1) * h].copy_from_slice(&image[c * original_h..c * original_h + h]);
        }
        cropped
    };
    features_cropped(e, image, h, w, b, sharp)
}
fn features_cropped(
    e: &Engine,
    image: Vec<f64>,
    h: usize,
    w: usize,
    b: [usize; 2],
    sharp: Option<f64>,
) -> Result<Vec<[f64; F]>> {
    let (nr, nc) = (h / b[0], w / b[1]);
    let mut result = vec![[0.; F]; nr * nc];
    let mut sharpness = vec![0.; nr * nc];
    let mut pixels = image;
    for scale in 0..2 {
        let (hs, ws) = (h >> scale, w >> scale);
        let (bh, bw) = (b[0] >> scale, b[1] >> scale);
        let (coeff, sigma) = mscn(e, &pixels, hs, ws)?;
        let mut patch = vec![0.; bh * bw];
        for c in 0..nc {
            for r in 0..nr {
                e.check_cancel()?;
                let index = r + c * nr;
                for pc in 0..bw {
                    for pr in 0..bh {
                        let at = r * bh + pr + (c * bw + pc) * hs;
                        patch[pr + pc * bh] = coeff[at];
                        if scale == 0 {
                            sharpness[index] += sigma[at] / (bh * bw) as f64;
                        }
                    }
                }
                result[index][scale * 18..(scale + 1) * 18]
                    .copy_from_slice(&patch_features(e, &patch, bh, bw)?);
            }
        }
        if scale == 0 {
            pixels = half(e, &pixels, hs, ws)?;
        }
    }
    if let Some(t) = sharp {
        let max = sharpness.iter().copied().fold(0., f64::max);
        result = result
            .into_iter()
            .zip(sharpness)
            .filter_map(|(x, s)| (s > t * max).then_some(x))
            .collect();
    }
    if result.is_empty() {
        return Err("fitniqe: no blocks pass SharpnessThreshold".into());
    }
    Ok(result)
}
fn statistics(e: &Engine, features: &[[f64; F]]) -> Result<(Mean, Cov)> {
    if features.is_empty() {
        return Err("niqe: no valid feature blocks".into());
    }
    let mut mean = Mean::zeros(F);
    for f in features {
        mean += Mean::from_column_slice(f);
    }
    mean /= features.len() as f64;
    let mut cov = Cov::zeros(F, F);
    for (i, f) in features.iter().enumerate() {
        if i % 32 == 0 {
            e.check_cancel()?;
        }
        let d = Mean::from_column_slice(f) - &mean;
        cov += &d * d.transpose();
    }
    cov /= features.len().saturating_sub(1).max(1) as f64;
    Ok((mean, cov))
}

fn fit(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    arity("fitniqe", a, 1, 5)?;
    let (mut block, mut threshold_value) = ([96, 96], 0.);
    for (n, v) in pairs(e, "fitniqe", &a[1..])? {
        match n.as_str() {
            "blocksize" => block = block_size("fitniqe", v)?,
            "sharpnessthreshold" => threshold_value = threshold("fitniqe", v)?,
            _ => return Err(format!("fitniqe: unknown option '{n}'")),
        }
    }
    let images: Vec<Value> = if let Some(o) = niqe_value(e, &a[0]) {
        let Object::Datastore(files) = o.as_ref() else {
            return Err("fitniqe: expected an ImageDatastore or a nonempty cell array of images or filenames".into());
        };
        files.iter().cloned().map(Value::Text).collect()
    } else if let Value::Container(Array::Cell(c)) = &a[0] {
        if c.len() > MAX_IMAGES {
            return Err("fitniqe: at most 4096 training images are allowed".into());
        }
        (0..c.len())
            .map(|i| c.get_linear(i).map(|x| Value::from(x.as_ref().clone())))
            .collect::<Result<Vec<_>>>()?
    } else {
        return Err(
            "fitniqe: expected an ImageDatastore or a nonempty cell array of images or filenames"
                .into(),
        );
    };
    if images.is_empty() {
        return Err("fitniqe: training set must not be empty".into());
    }
    let mut all = Vec::new();
    let mut total = 0usize;
    for value in images {
        e.check_cancel()?;
        let value = if let Some(path) = basic::text(e, &value) {
            e.fl2_call("imread", &[Value::Text(path)], out)?
                .ok_or("fitniqe: image reader unavailable")?
        } else {
            value
        };
        let (h, w, image) = gray(e, "fitniqe", &value)?;
        total = total.saturating_add(h * w);
        if total > MAX_PIXELS * 16 {
            return Err("fitniqe: training work limit exceeded (67108864 total pixels)".into());
        }
        let f = features(e, "fitniqe", image, h, w, block, Some(threshold_value))?;
        admit(e, "fitniqe", h * w, all.len() + f.len())?;
        all.extend(f);
    }
    if all.len() < 2 {
        return Err("fitniqe: at least two selected blocks are required to fit covariance".into());
    }
    let (mean, cov) = statistics(e, &all)?;
    niqe_new(
        e,
        Object::Model(Model {
            mean,
            cov,
            block,
            threshold: threshold_value,
        }),
    )
}

fn datastore(e: &mut Engine, a: &[Value]) -> Result<Value> {
    arity("imageDatastore", a, 1, 5)?;
    let mut recursive = false;
    let mut extensions: Vec<String> = [
        "png", "jpg", "jpeg", "tif", "tiff", "bmp", "pgm", "ppm", "pbm",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for (n, v) in pairs(e, "imageDatastore", &a[1..])? {
        match n.as_str() {
            "includesubfolders" => match nums("imageDatastore", v)?.as_slice() {
                [x] if *x == 0. || *x == 1. => recursive = *x == 1.,
                _ => return Err("imageDatastore: IncludeSubfolders must be logical scalar".into()),
            },
            "fileextensions" => {
                extensions = basic::text_list(e, v)
                    .ok_or("imageDatastore: FileExtensions must be text or a cell array of text")?
                    .iter()
                    .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
                    .collect()
            }
            _ => return Err(format!("imageDatastore: option '{n}' is not supported")),
        }
    }
    let locations =
        basic::text_list(e, &a[0]).ok_or("imageDatastore: expected filenames or folders")?;
    if locations.len() > MAX_IMAGES {
        return Err("imageDatastore: at most 4096 locations are allowed".into());
    }
    let mut files = vec![];
    let mut budget = ScanBudget::default();
    for path in locations {
        let path = e.file_path(&path, "")?;
        collect_files(e, &path, recursive, &extensions, &mut files, &mut budget, 0)?;
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        return Err("imageDatastore: no matching image files".into());
    }
    niqe_new(e, Object::Datastore(files))
}
#[derive(Default)]
struct ScanBudget {
    entries: usize,
    path_bytes: usize,
}
fn collect_files(
    e: &Engine,
    path: &Path,
    recursive: bool,
    ext: &[String],
    files: &mut Vec<String>,
    budget: &mut ScanBudget,
    depth: usize,
) -> Result<()> {
    e.check_cancel()?;
    if depth > 32 {
        return Err("imageDatastore: folder nesting limit exceeded".into());
    }
    if files.len() >= MAX_IMAGES {
        return Err("imageDatastore: at most 4096 files are allowed".into());
    }
    if path.is_file() {
        if path.extension().is_some_and(|x| {
            ext.iter()
                .any(|s| s.eq_ignore_ascii_case(&x.to_string_lossy()))
        }) {
            let path = path.to_string_lossy();
            budget.path_bytes = budget.path_bytes.saturating_add(path.len());
            if budget.path_bytes > 1_048_576 {
                return Err("imageDatastore: filename storage limit exceeded (1 MiB)".into());
            }
            files.push(path.into_owned());
        }
    } else if path.is_dir() {
        for entry in std::fs::read_dir(path).map_err(|x| format!("imageDatastore: {x}"))? {
            e.check_cancel()?;
            budget.entries += 1;
            if budget.entries > 16384 {
                return Err("imageDatastore: folder entry limit exceeded".into());
            }
            let entry = entry.map_err(|x| format!("imageDatastore: {x}"))?;
            let ty = entry
                .file_type()
                .map_err(|x| format!("imageDatastore: {x}"))?;
            if ty.is_file() || (recursive && ty.is_dir()) {
                collect_files(e, &entry.path(), recursive, ext, files, budget, depth + 1)?;
            }
        }
    } else {
        return Err(format!(
            "imageDatastore: location '{}' does not exist",
            path.display()
        ));
    }
    Ok(())
}

fn variance(x: &[f64]) -> f64 {
    let m = x.iter().sum::<f64>() / x.len() as f64;
    x.iter().map(|v| (v - m).powi(2)).sum::<f64>() / x.len().saturating_sub(1).max(1) as f64
}
fn piqe(e: &Engine, value: &Value, count: usize) -> Result<Vec<Value>> {
    let (h, w, mut image) = gray(e, "piqe", value)?;
    if h < 16 || w < 16 {
        return Err("piqe: image must be at least 16-by-16 pixels".into());
    }
    // Contrast normalization used for PIQE; zero images remain zero.
    let max = image.iter().copied().fold(0., f64::max);
    if max > 0. {
        for x in &mut image {
            *x = (*x / max * 255.).round();
        }
    }
    let (hp, wp) = (h.div_ceil(16) * 16, w.div_ceil(16) * 16);
    admit(e, "piqe", hp * wp, hp * wp / 256)?;
    let mut padded = vec![0.; hp * wp];
    for c in 0..wp {
        for r in 0..hp {
            padded[r + c * hp] = image[symmetric(r as isize, h) + symmetric(c as isize, w) * h];
        }
    }
    let (coeff, _) = mscn(e, &padded, hp, wp)?;
    let mut masks: Vec<Vec<u8>> = (0..count.saturating_sub(1))
        .map(|_| vec![0; h * w])
        .collect();
    let (mut active, mut distortion) = (0usize, 0.);
    let mut patch = [0.; 256];
    for c in (0..wp).step_by(16) {
        for r in (0..hp).step_by(16) {
            e.check_cancel()?;
            for pc in 0..16 {
                for pr in 0..16 {
                    patch[pr + pc * 16] = coeff[r + pr + (c + pc) * hp];
                }
            }
            let var = variance(&patch);
            let is_active = var > 0.1;
            let (mut artifact, mut noise) = (false, false);
            if is_active {
                active += 1;
                // Forty-four overlapping length-six boundary segments.
                for side in 0..4 {
                    for start in 0..11 {
                        let segment: [f64; 6] = std::array::from_fn(|k| match side {
                            0 => patch[(start + k) * 16],
                            1 => patch[15 + (start + k) * 16],
                            2 => patch[start + k],
                            _ => patch[start + k + 15 * 16],
                        });
                        artifact |= variance(&segment).sqrt() < 0.1;
                    }
                }
                let center: Vec<f64> = (7 * 16..9 * 16).map(|i| patch[i]).collect();
                let surround: Vec<f64> = (0..256)
                    .filter(|i| i / 16 != 7 && i / 16 != 8)
                    .map(|i| patch[i])
                    .collect();
                let (sd, cs, ss) = (
                    var.sqrt(),
                    variance(&center).sqrt(),
                    variance(&surround).sqrt(),
                );
                let ratio = if ss > 0. {
                    cs / ss
                } else if cs > 0. {
                    f64::INFINITY
                } else {
                    0.
                };
                let beta = if ratio.is_infinite() {
                    1.
                } else {
                    (sd - ratio).abs() / sd.max(ratio)
                };
                noise = sd > 2. * beta;
                distortion += match (artifact, noise) {
                    (true, true) => 1.,
                    (true, false) => (1. - var).clamp(0., 1.),
                    (false, true) => var.clamp(0., 1.),
                    _ => 0.,
                };
            }
            for pc in c..(c + 16).min(w) {
                for pr in r..(r + 16).min(h) {
                    for (mask, flag) in masks.iter_mut().zip([is_active, artifact, noise]) {
                        mask[pr + pc * h] = u8::from(flag);
                    }
                }
            }
        }
    }
    let mut result = vec![num(
        (100. * (distortion + 1.) / (active + 1) as f64).clamp(0., 100.)
    )];
    for mask in masks {
        result.push(Value::Logical(LogicalMatrix::from_column_vec(
            h, w, mask, &e.cancel,
        )?));
    }
    Ok(result)
}

use crate::engine::objects::{
    ObjExtAssign, ObjExtMember, ObjExtMethod, ObjExtValueAssign, ObjRhs, SharedObjectState,
};

/// The niqeModel object an argument holds, if any.
pub(in crate::engine) fn niqe_value(
    e: &crate::engine::Engine,
    v: &crate::engine::Value,
) -> Option<std::sync::Arc<Object>> {
    crate::engine::objects::obj_ext::<std::sync::Arc<Object>>(e, v).cloned()
}
/// A new niqeModel object (a fresh entry: value semantics).
pub(in crate::engine) fn niqe_new(
    e: &mut crate::engine::Engine,
    x: Object,
) -> crate::Result<crate::engine::Value> {
    crate::engine::objects::obj_new_ext(e, Box::new(std::sync::Arc::new(x)))
}

/// niqeModel object: value semantics.
impl SharedObjectState for Object {
    fn class_name(&self) -> &'static str {
        Object::class(self)
    }
    fn bytes(&self) -> usize {
        Object::bytes(self)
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
        property(e, self, name)
    }
    fn member(&self) -> Option<ObjExtMember> {
        Some(niqe_member)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(niqe_method)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(niqe_assign_in_place)
    }
    fn value_assign(&self) -> Option<ObjExtValueAssign> {
        Some(niqe_value_assign)
    }
    fn body(&self, e: &crate::engine::Engine) -> String {
        let _ = e;
        Object::body(self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(self.class_name())
    }
    fn value_class(&self) -> Option<&'static str> {
        Some(self.class_name())
    }
}

fn niqe_member(
    e: &mut crate::engine::Engine,
    id: u64,
    name: &str,
    args: Option<&[crate::syntax::Expr]>,
    out: &mut crate::engine::Execution,
) -> crate::Result<crate::engine::Value> {
    let x = crate::engine::objects::obj_ext_any::<std::sync::Arc<Object>>(e, id)
        .cloned()
        .ok_or(crate::engine::objects::PARSER_DELETED)?;
    member(e, &x, name, args, out)
}

fn niqe_method(
    e: &mut crate::engine::Engine,
    _this: &crate::engine::Value,
    id: u64,
    name: &str,
    rest: &[crate::engine::Value],
    _out: &mut crate::engine::Execution,
) -> crate::Result<Option<Option<crate::engine::Value>>> {
    let Some(x) = crate::engine::objects::obj_ext_any::<std::sync::Arc<Object>>(e, id).cloned()
    else {
        return Ok(None);
    };
    Ok(object_method(e, &x, name, rest)?.map(Some))
}

fn niqe_assign_in_place(
    _e: &mut crate::engine::Engine,
    _id: u64,
    _name: &str,
    _steps: &[crate::syntax::PathStep],
    _value: crate::Array,
    _out: &mut crate::engine::Execution,
) -> crate::Result<()> {
    Err("niqeModel: assign changed properties to a variable".into())
}

fn niqe_value_assign(
    e: &mut crate::engine::Engine,
    id: u64,
    steps: &[crate::syntax::PathStep],
    rhs: ObjRhs<'_>,
    out: &mut crate::engine::Execution,
) -> crate::Result<Option<crate::engine::Value>> {
    let Some(x) = crate::engine::objects::obj_ext_any::<std::sync::Arc<Object>>(e, id).cloned()
    else {
        return Ok(None);
    };
    let value = match rhs {
        ObjRhs::Expr(expr) => e.eval(expr, None, out)?,
        ObjRhs::Array(value) => crate::engine::Value::from(value.clone()),
    };
    let changed = assign(e, &x, steps, value, out)?;
    niqe_new(e, changed).map(Some)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_niqe` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_niqe, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_niqe::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_niqe::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}

/// `graphics_call_with_line_defaults` object query pre-hook for `niqeModel`.
pub fn object_call_hook(
    engine: &mut super::Engine,
    name: &str,
    args: &[super::Value],
    out: &mut super::Execution,
) -> crate::Result<Option<super::Value>> {
    if name == "isprop"
        && args
            .first()
            .is_some_and(|v| niqe_value(engine, v).is_some())
        && engine.resolve_function(name)?.is_none()
    {
        return engine
            .obj_call(name, args, out)?
            .ok_or_else(|| "niqeModel: unsupported property query".into())
            .map(Some);
    }
    Ok(None)
}
