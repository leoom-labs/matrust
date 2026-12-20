//! Classic 24-patch ColorChecker value object. Behaviour: public MathWorks
//! documentation; patch data: X-Rite, November 2014, D50/2 degrees, published
//! by BabelColor (ColorChecker24_After_Nov2014.txt). No vendor code is used.
//! Detection is deliberately limited to isolated cross fiducials on a plain
//! background. See the task notes for the geometric sampling convention.
use super::image_basic::{self as basic, Kind};
use super::image_color::{arity, bounded, kind, linearize, nums, pairs, scalar, store, unit};
use super::{Engine, Execution, Value};
use crate::syntax::{Expr, PathStep};
use crate::table_array::{TableArray, TableParts};
use crate::{
    Array, CellArray, CharacterRow, LogicalMatrix, Matrix, NumericClass, Result, StructArray,
};
use nalgebra::{DMatrix, SMatrix, SVector};
use std::sync::Arc;

pub(super) const PROPERTIES: [&str; 6] = [
    "Image",
    "RegistrationPoints",
    "ColorROIs",
    "InputColorSpace",
    "ReferenceLAB",
    "ReferenceLABWhitePoint",
];
const METHODS: [&str; 2] = ["measureColor", "displayChart"];
const COLORS: [&str; 24] = [
    "DarkSkin",
    "LightSkin",
    "BlueSky",
    "Foliage",
    "BlueFlower",
    "BluishGreen",
    "Orange",
    "PurplishBlue",
    "ModerateRed",
    "Purple",
    "YellowGreen",
    "OrangeYellow",
    "Blue",
    "Green",
    "Red",
    "Yellow",
    "Magenta",
    "Cyan",
    "White",
    "Neutral8",
    "Neutral6_5",
    "Neutral5",
    "Neutral3_5",
    "Black",
];
// Numbers only, in row order (the published file uses column order A1..F4).
const LAB: [[f64; 3]; 24] = [
    [37.54, 14.37, 14.92],
    [64.66, 19.27, 17.50],
    [49.32, -3.82, -22.54],
    [43.46, -12.74, 22.72],
    [54.94, 9.61, -24.79],
    [70.48, -32.26, -0.37],
    [62.73, 35.83, 56.50],
    [39.43, 10.75, -45.17],
    [50.57, 48.64, 16.67],
    [30.10, 22.54, -20.87],
    [71.77, -24.13, 58.19],
    [71.51, 18.24, 67.37],
    [28.37, 15.42, -49.80],
    [54.38, -39.72, 32.27],
    [42.43, 51.05, 28.62],
    [81.80, 2.67, 80.41],
    [50.63, 51.28, -14.12],
    [49.57, -29.71, -28.32],
    [95.19, -1.03, 2.93],
    [81.29, -0.57, 0.44],
    [66.89, -0.75, -0.06],
    [50.76, -0.13, 0.14],
    [35.63, -0.46, -0.48],
    [20.64, 0.07, -0.46],
];
type Points = [[f64; 2]; 4];
type Rois = [[usize; 4]; 24]; // zero-based x, y, width, height

#[derive(Clone, Debug)]
pub(super) struct Chart {
    image: Array, // immutable shared storage; assignment never copies pixels
    points: Points,
    rois: Rois,
}
impl Chart {
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.image.retained_bytes()
    }
    pub(super) fn body(&self) -> String {
        format!(
            "  colorChecker with properties:\n    Image: {:?}\n    RegistrationPoints: [4x2 double]\n    ColorROIs: [24x1 struct]\n    InputColorSpace: srgb\n    ReferenceLAB: [24x3 double]\n    ReferenceLABWhitePoint: d50\n",
            self.image.dims()
        )
    }
}

pub fn handles(name: &str) -> bool {
    name == "colorChecker" || METHODS.contains(&name)
}
pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > if name == "measureColor" { 2 } else { 1 } {
        return Err(format!("{name}: too many output arguments"));
    }
    if name == "colorChecker" {
        return Ok(vec![construct(e, a)?]);
    }
    arity(name, a, 1, if name == "measureColor" { 1 } else { 7 })?;
    let c = colorchecker_value(e, &a[0])
        .ok_or_else(|| format!("{name}: expected a colorChecker object"))?;
    if name == "measureColor" {
        measure(e, &c, count, out)
    } else {
        display(e, &c, &a[1..], out)?;
        Ok(vec![Value::Void])
    }
}
fn matrix(rows: usize, cols: usize, data: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(rows, cols, data)?))
}
fn lab_values() -> Result<Value> {
    matrix(
        24,
        3,
        (0..3).flat_map(|k| LAB.iter().map(move |v| v[k])).collect(),
    )
}
fn points_value(p: &Points) -> Result<Value> {
    matrix(
        4,
        2,
        (0..2).flat_map(|k| p.iter().map(move |v| v[k])).collect(),
    )
}
fn boolean(name: &str, v: &Value) -> Result<bool> {
    if !matches!(
        v,
        Value::Matrix(_)
            | Value::Logical(_)
            | Value::Container(Array::Typed(_) | Array::Numeric(_) | Array::Logical(_))
    ) {
        return Err(format!("{name}: expected logical or numeric scalar 0 or 1"));
    }
    let x = scalar(name, v)?;
    if !matches!(x, 0. | 1.) {
        return Err(format!("{name}: expected logical or numeric scalar 0 or 1"));
    }
    Ok(x == 1.)
}
fn points(v: &Value) -> Result<Points> {
    if v.dims().as_ref() != [4, 2]
        || !matches!(v, Value::Matrix(_) | Value::Container(Array::Numeric(_)))
    {
        return Err(
            "colorChecker: RegistrationPoints must be a finite double 4-by-2 matrix".into(),
        );
    }
    let p = nums("RegistrationPoints", v)?;
    if p.iter().any(|x| !x.is_finite()) {
        return Err("colorChecker: RegistrationPoints must be finite".into());
    }
    Ok(std::array::from_fn(|i| [p[i], p[i + 4]]))
}
fn construct(e: &mut Engine, a: &[Value]) -> Result<Value> {
    arity("colorChecker", a, 1, 7)?;
    let d = a[0].dims();
    if d.len() != 3
        || d[2] != 3
        || d[0] < 4
        || d[1] < 6
        || !matches!(a[0], Value::Matrix(_) | Value::Container(Array::Numeric(_)))
            && !matches!(&a[0], Value::Container(Array::Typed(t)) if matches!(t.class(), NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16))
    {
        return Err("colorChecker: Image must be a nonempty RGB image of class single, double, uint8 or uint16".into());
    }
    let len = d
        .iter()
        .try_fold(1usize, |n, &x| n.checked_mul(x))
        .ok_or("colorChecker: dimensions overflow")?;
    basic::admit("colorChecker", d[0], d[1], 3)?;
    bounded(e, "colorChecker", len, 6)?;
    e.preflight_elements(len)?;
    let mut p = None;
    let mut downsample = true;
    let mut sensitivity = 0.6;
    let mut automatic_options = false;
    for (key, v) in pairs(e, "colorChecker", &a[1..])? {
        match key.as_str() {
            "registrationpoints" => p = Some(points(v)?),
            "downsample" => {
                downsample = boolean("Downsample", v)?;
                automatic_options = true;
            }
            "sensitivity" => {
                if !matches!(kind(v), Kind::Double | Kind::Typed(NumericClass::Single)) {
                    return Err(
                        "colorChecker: Sensitivity must be a single or double scalar in [0,1]"
                            .into(),
                    );
                }
                sensitivity = scalar("Sensitivity", v)?;
                if !(0. ..=1.).contains(&sensitivity) {
                    return Err("colorChecker: Sensitivity must be in [0,1]".into());
                }
                automatic_options = true;
            }
            _ => return Err(format!("colorChecker: unsupported option '{key}'")),
        }
    }
    if p.is_some() && automatic_options {
        return Err(
            "colorChecker: Downsample and Sensitivity cannot be specified with RegistrationPoints"
                .into(),
        );
    }
    let data = nums("colorChecker", &a[0])?;
    let k = kind(&a[0]);
    for (i, &x) in data.iter().enumerate() {
        basic::poll(e, i)?;
        if !x.is_finite() || !(0. ..=1.).contains(&unit(k, x)) {
            return Err(
                "colorChecker: image values must be finite and in the class RGB range".into(),
            );
        }
    }
    let p = match p {
        Some(p) => p,
        None => detect(e, &data, d[0], d[1], k, downsample, sensitivity)?,
    };
    let rois = grid(&p, d[0], d[1])?;
    colorchecker_new(
        e,
        Chart {
            image: a[0].clone().array(&e.cancel)?,
            points: p,
            rois,
        },
    )
}

// Map the rectangle [0,6]x[0,4] to the four fiducials by an 8x8 LU solve.
// Do not invert a homography. Reject folds, degenerate and off-image corners.
fn grid(p: &Points, h: usize, w: usize) -> Result<Rois> {
    let err =
        "colorChecker: RegistrationPoints must form a nondegenerate convex chart inside the image";
    let corners = [p[2], p[3], p[0], p[1]]; // TL TR BR BL
    let mut sign = 0.0_f64;
    for i in 0..4 {
        let [x, y] = corners[i];
        if x < 1. || y < 1. || x > w as f64 || y > h as f64 {
            return Err(err.into());
        }
        let q = corners[(i + 1) % 4];
        let r = corners[(i + 2) % 4];
        let cross = (q[0] - x) * (r[1] - q[1]) - (q[1] - y) * (r[0] - q[0]);
        if cross.abs() < 1e-6 || i > 0 && cross.signum() != sign {
            return Err(err.into());
        }
        sign = cross.signum();
    }
    let mut a = SMatrix::<f64, 8, 8>::zeros();
    let mut b = SVector::<f64, 8>::zeros();
    for (i, ([u, v], [x, y])) in [[0., 0.], [6., 0.], [6., 4.], [0., 4.]]
        .into_iter()
        .zip(corners)
        .enumerate()
    {
        a.row_mut(2 * i)
            .copy_from(&nalgebra::RowSVector::<f64, 8>::from_row_slice(&[
                u,
                v,
                1.,
                0.,
                0.,
                0.,
                -x * u,
                -x * v,
            ]));
        a.row_mut(2 * i + 1)
            .copy_from(&nalgebra::RowSVector::<f64, 8>::from_row_slice(&[
                0.,
                0.,
                0.,
                u,
                v,
                1.,
                -y * u,
                -y * v,
            ]));
        b[2 * i] = x;
        b[2 * i + 1] = y;
    }
    let t = a.lu().solve(&b).ok_or(err)?;
    let project = |u: f64, v: f64| -> Result<[f64; 2]> {
        let z = t[6] * u + t[7] * v + 1.;
        if z <= 1e-8 {
            return Err(err.into());
        }
        let q = [
            (t[0] * u + t[1] * v + t[2]) / z,
            (t[3] * u + t[4] * v + t[5]) / z,
        ];
        if q.iter().any(|v| !v.is_finite()) {
            return Err(err.into());
        }
        Ok(q)
    };
    let mut rois = [[0; 4]; 24];
    for (i, roi) in rois.iter_mut().enumerate() {
        let u = (i % 6) as f64 + 0.5;
        let v = (i / 6) as f64 + 0.5;
        let q = project(u, v)?;
        // A conservative square lies inside the projected central half-cell.
        // Its side is half the smaller local grid pitch, at least one pixel.
        let dx = project(u + 0.25, v)?;
        let dy = project(u, v + 0.25)?;
        let side = (2.
            * (dx[0] - q[0])
                .hypot(dx[1] - q[1])
                .min((dy[0] - q[0]).hypot(dy[1] - q[1]))
            + 1e-8)
            .floor()
            .max(1.) as usize;
        let x = (q[0] - (side - 1) as f64 / 2.).round() as usize;
        let y = (q[1] - (side - 1) as f64 / 2.).round() as usize;
        if x == 0 || y == 0 || side > w || side > h || x - 1 > w - side || y - 1 > h - side {
            return Err(err.into());
        }
        *roi = [x - 1, y - 1, side, side];
    }
    Ok(rois)
}

fn not_found() -> String {
    "colorChecker: could not detect a ColorChecker chart; specify RegistrationPoints".into()
}
fn detect(
    e: &mut Engine,
    data: &[f64],
    h: usize,
    w: usize,
    k: Kind,
    downsample: bool,
    sensitivity: f64,
) -> Result<Points> {
    let scale = if downsample {
        (h.min(w) as f64 / 1000.).max(1.)
    } else {
        1.
    };
    let sh = (h as f64 / scale).floor() as usize;
    let sw = (w as f64 / scale).floor() as usize;
    let n = sh.checked_mul(sw).ok_or_else(not_found)?;
    bounded(e, "colorChecker detection", n, 4)?;
    let mut candidates = Vec::new();
    // Search both light-on-dark and dark-on-light crosses. Achromatic masks
    // exclude coloured patches; filled rectangles are rejected by extent.
    for light in [true, false] {
        let mut mask = vec![false; n];
        for (i, b) in mask.iter_mut().enumerate() {
            basic::poll(e, i)?;
            let y = ((i % sh) as f64 * scale).round() as usize;
            let x = ((i / sh) as f64 * scale).round() as usize;
            let rgb: [f64; 3] = std::array::from_fn(|c| unit(k, data[c * h * w + x * h + y]));
            let lo = rgb.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = rgb.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            *b = hi - lo < 0.12
                && if light {
                    lo > 0.88 - 0.20 * sensitivity
                } else {
                    hi < 0.12 + 0.20 * sensitivity
                };
        }
        let mut stack = Vec::new();
        let mut work = 0;
        for seed in 0..n {
            basic::poll(e, seed)?;
            if !mask[seed] {
                continue;
            }
            mask[seed] = false;
            stack.push(seed);
            let (mut minx, mut miny, mut maxx, mut maxy) = (sw, sh, 0, 0);
            let (mut sx, mut sy, mut area) = (0., 0., 0usize);
            while let Some(i) = stack.pop() {
                work += 1;
                basic::poll(e, work)?;
                let x = i / sh;
                let y = i % sh;
                minx = minx.min(x);
                maxx = maxx.max(x);
                miny = miny.min(y);
                maxy = maxy.max(y);
                sx += x as f64;
                sy += y as f64;
                area += 1;
                for j in [
                    if x > 0 { Some(i - sh) } else { None },
                    if x + 1 < sw { Some(i + sh) } else { None },
                    if y > 0 { Some(i - 1) } else { None },
                    if y + 1 < sh { Some(i + 1) } else { None },
                ]
                .into_iter()
                .flatten()
                {
                    if mask[j] {
                        mask[j] = false;
                        stack.push(j);
                    }
                }
            }
            let bw = maxx - minx + 1;
            let bh = maxy - miny + 1;
            let extent = area as f64 / (bw * bh) as f64;
            if area >= 5
                && minx > 0
                && miny > 0
                && maxx + 1 < sw
                && maxy + 1 < sh
                && bw >= 3
                && bh >= 3
                && (0.5..=2.).contains(&(bw as f64 / bh as f64))
                && (0.18..=0.78).contains(&extent)
            {
                candidates.push([sx / area as f64 * scale + 1., sy / area as f64 * scale + 1.]);
                if candidates.len() > 16 {
                    return Err(not_found());
                }
            }
        }
    }
    if candidates.len() < 4 {
        return Err(not_found());
    }
    let mut out = Execution::default();
    let reference = reference_rgb(e, &mut out)?;
    let mut best = None;
    let mut score_best = 0.04; // mean squared RGB error; rejects unrelated crosses
    for a in 0..candidates.len() {
        for b in a + 1..candidates.len() {
            for c in b + 1..candidates.len() {
                for d in c + 1..candidates.len() {
                    e.check_cancel()?;
                    let mut q = [candidates[a], candidates[b], candidates[c], candidates[d]];
                    let center = [
                        q.iter().map(|p| p[0]).sum::<f64>() / 4.,
                        q.iter().map(|p| p[1]).sum::<f64>() / 4.,
                    ];
                    q.sort_by(|a, b| {
                        (a[1] - center[1])
                            .atan2(a[0] - center[0])
                            .total_cmp(&(b[1] - center[1]).atan2(b[0] - center[0]))
                    });
                    for flip in [false, true] {
                        for start in 0..4 {
                            let p: Points = std::array::from_fn(|i| {
                                q[(start + if flip { 4 - i } else { i }) % 4]
                            });
                            let Ok(rois) = grid(&p, h, w) else { continue };
                            // Centre samples suffice for orientation; full means are measured later.
                            let mut score = 0.;
                            for (i, r) in rois.iter().enumerate() {
                                let offset = (r[0] + r[2] / 2) * h + r[1] + r[3] / 2;
                                for channel in 0..3 {
                                    score += (unit(k, data[channel * h * w + offset])
                                        - reference[channel * 24 + i])
                                        .powi(2);
                                }
                            }
                            score /= 72.;
                            if score < score_best {
                                score_best = score;
                                best = Some(p);
                            }
                        }
                    }
                }
            }
        }
    }
    best.ok_or_else(not_found)
}

pub(super) fn property(e: &Engine, c: &Chart, name: &str) -> Result<Value> {
    match name {
        "Image" => Ok(Value::from(c.image.clone())),
        "RegistrationPoints" => points_value(&c.points),
        "InputColorSpace" => Ok(Value::Text("srgb".into())),
        "ReferenceLAB" => lab_values(),
        "ReferenceLABWhitePoint" => Ok(Value::Text("d50".into())),
        "ColorROIs" => {
            let dims = c.image.dims();
            let h = dims[0];
            let w = dims[1];
            bounded(e, "ColorROIs", h * w * 3, 3)?;
            let data = nums("ColorROIs", &Value::from(c.image.clone()))?;
            let mut slots = Vec::with_capacity(48);
            for &[x, y, rw, rh] in &c.rois {
                e.check_cancel()?;
                slots.push(Arc::new(
                    matrix(
                        1,
                        4,
                        vec![(x + 1) as f64, (y + 1) as f64, rw as f64, rh as f64],
                    )?
                    .array(&e.cancel)?,
                ));
                e.preflight_elements(rw * rh * 3)?;
                let mut pixels = Vec::with_capacity(rw * rh * 3);
                for k in 0..3 {
                    for col in x..x + rw {
                        for row in y..y + rh {
                            basic::poll(e, pixels.len())?;
                            pixels.push(data[k * h * w + col * h + row]);
                        }
                    }
                }
                slots.push(Arc::new(
                    store(e, &[rh, rw, 3], pixels, kind(&Value::from(c.image.clone())))?
                        .array(&e.cancel)?,
                ));
            }
            Ok(Value::Container(Array::Struct(StructArray::from_slots(
                24,
                1,
                vec!["ROI".into(), "ROIIntensity".into()],
                slots,
                &e.cancel,
            )?)))
        }
        _ => Err(format!("colorChecker: unrecognized property '{name}'")),
    }
}

fn reference_rgb(e: &mut Engine, out: &mut Execution) -> Result<Vec<f64>> {
    let a = [
        lab_values()?,
        Value::Text("WhitePoint".into()),
        Value::Text("d50".into()),
    ];
    let rgb = super::image_color::call(e, "lab2rgb", &a, 1, out)?.remove(0);
    nums("measureColor", &rgb)
}
fn measure(e: &mut Engine, c: &Chart, count: usize, out: &mut Execution) -> Result<Vec<Value>> {
    let dims = c.image.dims();
    let h = dims[0];
    let w = dims[1];
    let image = Value::from(c.image.clone());
    bounded(e, "measureColor", h * w * 3, 3)?;
    let data = nums("measureColor", &image)?;
    let k = kind(&image);
    let mut means = vec![0.; 72];
    let mut work = 0;
    for (i, &[x, y, rw, rh]) in c.rois.iter().enumerate() {
        for channel in 0..3 {
            let mut sum = 0.;
            for col in x..x + rw {
                for row in y..y + rh {
                    basic::poll(e, work)?;
                    work += 1;
                    sum += data[channel * h * w + col * h + row];
                }
            }
            means[channel * 24 + i] = sum / (rw * rh) as f64;
        }
    }
    // The documented table preserves integer/single classes, including rounding
    // integer means. Colour calculations use those same table measurements.
    let measured = store(e, &[24, 3], means, k)?;
    let means = nums("measureColor", &measured)?;
    let lab = super::image_color::call(
        e,
        "rgb2lab",
        &[
            measured,
            Value::Text("WhitePoint".into()),
            Value::Text("d50".into()),
        ],
        1,
        out,
    )?
    .remove(0);
    let delta = super::image_color_diff::call(
        e,
        "deltaE",
        &[
            lab,
            lab_values()?,
            Value::Text("isInputLab".into()),
            Value::Logical(LogicalMatrix::scalar(true)),
        ],
        1,
        out,
    )?
    .remove(0);
    let mut columns = vec![matrix(24, 1, (1..=24).map(|i| i as f64).collect())?.array(&e.cancel)?];
    columns.push(Array::Cell(CellArray::from_shared(
        24,
        1,
        COLORS
            .iter()
            .map(|s| CharacterRow::from_text(s, &e.cancel).map(|v| Arc::new(Array::Character(v))))
            .collect::<Result<Vec<_>>>()?,
        &e.cancel,
    )?));
    for channel in 0..3 {
        columns.push(
            store(
                e,
                &[24, 1],
                means[channel * 24..(channel + 1) * 24].to_vec(),
                k,
            )?
            .array(&e.cancel)?,
        );
    }
    for channel in 0..3 {
        columns.push(matrix(24, 1, LAB.iter().map(|v| v[channel]).collect())?.array(&e.cancel)?);
    }
    columns.push(delta.array(&e.cancel)?);
    let table = TableArray::new(TableParts::new(
        [
            "ROI",
            "Color",
            "Measured_R",
            "Measured_G",
            "Measured_B",
            "Reference_L",
            "Reference_a",
            "Reference_b",
            "Delta_E",
        ]
        .map(String::from)
        .to_vec(),
        columns,
        24,
    ))?;
    let mut result = vec![Value::Container(Array::Table(table))];
    if count > 1 {
        let reference = reference_rgb(e, out)?;
        let design = DMatrix::from_fn(24, 4, |i, j| {
            if j == 3 {
                1.
            } else {
                linearize(unit(k, means[j * 24 + i]), "srgb")
            }
        });
        let target = DMatrix::from_fn(24, 3, |i, j| linearize(reference[j * 24 + i], "srgb"));
        let fit = design
            .svd(true, true)
            .solve(&target, 1e-12)
            .map_err(|_| "measureColor: least squares failed")?;
        result.push(matrix(4, 3, fit.as_slice().to_vec())?);
    }
    e.check_cancel()?;
    Ok(result)
}
fn display(e: &mut Engine, c: &Chart, a: &[Value], out: &mut Execution) -> Result<()> {
    let (mut rois, mut indices, mut registration) = (true, true, true);
    for (key, v) in pairs(e, "displayChart", a)? {
        match key.as_str() {
            "displayrois" | "displaycolorrois" => rois = boolean("displayROIs", v)?,
            "displayroiindex" => indices = boolean("displayROIIndex", v)?,
            "displayregistrationpoints" => registration = boolean("displayRegistrationPoints", v)?,
            _ => return Err(format!("displayChart: unsupported option '{key}'")),
        }
    }
    e.image_draw("imshow", &[Value::from(c.image.clone())], out)?;
    let held = e.figure.as_ref().is_some_and(|f| f.hold);
    e.call("hold", vec![Value::Text("on".into())], out)?;
    let result = (|| {
        if rois {
            for (i, &[x, y, w, h]) in c.rois.iter().enumerate() {
                e.check_cancel()?;
                e.call(
                    "rectangle",
                    vec![
                        Value::Text("Position".into()),
                        matrix(
                            1,
                            4,
                            vec![(x + 1) as f64, (y + 1) as f64, w as f64, h as f64],
                        )?,
                        Value::Text("EdgeColor".into()),
                        Value::Text("b".into()),
                    ],
                    out,
                )?;
                if indices {
                    e.call(
                        "text",
                        vec![
                            Value::Matrix(Matrix::scalar((x + 1) as f64 + w as f64 / 2.)),
                            Value::Matrix(Matrix::scalar((y + 1) as f64 + h as f64 / 2.)),
                            Value::Text((i + 1).to_string()),
                            Value::Text("Color".into()),
                            Value::Text("w".into()),
                        ],
                        out,
                    )?;
                }
            }
        }
        if registration {
            e.call(
                "plot",
                vec![
                    matrix(4, 1, c.points.iter().map(|p| p[0]).collect())?,
                    matrix(4, 1, c.points.iter().map(|p| p[1]).collect())?,
                    Value::Text("rd".into()),
                ],
                out,
            )?;
        }
        Ok(())
    })();
    // Restore hold even on cancellation/failure, without another cancellable call.
    if let Some(f) = e.figure.as_mut() {
        f.hold = held;
        f.axes.hold = held;
    }
    result
}

pub(super) fn object_method(
    e: &mut Engine,
    c: &Chart,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let logical = |b| Ok(Some(Value::Logical(LogicalMatrix::scalar(b))));
    match name {
        "class" if rest.is_empty() => Ok(Some(Value::Text("colorChecker".into()))),
        "isa" if rest.len() == 1 => {
            logical(super::image_color::text(e, name, &rest[0])? == "colorchecker")
        }
        "isobject" if rest.is_empty() => logical(true),
        "isstruct" | "iscell" | "isnumeric" | "ischar" | "islogical" | "isfloat"
            if rest.is_empty() =>
        {
            logical(false)
        }
        "isprop" | "ismethod" if rest.len() == 1 => {
            let n = basic::text(e, &rest[0])
                .ok_or("colorChecker: expected a property or method name")?;
            logical(if name == "isprop" {
                PROPERTIES.contains(&n.as_str())
            } else {
                METHODS.contains(&n.as_str())
            })
        }
        "properties" | "fieldnames" | "methods" if rest.is_empty() => {
            let names = if name == "methods" {
                &METHODS[..]
            } else {
                &PROPERTIES[..]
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
        "measureColor" if rest.is_empty() => Ok(Some(measure(e, c, 1, out)?.remove(0))),
        "displayChart" => {
            display(e, c, rest, out)?;
            Ok(Some(Value::Void))
        }
        _ => Ok(None),
    }
}
pub(super) fn member(
    e: &mut Engine,
    c: &Chart,
    name: &str,
    args: Option<&[Expr]>,
    out: &mut Execution,
) -> Result<Value> {
    if METHODS.contains(&name) {
        let rest = match args {
            Some(args) => e.function_arguments(args, None, out)?,
            None => Vec::new(),
        };
        return object_method(e, c, name, &rest, out)?
            .ok_or_else(|| format!("{name}: invalid arguments"));
    }
    let v = property(e, c, name)?;
    match args {
        Some(args) if !args.is_empty() => e.index_value(v, args, out),
        _ => Ok(v),
    }
}
pub(super) fn assign(
    e: &mut Engine,
    c: &Chart,
    steps: &[PathStep],
    value: Value,
    out: &mut Execution,
) -> Result<Chart> {
    let name = match steps.first() {
        Some(PathStep::Field(n)) => n.clone(),
        Some(PathStep::Dynamic(expr)) => e.dynamic_field_name(expr, out)?,
        _ => return Err("colorChecker: use property assignment".into()),
    };
    if name != "RegistrationPoints" {
        return Err(format!(
            "colorChecker: property '{name}' is read-only or unrecognized"
        ));
    }
    let value = if steps.len() == 1 {
        value
    } else {
        let current = points_value(&c.points)?.array(&e.cancel)?;
        Value::from(e.assign_step(
            Some(current),
            &steps[1..],
            value.array(&e.cancel)?,
            false,
            out,
        )?)
    };
    let points = points(&value)?;
    let dims = c.image.dims();
    let rois = grid(&points, dims[0], dims[1])?;
    Ok(Chart {
        image: c.image.clone(),
        points,
        rois,
    })
}

use crate::engine::objects::{
    ObjExtAssign, ObjExtEqual, ObjExtMember, ObjExtMethod, ObjExtValueAssign, ObjRhs,
    SharedObjectState,
};

/// The colorChecker object an argument holds, if any.
pub(in crate::engine) fn colorchecker_value(
    e: &crate::engine::Engine,
    v: &crate::engine::Value,
) -> Option<std::sync::Arc<Chart>> {
    crate::engine::objects::obj_ext::<std::sync::Arc<Chart>>(e, v).cloned()
}
/// A new colorChecker object (a fresh entry: value semantics).
pub(in crate::engine) fn colorchecker_new(
    e: &mut crate::engine::Engine,
    x: Chart,
) -> crate::Result<crate::engine::Value> {
    crate::engine::objects::obj_new_ext(e, Box::new(std::sync::Arc::new(x)))
}

/// colorChecker object: value semantics.
impl SharedObjectState for Chart {
    fn class_name(&self) -> &'static str {
        "colorChecker"
    }
    fn bytes(&self) -> usize {
        Chart::bytes(self)
    }
    fn equal_engine(&self) -> Option<ObjExtEqual> {
        Some(colorchecker_equal)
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
        Some(colorchecker_member)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(colorchecker_method)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(colorchecker_assign_in_place)
    }
    fn value_assign(&self) -> Option<ObjExtValueAssign> {
        Some(colorchecker_value_assign)
    }
    fn body(&self, e: &crate::engine::Engine) -> String {
        let _ = e;
        Chart::body(self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(self.class_name())
    }
    fn value_class(&self) -> Option<&'static str> {
        Some(self.class_name())
    }
    fn concat_noun(&self) -> Option<String> {
        Some("a colorChecker".into())
    }
}

/// Equal images and equal registration points.
fn colorchecker_equal(e: &mut Engine, id: u64, other: u64) -> Result<Option<bool>> {
    let (Some(a), Some(b)) = (
        crate::engine::objects::obj_ext_any::<Arc<Chart>>(e, id).cloned(),
        crate::engine::objects::obj_ext_any::<Arc<Chart>>(e, other).cloned(),
    ) else {
        return Ok(None);
    };
    let image_a = property(e, &a, "Image")?.array(&e.cancel)?;
    let image_b = property(e, &b, "Image")?.array(&e.cancel)?;
    if !e.equal_arrays(&image_a, &image_b)? {
        return Ok(Some(false));
    }
    let points_a = property(e, &a, "RegistrationPoints")?.array(&e.cancel)?;
    let points_b = property(e, &b, "RegistrationPoints")?.array(&e.cancel)?;
    e.equal_arrays(&points_a, &points_b).map(Some)
}

fn colorchecker_member(
    e: &mut crate::engine::Engine,
    id: u64,
    name: &str,
    args: Option<&[crate::syntax::Expr]>,
    out: &mut crate::engine::Execution,
) -> crate::Result<crate::engine::Value> {
    let x = crate::engine::objects::obj_ext_any::<std::sync::Arc<Chart>>(e, id)
        .cloned()
        .ok_or(crate::engine::objects::PARSER_DELETED)?;
    member(e, &x, name, args, out)
}

fn colorchecker_method(
    e: &mut crate::engine::Engine,
    _this: &crate::engine::Value,
    id: u64,
    name: &str,
    rest: &[crate::engine::Value],
    out: &mut crate::engine::Execution,
) -> crate::Result<Option<Option<crate::engine::Value>>> {
    let Some(x) = crate::engine::objects::obj_ext_any::<std::sync::Arc<Chart>>(e, id).cloned()
    else {
        return Ok(None);
    };
    Ok(object_method(e, &x, name, rest, out)?.map(Some))
}

fn colorchecker_assign_in_place(
    _e: &mut crate::engine::Engine,
    _id: u64,
    _name: &str,
    _steps: &[crate::syntax::PathStep],
    _value: crate::Array,
    _out: &mut crate::engine::Execution,
) -> crate::Result<()> {
    Err("colorChecker: assign changed registration points to a variable".into())
}

fn colorchecker_value_assign(
    e: &mut crate::engine::Engine,
    id: u64,
    steps: &[crate::syntax::PathStep],
    rhs: ObjRhs<'_>,
    out: &mut crate::engine::Execution,
) -> crate::Result<Option<crate::engine::Value>> {
    let Some(x) = crate::engine::objects::obj_ext_any::<std::sync::Arc<Chart>>(e, id).cloned()
    else {
        return Ok(None);
    };
    let value = match rhs {
        ObjRhs::Expr(expr) => e.eval(expr, None, out)?,
        ObjRhs::Array(value) => crate::engine::Value::from(value.clone()),
    };
    let changed = assign(e, &x, steps, value, out)?;
    colorchecker_new(e, changed).map(Some)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_colorchecker` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_colorchecker, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_colorchecker::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_colorchecker::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}

/// `graphics_call_with_line_defaults` object query pre-hook for `colorChecker`.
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
        .is_some_and(|v| colorchecker_value(engine, v).is_some())
        && engine.resolve_function(name)?.is_none()
    {
        return engine
            .obj_call(name, args, out)?
            .ok_or_else(|| format!("colorChecker: invalid {name} query"))
            .map(Some);
    }
    Ok(None)
}
