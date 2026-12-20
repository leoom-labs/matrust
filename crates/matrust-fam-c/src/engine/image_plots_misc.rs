//! colorcloud, plotChromaticity, randomAffine2d and randomAffine3d. Behaviour
//! from the public MathWorks reference pages only; numerical oracles are
//! NumPy/scikit-image and the CIE 1931 2-degree colour matching functions
//! (tool/refs/image/image_plots_misc.py, tests/image_plots_misc.rs).
//!
//! Conventions the doc text does not pin down (see the task notes):
//! - colorcloud draws the unique pixel colours (first occurrence, column-major)
//!   as one filled scatter3 coloured by the pixel; coordinates rgb [R G B],
//!   hsv cone [S*V*cos(2*pi*H) S*V*sin(2*pi*H) V], ycbcr [Cb Cr Y], lab
//!   [a* b* L*]; the wireframe is the RGB cube boundary mapped into the space
//!   (a cone outline for hsv). Returns the axes (the engine has no uipanel in
//!   figure windows).
//! - plotChromaticity fills the gamut with an image of the chromaticities
//!   (outside pixels white), draws the 380:5:700 nm locus closed by the purple
//!   line, and returns nothing.
//! - randomAffine*: parameters drawn in name order with the engine rand
//!   (degenerate ranges draw nothing); composition, first applied on the
//!   right: A = T * Shear(Z) * Shear(Y) * Shear(X) * Scale * Rotation * Reflection.
use super::image_basic as basic;
use super::image_color::{kind, unit};
use super::{Engine, Execution, Value};
use crate::{Array, FunctionHandle, Matrix, Result};
use std::collections::HashSet;

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "colorcloud" | "plotChromaticity" | "randomAffine2d" | "randomAffine3d"
    )
}

/// Statement-level calls that run with no output (no `ans`).
pub fn statement(name: &str) -> bool {
    name == "colorcloud"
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
    match name {
        "colorcloud" => {
            let ax = with_restore(e, |e| colorcloud(e, a, out))?;
            Ok(if count == 1 { vec![ax] } else { vec![] })
        }
        "plotChromaticity" => {
            with_restore(e, |e| chromaticity(e, a, out))?;
            Ok(if count == 1 {
                vec![Value::Void]
            } else {
                vec![]
            })
        }
        _ => Ok(vec![random_affine(e, name, a, out)?]),
    }
}

/// Undo figure changes when drawing fails part-way.
fn with_restore<T>(e: &mut Engine, f: impl FnOnce(&mut Engine) -> Result<T>) -> Result<T> {
    let old = (e.current_figure, e.figure.clone(), e.other_figures.clone());
    let r = f(e);
    if r.is_err() {
        (e.current_figure, e.figure, e.other_figures) = old;
    }
    r
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn row(v: &[f64]) -> Value {
    Value::Matrix(Matrix::from_column_vec(1, v.len(), v.to_vec()).expect("row"))
}

fn column(v: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(v.len(), 1, v)?))
}

fn scalar(x: f64) -> Value {
    Value::Matrix(Matrix::scalar(x))
}

fn lower(e: &Engine, name: &str, v: &Value) -> Result<String> {
    basic::text(e, v)
        .map(|s| s.to_ascii_lowercase())
        .ok_or_else(|| format!("{name}: expected a parameter name or option text"))
}

fn pairs<'a>(e: &Engine, name: &str, a: &'a [Value]) -> Result<Vec<(String, &'a Value)>> {
    if !a.len().is_multiple_of(2) {
        return Err(format!("{name}: expected name-value pairs"));
    }
    a.as_chunks::<2>()
        .0
        .iter()
        .map(|p| Ok((lower(e, name, &p[0])?, &p[1])))
        .collect()
}

fn graphics_type(e: &mut Engine, v: &Value, out: &mut Execution) -> Option<String> {
    if !matches!(v, Value::Container(Array::Graphics(_))) {
        return None;
    }
    let t = e.call("get", vec![v.clone(), text("Type")], out).ok()?;
    basic::text(e, &t)
}

fn numbers_of(e: &mut Engine, v: Value) -> Result<Vec<f64>> {
    e.check_cancel()?;
    basic::numbers(&v).ok_or_else(|| "internal: expected numeric data".to_string())
}

// ---------------------------------------------------------------- colorcloud

const SPACES: [&str; 4] = ["rgb", "hsv", "ycbcr", "lab"];

struct CloudOptions {
    space: &'static str,
    parent: Option<Value>,
    background: Value,
    wireframe: Option<Value>,
}

fn colorcloud(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    const N: &str = "colorcloud";
    let Some(rgb) = a.first() else {
        return Err(format!("{N}: not enough input arguments"));
    };
    let d = rgb.dims();
    let real = matches!(
        rgb,
        Value::Matrix(_) | Value::Container(Array::Numeric(_)) | Value::Container(Array::Typed(_))
    );
    if !real || d.len() != 3 || d[2] != 3 || d[0] * d[1] == 0 {
        return Err(format!(
            "{N}: RGB must be a nonempty real numeric M-by-N-by-3 image"
        ));
    }
    let o = cloud_options(e, &a[1..], out)?;
    let k = kind(rgb);
    let data = basic::numbers(rgb).ok_or_else(|| format!("{N}: RGB must be numeric"))?;
    let n = d[0] * d[1];
    // Unique colours in column-major pixel order.
    let mut seen = HashSet::new();
    let mut colours: Vec<[f64; 3]> = Vec::new();
    for p in 0..n {
        basic::poll(e, p)?;
        let c = [0, 1, 2].map(|j| unit(k, data[p + j * n]).clamp(0., 1.));
        if c.iter().any(|x| x.is_nan()) {
            return Err(format!("{N}: RGB must not contain NaN"));
        }
        if seen.insert(c.map(f64::to_bits)) {
            colours.push(c);
        }
    }
    let coords = to_space(e, o.space, &colours, out)?;
    let frame = wireframe(e, o.space, out)?;
    let fig = match &o.parent {
        Some(f) => {
            e.call("figure", vec![f.clone()], out)?;
            e.call("clf", vec![f.clone()], out)?;
            f.clone()
        }
        None => e.call("figure", vec![], out)?,
    };
    let ax = e.call("gca", vec![], out)?;
    let set = |e: &mut Engine, h: &Value, p: &str, v: &Value, out: &mut Execution| {
        e.call("set", vec![h.clone(), text(p), v.clone()], out)
            .map_err(|_| format!("{N}: invalid {p}"))
    };
    set(e, &fig, "Color", &o.background, out)
        .map_err(|_| format!("{N}: invalid BackgroundColor"))?;
    let m = colours.len();
    let cdata: Vec<f64> = (0..3)
        .flat_map(|j| colours.iter().map(move |c| c[j]))
        .collect();
    let axis = |j: usize| column(coords.iter().map(|c| c[j]).collect());
    e.call(
        "scatter3",
        vec![
            ax.clone(),
            axis(0)?,
            axis(1)?,
            axis(2)?,
            scalar(6.),
            Value::Matrix(Matrix::from_column_vec(m, 3, cdata)?),
            text("filled"),
        ],
        out,
    )?;
    e.call("hold", vec![ax.clone(), text("on")], out)?;
    if let Some(color) = &o.wireframe {
        let line = |j: usize| column(frame.iter().map(|c| c[j]).collect());
        e.call(
            "plot3",
            vec![
                ax.clone(),
                line(0)?,
                line(1)?,
                line(2)?,
                text("-"),
                text("Color"),
                color.clone(),
            ],
            out,
        )
        .map_err(|_| format!("{N}: invalid WireFrameColor"))?;
    }
    e.call("hold", vec![ax.clone(), text("off")], out)?;
    let (labels, limits) = space_axes(o.space);
    for (f, s) in ["xlabel", "ylabel", "zlabel"].iter().zip(labels) {
        e.call(f, vec![ax.clone(), text(s)], out)?;
    }
    for (f, l) in ["xlim", "ylim", "zlim"].iter().zip(limits) {
        e.call(f, vec![ax.clone(), row(&l)], out)?;
    }
    e.call("view", vec![ax.clone(), scalar(3.)], out)?;
    // After drawing: a fresh plot resets the axes colour.
    set(e, &ax, "Color", &o.background, out)
        .map_err(|_| format!("{N}: invalid BackgroundColor"))?;
    Ok(ax)
}

fn cloud_options(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<CloudOptions> {
    const N: &str = "colorcloud";
    let mut o = CloudOptions {
        space: "rgb",
        parent: None,
        background: row(&[0.94, 0.94, 0.94]),
        wireframe: Some(row(&[0., 0., 0.])),
    };
    let rest = if a.len() % 2 == 1 {
        let s = lower(e, N, &a[0])?;
        o.space = SPACES
            .into_iter()
            .find(|x| *x == s)
            .ok_or_else(|| format!("{N}: colorspace must be 'rgb', 'hsv', 'ycbcr' or 'lab'"))?;
        &a[1..]
    } else {
        a
    };
    for (p, v) in pairs(e, N, rest)? {
        match p.as_str() {
            "parent" => {
                if graphics_type(e, v, out).as_deref() != Some("figure") {
                    return Err(format!("{N}: Parent must be a figure handle"));
                }
                o.parent = Some(v.clone());
            }
            "backgroundcolor" => o.background = v.clone(),
            "wireframecolor" => {
                o.wireframe = match basic::text(e, v) {
                    Some(s) if s.eq_ignore_ascii_case("none") => None,
                    _ => Some(v.clone()),
                }
            }
            "orbitaxis" => {
                // Interactive orbiting only; validated, no static effect.
                let s = lower(e, N, v).unwrap_or_default();
                if !matches!(s.as_str(), "x" | "y" | "z") {
                    return Err(format!("{N}: OrbitAxis must be 'x', 'y' or 'z'"));
                }
            }
            _ => {
                return Err(format!(
                    "{N}: unknown parameter '{p}' (supported: Parent, BackgroundColor, WireFrameColor, OrbitAxis)"
                ));
            }
        }
    }
    Ok(o)
}

/// Axis labels and limits for each space.
fn space_axes(space: &str) -> ([&'static str; 3], [[f64; 2]; 3]) {
    match space {
        "hsv" => (
            ["S*V*cos(H)", "S*V*sin(H)", "V"],
            [[-1., 1.], [-1., 1.], [0., 1.]],
        ),
        "ycbcr" => (["Cb", "Cr", "Y"], [[0., 1.], [0., 1.], [0., 1.]]),
        "lab" => (
            ["a*", "b*", "L*"],
            [[-100., 100.], [-100., 100.], [0., 100.]],
        ),
        _ => (["R", "G", "B"], [[0., 1.], [0., 1.], [0., 1.]]),
    }
}

/// Plot coordinates of unit RGB colours through the engine converters.
fn to_space(
    e: &mut Engine,
    space: &str,
    c: &[[f64; 3]],
    out: &mut Execution,
) -> Result<Vec<[f64; 3]>> {
    if space == "rgb" {
        return Ok(c.to_vec());
    }
    let m = c.len();
    let data: Vec<f64> = (0..3).flat_map(|j| c.iter().map(move |p| p[j])).collect();
    let input = Value::Matrix(Matrix::from_column_vec(m, 3, data)?);
    let f = match space {
        "hsv" => "rgb2hsv",
        "ycbcr" => "rgb2ycbcr",
        _ => "rgb2lab",
    };
    let v = e.call(f, vec![input], out)?;
    let r = numbers_of(e, v)?;
    Ok((0..m)
        .map(|i| {
            let (p, q, s) = (r[i], r[i + m], r[i + 2 * m]);
            match space {
                "hsv" => {
                    let rad = q * s;
                    let t = 2. * std::f64::consts::PI * p;
                    [rad * t.cos(), rad * t.sin(), s]
                }
                // ycbcr [Y Cb Cr] -> [Cb Cr Y]; lab [L a b] -> [a b L].
                _ => [q, s, p],
            }
        })
        .collect())
}

/// Space boundary as one polyline with NaN breaks.
fn wireframe(e: &mut Engine, space: &str, out: &mut Execution) -> Result<Vec<[f64; 3]>> {
    const STEPS: usize = 16;
    let mut pts = Vec::new();
    if space == "hsv" {
        for i in 0..=64 {
            let t = 2. * std::f64::consts::PI * i as f64 / 64.;
            pts.push([t.cos(), t.sin(), 1.]);
        }
        for k in 0..6 {
            let t = 2. * std::f64::consts::PI * k as f64 / 6.;
            pts.push([f64::NAN; 3]);
            pts.push([0., 0., 0.]);
            pts.push([t.cos(), t.sin(), 1.]);
        }
        return Ok(pts);
    }
    // The 12 cube edges: from corner a along axis j.
    let mut edges = Vec::new();
    for j in 0..3 {
        for (u, v) in [(0., 0.), (1., 0.), (0., 1.), (1., 1.)] {
            let others: Vec<usize> = (0..3).filter(|&i| i != j).collect();
            let mut c = [0.; 3];
            c[others[0]] = u;
            c[others[1]] = v;
            for s in 0..=STEPS {
                let mut p = c;
                p[j] = s as f64 / STEPS as f64;
                edges.push(p);
            }
        }
    }
    let mapped = to_space(e, space, &edges, out)?;
    for (i, p) in mapped.into_iter().enumerate() {
        if i > 0 && i % (STEPS + 1) == 0 {
            pts.push([f64::NAN; 3]);
        }
        pts.push(p);
    }
    Ok(pts)
}

// ---------------------------------------------------------- plotChromaticity

/// CIE 1931 2-degree colour matching functions, 380:5:700 nm (CIE 015:2018;
/// CVRL ciexyz31_1.csv), generated by tool/refs/image/image_plots_misc.py --rust.
const CIE1931: [[f64; 3]; 65] = [
    [0.001368, 3.9e-05, 0.006450001],    // 380 nm
    [0.002236, 6.4e-05, 0.01054999],     // 385 nm
    [0.004243, 0.00012, 0.02005001],     // 390 nm
    [0.00765, 0.000217, 0.03621],        // 395 nm
    [0.01431, 0.000396, 0.06785001],     // 400 nm
    [0.02319, 0.00064, 0.1102],          // 405 nm
    [0.04351, 0.00121, 0.2074],          // 410 nm
    [0.07763, 0.00218, 0.3713],          // 415 nm
    [0.13438, 0.004, 0.6456],            // 420 nm
    [0.21477, 0.0073, 1.0390501],        // 425 nm
    [0.2839, 0.0116, 1.3856],            // 430 nm
    [0.3285, 0.01684, 1.62296],          // 435 nm
    [0.34828, 0.023, 1.74706],           // 440 nm
    [0.34806, 0.0298, 1.7826],           // 445 nm
    [0.3362, 0.038, 1.77211],            // 450 nm
    [0.3187, 0.048, 1.7441],             // 455 nm
    [0.2908, 0.06, 1.6692],              // 460 nm
    [0.2511, 0.0739, 1.5281],            // 465 nm
    [0.19536, 0.09098, 1.28764],         // 470 nm
    [0.1421, 0.1126, 1.0419],            // 475 nm
    [0.09564, 0.13902, 0.8129501],       // 480 nm
    [0.05795001, 0.1693, 0.6162],        // 485 nm
    [0.03201, 0.20802, 0.46518],         // 490 nm
    [0.0147, 0.2586, 0.3533],            // 495 nm
    [0.0049, 0.323, 0.272],              // 500 nm
    [0.0024, 0.4073, 0.2123],            // 505 nm
    [0.0093, 0.503, 0.1582],             // 510 nm
    [0.0291, 0.6082, 0.1117],            // 515 nm
    [0.06327, 0.71, 0.07824999],         // 520 nm
    [0.1096, 0.7932, 0.05725001],        // 525 nm
    [0.1655, 0.862, 0.04216],            // 530 nm
    [0.2257499, 0.9148501, 0.02984],     // 535 nm
    [0.2904, 0.954, 0.0203],             // 540 nm
    [0.3597, 0.9803, 0.0134],            // 545 nm
    [0.4334499, 0.9949501, 0.008749999], // 550 nm
    [0.5120501, 1.0, 0.005749999],       // 555 nm
    [0.5945, 0.995, 0.0039],             // 560 nm
    [0.6784, 0.9786, 0.002749999],       // 565 nm
    [0.7621, 0.952, 0.0021],             // 570 nm
    [0.8425, 0.9154, 0.0018],            // 575 nm
    [0.9163, 0.87, 0.001650001],         // 580 nm
    [0.9786, 0.8163, 0.0014],            // 585 nm
    [1.0263, 0.757, 0.0011],             // 590 nm
    [1.0567, 0.6949, 0.001],             // 595 nm
    [1.0622, 0.631, 0.0008],             // 600 nm
    [1.0456, 0.5668, 0.0006],            // 605 nm
    [1.0026, 0.503, 0.00034],            // 610 nm
    [0.9384, 0.4412, 0.00024],           // 615 nm
    [0.8544499, 0.381, 0.00019],         // 620 nm
    [0.7514, 0.321, 0.0001],             // 625 nm
    [0.6424, 0.265, 4.999999e-05],       // 630 nm
    [0.5419, 0.217, 3e-05],              // 635 nm
    [0.4479, 0.175, 2e-05],              // 640 nm
    [0.3608, 0.1382, 1e-05],             // 645 nm
    [0.2835, 0.107, 0.0],                // 650 nm
    [0.2187, 0.0816, 0.0],               // 655 nm
    [0.1649, 0.061, 0.0],                // 660 nm
    [0.1212, 0.04458, 0.0],              // 665 nm
    [0.0874, 0.032, 0.0],                // 670 nm
    [0.0636, 0.0232, 0.0],               // 675 nm
    [0.04677, 0.017, 0.0],               // 680 nm
    [0.0329, 0.01192, 0.0],              // 685 nm
    [0.0227, 0.00821, 0.0],              // 690 nm
    [0.01584, 0.005723, 0.0],            // 695 nm
    [0.01135916, 0.004102, 0.0],         // 700 nm
];

/// Wavelengths labelled along the locus.
const LABELS: [usize; 13] = [
    380, 460, 470, 480, 490, 500, 510, 520, 540, 560, 580, 600, 700,
];

/// Linear sRGB from XYZ (IEC 61966-2-1).
const XYZ_TO_SRGB: [[f64; 3]; 3] = [
    [3.2406, -1.5372, -0.4986],
    [-0.9689, 1.8758, 0.0415],
    [0.0557, -0.2040, 1.0570],
];

fn xy_to_uv(x: f64, y: f64) -> (f64, f64) {
    let d = -2. * x + 12. * y + 3.;
    (4. * x / d, 9. * y / d)
}

fn uv_to_xy(u: f64, v: f64) -> (f64, f64) {
    let d = 6. * u - 16. * v + 12.;
    (9. * u / d, 4. * v / d)
}

/// Spectral locus chromaticities [x y] or [u' v'], 380:5:700 nm.
fn locus(uv: bool) -> Vec<(f64, f64)> {
    CIE1931
        .iter()
        .map(|c| {
            let s = c[0] + c[1] + c[2];
            let (x, y) = (c[0] / s, c[1] / s);
            if uv { xy_to_uv(x, y) } else { (x, y) }
        })
        .collect()
}

fn inside(poly: &[(f64, f64)], p: (f64, f64)) -> bool {
    let mut c = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            c = !c;
        }
        j = i;
    }
    c
}

fn encode(x: f64) -> f64 {
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    }
}

/// Display colour of chromaticity (x, y): sRGB at full brightness, colours
/// whose luma is below `threshold` blended toward white up to it.
fn chroma_colour(x: f64, y: f64, threshold: f64) -> [f64; 3] {
    let xyz = [x / y, 1., (1. - x - y) / y];
    let lin = XYZ_TO_SRGB.map(|r| (r[0] * xyz[0] + r[1] * xyz[1] + r[2] * xyz[2]).max(0.));
    let m = lin[0].max(lin[1]).max(lin[2]);
    if m <= 0. {
        return [threshold; 3];
    }
    let c = lin.map(|v| encode(v / m));
    let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    if luma < threshold && luma < 1. {
        let t = (threshold - luma) / (1. - luma);
        c.map(|v| v + (1. - v) * t)
    } else {
        c
    }
}

struct ChromaOptions {
    uv: bool,
    threshold: f64,
    view: Option<Value>,
    parent: Option<Value>,
    points: Option<(Vec<f64>, Vec<f64>)>,
}

fn chroma_options(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<ChromaOptions> {
    const N: &str = "plotChromaticity";
    let mut o = ChromaOptions {
        uv: false,
        threshold: 0.2,
        view: None,
        parent: None,
        points: None,
    };
    let numeric = |v: &Value| basic::text(e, v).is_none() && basic::numbers(v).is_some();
    let rest = if a.len() >= 2 && numeric(&a[0]) && numeric(&a[1]) {
        let x = basic::numbers(&a[0]).unwrap_or_default();
        let y = basic::numbers(&a[1]).unwrap_or_default();
        let vector = |v: &Value| v.dims().len() == 2 && (v.dims()[0] <= 1 || v.dims()[1] <= 1);
        if x.len() != y.len() || !vector(&a[0]) || !vector(&a[1]) {
            return Err(format!("{N}: x and y must be vectors of the same length"));
        }
        if x.iter().chain(&y).any(|v| !v.is_finite()) {
            return Err(format!("{N}: x and y must be finite"));
        }
        o.points = Some((x, y));
        &a[2..]
    } else if a.first().is_some_and(numeric) {
        return Err(format!("{N}: expected x and y chromaticity vectors"));
    } else {
        a
    };
    for (p, v) in pairs(e, N, rest)? {
        match p.as_str() {
            "colorspace" => {
                o.uv = match lower(e, N, v).as_deref() {
                    Ok("xy") => false,
                    Ok("uv") => true,
                    _ => return Err(format!("{N}: ColorSpace must be 'xy' or 'uv'")),
                }
            }
            "brightnessthreshold" => {
                let t = basic::numbers(v).unwrap_or_default();
                if t.len() != 1 || !(0. ..=1.).contains(&t[0]) {
                    return Err(format!(
                        "{N}: BrightnessThreshold must be a scalar in the range [0, 1]"
                    ));
                }
                o.threshold = t[0];
            }
            "view" => {
                let t = basic::numbers(v).unwrap_or_default();
                let ok = matches!(t.as_slice(), [2.] | [3.])
                    || (t.len() == 2 && t.iter().all(|x| x.is_finite()));
                if !ok {
                    return Err(format!("{N}: View must be 2, 3 or [azimuth elevation]"));
                }
                o.view = Some(v.clone());
            }
            "parent" => {
                if graphics_type(e, v, out).as_deref() != Some("axes") {
                    return Err(format!("{N}: Parent must be an axes handle"));
                }
                o.parent = Some(v.clone());
            }
            _ => {
                return Err(format!(
                    "{N}: unknown parameter '{p}' (supported: ColorSpace, BrightnessThreshold, View, Parent)"
                ));
            }
        }
    }
    Ok(o)
}

fn chromaticity(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<()> {
    let o = chroma_options(e, a, out)?;
    let ax = match &o.parent {
        Some(ax) => ax.clone(),
        None => e.call("gca", vec![], out)?,
    };
    let next = e.call("get", vec![ax.clone(), text("NextPlot")], out)?;
    let held = basic::text(e, &next).as_deref() == Some("add");
    if !held {
        e.call("cla", vec![ax.clone()], out)?;
    }
    e.call("hold", vec![ax.clone(), text("on")], out)?;
    let r = draw_chromaticity(e, &ax, &o, out);
    let restore = e.call(
        "hold",
        vec![ax.clone(), text(if held { "on" } else { "off" })],
        out,
    );
    r?;
    restore?;
    Ok(())
}

fn draw_chromaticity(
    e: &mut Engine,
    ax: &Value,
    o: &ChromaOptions,
    out: &mut Execution,
) -> Result<()> {
    let poly = locus(o.uv);
    let (xl, yl): ([f64; 2], [f64; 2]) = if o.uv {
        ([0., 0.7], [0., 0.7])
    } else {
        ([0., 0.8], [0., 0.9])
    };
    // Gamut image: pixel centres on a 0.0025 grid over the axis limits.
    let step: f64 = 0.0025;
    let cols = ((xl[1] - xl[0]) / step).round() as usize;
    let rows = ((yl[1] - yl[0]) / step).round() as usize;
    let mut data = vec![1.; rows * cols * 3];
    for c in 0..cols {
        e.check_cancel()?;
        let px = xl[0] + (c as f64 + 0.5) * step;
        for r in 0..rows {
            let py = yl[0] + (r as f64 + 0.5) * step;
            if !inside(&poly, (px, py)) {
                continue;
            }
            let (x, y) = if o.uv { uv_to_xy(px, py) } else { (px, py) };
            let rgb = chroma_colour(x, y, o.threshold);
            for (j, v) in rgb.into_iter().enumerate() {
                data[r + c * rows + j * rows * cols] = v.clamp(0., 1.);
            }
        }
    }
    let img =
        Value::Matrix(Matrix::from_column_vec(rows, cols * 3, data)?.with_dims(&[rows, cols, 3])?);
    let centres = |l: [f64; 2], n: usize| row(&[l[0] + step / 2., l[0] + (n as f64 - 0.5) * step]);
    e.call(
        "image",
        vec![ax.clone(), centres(xl, cols), centres(yl, rows), img],
        out,
    )?;
    e.call("set", vec![ax.clone(), text("YDir"), text("normal")], out)?;
    let mut lx: Vec<f64> = poly.iter().map(|p| p.0).collect();
    let mut ly: Vec<f64> = poly.iter().map(|p| p.1).collect();
    lx.push(lx[0]);
    ly.push(ly[0]);
    e.call(
        "plot",
        vec![
            ax.clone(),
            row(&lx),
            row(&ly),
            text("k-"),
            text("LineWidth"),
            scalar(1.),
            text("DisplayName"),
            text("Spectral locus"),
        ],
        out,
    )?;
    let white = if o.uv {
        xy_to_uv(1. / 3., 1. / 3.)
    } else {
        (1. / 3., 1. / 3.)
    };
    for w in LABELS {
        let p = poly[(w - 380) / 5];
        let (dx, dy) = (p.0 - white.0, p.1 - white.1);
        let len = dx.hypot(dy).max(1e-12);
        e.call(
            "text",
            vec![
                ax.clone(),
                scalar(p.0 + 0.03 * dx / len),
                scalar(p.1 + 0.03 * dy / len),
                text(&w.to_string()),
                text("FontSize"),
                scalar(8.),
                text("HorizontalAlignment"),
                text("center"),
            ],
            out,
        )?;
    }
    if let Some((x, y)) = &o.points {
        e.call(
            "plot",
            vec![
                ax.clone(),
                column(x.clone())?,
                column(y.clone())?,
                text("ko"),
                text("DisplayName"),
                text("Samples"),
            ],
            out,
        )?;
    }
    let (xn, yn) = if o.uv { ("u'", "v'") } else { ("x", "y") };
    e.call("xlabel", vec![ax.clone(), text(xn)], out)?;
    e.call("ylabel", vec![ax.clone(), text(yn)], out)?;
    e.call("xlim", vec![ax.clone(), row(&xl)], out)?;
    e.call("ylim", vec![ax.clone(), row(&yl)], out)?;
    e.call("grid", vec![ax.clone(), text("on")], out)?;
    if let Some(v) = &o.view {
        e.call("view", vec![ax.clone(), v.clone()], out)?;
    }
    Ok(())
}

// ------------------------------------------------------------ randomAffine*

enum Param {
    Range(f64, f64),
    Handle(FunctionHandle),
}

#[derive(Clone, Copy)]
enum Check {
    Any,
    Positive,
    Shear,
}

fn check_value(name: &str, prop: &str, check: Check, x: f64) -> Result<()> {
    let ok = x.is_finite()
        && match check {
            Check::Any => true,
            Check::Positive => x > 0.,
            Check::Shear => x > -90. && x < 90.,
        };
    if ok {
        return Ok(());
    }
    Err(match check {
        Check::Any => format!("{name}: {prop} values must be finite"),
        Check::Positive => format!("{name}: {prop} values must be positive and finite"),
        Check::Shear => {
            format!("{name}: {prop} angles must lie in the open range (-90, 90) degrees")
        }
    })
}

fn param(name: &str, prop: &str, check: Check, v: &Value) -> Result<Param> {
    if let Value::Container(Array::Handle(h)) = v {
        return Ok(Param::Handle(h.clone()));
    }
    let n = match v {
        Value::Matrix(_) | Value::Container(Array::Numeric(_) | Array::Typed(_)) => {
            basic::numbers(v).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    if n.len() != 2 {
        return Err(format!(
            "{name}: {prop} must be a 2-element numeric vector [min max] or a function handle"
        ));
    }
    for &x in &n {
        check_value(name, prop, check, x)?;
    }
    if n[0] > n[1] {
        return Err(format!(
            "{name}: {prop} range must be nondecreasing ([min max])"
        ));
    }
    Ok(Param::Range(n[0], n[1]))
}

fn rand(e: &mut Engine, out: &mut Execution) -> Result<f64> {
    let v = e.call("rand", vec![], out)?;
    Ok(numbers_of(e, v)?[0])
}

fn invoke(
    e: &mut Engine,
    name: &str,
    prop: &str,
    h: &FunctionHandle,
    outputs: usize,
    out: &mut Execution,
) -> Result<Vec<Vec<f64>>> {
    let vals = e.call_handle(h, vec![], outputs, None, out)?;
    if vals.len() < outputs {
        return Err(format!(
            "{name}: the {prop} function handle must return {outputs} output(s)"
        ));
    }
    vals.into_iter()
        .take(outputs)
        .map(|v| {
            basic::numbers(&v).ok_or_else(|| {
                format!("{name}: the {prop} function handle must return numeric values")
            })
        })
        .collect()
}

fn sample(
    e: &mut Engine,
    name: &str,
    prop: &str,
    check: Check,
    p: &Param,
    out: &mut Execution,
) -> Result<f64> {
    match p {
        Param::Range(lo, hi) if lo < hi => Ok(lo + (hi - lo) * rand(e, out)?),
        Param::Range(lo, _) => Ok(*lo),
        Param::Handle(h) => {
            let v = invoke(e, name, prop, h, 1, out)?.remove(0);
            if v.len() != 1 {
                return Err(format!(
                    "{name}: the {prop} function handle must return a scalar"
                ));
            }
            check_value(name, prop, check, v[0])?;
            Ok(v[0])
        }
    }
}

fn tand(a: f64) -> f64 {
    a.to_radians().tan()
}

/// Row-major n-by-n product.
fn mul(n: usize, a: &[f64], b: &[f64]) -> Vec<f64> {
    let mut c = vec![0.; n * n];
    for i in 0..n {
        for k in 0..n {
            for j in 0..n {
                c[i * n + j] += a[i * n + k] * b[k * n + j];
            }
        }
    }
    c
}

fn eye(n: usize) -> Vec<f64> {
    let mut m = vec![0.; n * n];
    for i in 0..n {
        m[i * n + i] = 1.;
    }
    m
}

fn random_affine(e: &mut Engine, name: &str, a: &[Value], out: &mut Execution) -> Result<Value> {
    let three = name == "randomAffine3d";
    let dims = if three { 3 } else { 2 };
    let axes = &["X", "Y", "Z"][..dims];
    let mut reflect = vec![false; dims];
    let mut rotation = Param::Range(0., 0.);
    let mut scale = Param::Range(1., 1.);
    let mut shear: Vec<Param> = (0..dims).map(|_| Param::Range(0., 0.)).collect();
    let mut shift: Vec<Param> = (0..dims).map(|_| Param::Range(0., 0.)).collect();
    for (p, v) in pairs(e, name, a)? {
        let axis = axes
            .iter()
            .position(|x| p.starts_with(&x.to_ascii_lowercase()));
        match (p.as_str(), axis) {
            ("rotation", _) => rotation = param(name, "Rotation", Check::Any, v)?,
            ("scale", _) => scale = param(name, "Scale", Check::Positive, v)?,
            (s, Some(j)) if &s[1..] == "reflection" => {
                let n = basic::numbers(v).unwrap_or_default();
                if n.len() != 1 || !(n[0] == 0. || n[0] == 1.) {
                    return Err(format!(
                        "{name}: {}Reflection must be a logical scalar",
                        axes[j]
                    ));
                }
                reflect[j] = n[0] == 1.;
            }
            (s, Some(j)) if &s[1..] == "shear" => {
                shear[j] = param(name, &format!("{}Shear", axes[j]), Check::Shear, v)?;
            }
            (s, Some(j)) if &s[1..] == "translation" => {
                shift[j] = param(name, &format!("{}Translation", axes[j]), Check::Any, v)?;
            }
            _ => {
                let list = axes
                    .iter()
                    .map(|x| format!("{x}Reflection"))
                    .chain(["Rotation".into(), "Scale".into()])
                    .chain(axes.iter().map(|x| format!("{x}Shear")))
                    .chain(axes.iter().map(|x| format!("{x}Translation")))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "{name}: unknown parameter '{p}' (supported: {list})"
                ));
            }
        }
    }
    // Draws in name order.
    let n = dims + 1;
    let mut flip = eye(n);
    for (j, &r) in reflect.iter().enumerate() {
        if r && rand(e, out)? > 0.5 {
            flip[j * n + j] = -1.;
        }
    }
    let rot = if three {
        rotation3(e, name, &rotation, out)?
    } else {
        let t = sample(e, name, "Rotation", Check::Any, &rotation, out)?.to_radians();
        let (s, c) = t.sin_cos();
        vec![c, -s, 0., s, c, 0., 0., 0., 1.]
    };
    let k = sample(e, name, "Scale", Check::Positive, &scale, out)?;
    let mut sc = eye(n);
    for j in 0..dims {
        sc[j * n + j] = k;
    }
    let mut m = mul(n, &sc, &mul(n, &rot, &flip));
    for (j, p) in shear.iter().enumerate() {
        let t = tand(sample(
            e,
            name,
            &format!("{}Shear", axes[j]),
            Check::Shear,
            p,
            out,
        )?);
        let mut sh = eye(n);
        for i in (0..dims).filter(|&i| i != j) {
            sh[j * n + i] = t;
        }
        m = mul(n, &sh, &m);
    }
    for (j, p) in shift.iter().enumerate() {
        let t = sample(
            e,
            name,
            &format!("{}Translation", axes[j]),
            Check::Any,
            p,
            out,
        )?;
        m[j * n + dims] += t;
    }
    // Column-major for the constructor.
    let data: Vec<f64> = (0..n)
        .flat_map(|c| (0..n).map(move |r| (r, c)))
        .map(|(r, c)| m[r * n + c])
        .collect();
    let a = Value::Matrix(Matrix::from_column_vec(n, n, data)?);
    e.call(
        if three {
            "affinetform3d"
        } else {
            "affinetform2d"
        },
        vec![a],
        out,
    )
}

/// Homogeneous 4x4 rotation (row-major) about a random unit axis, or the
/// [axis, angle] a function handle returns.
fn rotation3(e: &mut Engine, name: &str, p: &Param, out: &mut Execution) -> Result<Vec<f64>> {
    let (axis, deg) = match p {
        Param::Range(lo, hi) if *lo == 0. && *hi == 0. => return Ok(eye(4)),
        Param::Range(lo, hi) => {
            // Uniform direction on the unit sphere, then the angle.
            let z = 2. * rand(e, out)? - 1.;
            let phi = 2. * std::f64::consts::PI * rand(e, out)?;
            let r = (1. - z * z).max(0.).sqrt();
            let axis = [r * phi.cos(), r * phi.sin(), z];
            let deg = if lo < hi {
                lo + (hi - lo) * rand(e, out)?
            } else {
                *lo
            };
            (axis, deg)
        }
        Param::Handle(h) => {
            let mut v = invoke(e, name, "Rotation", h, 2, out)?;
            let deg = v.pop().unwrap_or_default();
            let axis = v.pop().unwrap_or_default();
            let norm = axis.iter().map(|x| x * x).sum::<f64>().sqrt();
            if axis.len() != 3 || !norm.is_finite() || norm == 0. {
                return Err(format!(
                    "{name}: the Rotation function handle must return a nonzero 3-element rotation axis"
                ));
            }
            if deg.len() != 1 || !deg[0].is_finite() {
                return Err(format!(
                    "{name}: the Rotation function handle must return a finite scalar angle"
                ));
            }
            ([axis[0] / norm, axis[1] / norm, axis[2] / norm], deg[0])
        }
    };
    let (s, c) = deg.to_radians().sin_cos();
    let [x, y, z] = axis;
    let t = 1. - c;
    Ok(vec![
        c + x * x * t,
        x * y * t - z * s,
        x * z * t + y * s,
        0.,
        y * x * t + z * s,
        c + y * y * t,
        y * z * t - x * s,
        0.,
        z * x * t - y * s,
        z * y * t + x * s,
        c + z * z * t,
        0.,
        0.,
        0.,
        0.,
        1.,
    ])
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_plots_misc` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_plots_misc, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_plots_misc::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_plots_misc::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
