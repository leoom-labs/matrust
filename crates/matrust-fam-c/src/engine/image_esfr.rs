//! eSFR test chart value object (esfrChart) with measureNoise and
//! measureIlluminant. Behaviour: the public MathWorks reference pages only;
//! no vendor code is used.
//!
//! Chart geometry (the main uncertainty of this module). The reference pages
//! give no coordinates. The table below was measured by us on the two public
//! Imatest renderings of the enhanced ISO 12233 eSFR chart,
//! `new_ISO-12233_ext_wedges_16_9_sRGB.png` (16:9, style "Extended") and
//! `new_ISO-12233_enh_wedges_3_2_sRGB.png` (3:2, style "Enhanced"), linked from
//! <https://docs.imatest.com/docs/esfriso_instructions> (centroids of the
//! uniform-colour regions; tool/refs/image/image_esfr_layout.py). Gray
//! densities and colour CIELAB (D50) values are the tables on that page.
//!
//! Unit: 1/432 of the black frame height (one pixel of those 450-row
//! renderings). Origin: centre of the four registration marks; u right, v down.
//!
//! | feature | centre (u, v) | size |
//! | --- | --- | --- |
//! | registration marks (quartered discs, top-left/bottom-right black) | (+-132.5, +-99.4) | radius 12.3 |
//! | slanted squares, 5 columns x 3 rows, row-major 1..15 | columns 2-4: (0 or +-188.63, -+138.25) top/bottom, (0 or +-153.87, 0) middle; columns 1 and 5: Extended +-323.45 / +-294.0, Enhanced +-285.0 / +-259.81 (top-bottom / middle); rows 1 and 3 of columns 1, 3, 5 at v = -+153.86 | side 55.33, turned 5 degrees counter-clockwise on screen |
//! | gray patches 1..20 (printed numbers: 1 darkest, 20 lightest) | odd k on the right: (13, 86.5) (39.5, 79.5) (65.5, 65.5) (79.5, 39.5) (86.5, 13) and the same mirrored in v; even k = odd k-1 mirrored in u | side 25 |
//! | colour patches 1..16 (Imatest numbering) | see `COLOR` | side 25 |
//! | active area / black frame | Extended half width 371 / 384, Enhanced 310.5 / 324; half height 203 / 216 | |
//!
//! ROIs (our choice; the pages give none): axis-aligned rectangles centred on
//! the projected feature centre. Patches use the central 15 x 15 units; an edge
//! ROI is centred on the edge midpoint, 22 units across and 33.2 units along
//! the edge, which stays clear of the focus pattern (radius 14.5) in the square.
//! Edge ROIs 4k-3..4k belong to square k in the order left, top, right, bottom
//! (odd = vertical edge, even = horizontal). The left/right order follows the
//! documented exclusions (Enhanced: 1, 19, 41, 59 are the clipped outer edges of
//! the corner squares); top before bottom is our choice.
//!
//! Registration: the centres of the four quartered-disc marks are found as
//! X-corner saddle points (ring second-harmonic response, then a quadratic
//! saddle fit); the mark set is chosen through an exact four-point projective
//! fit (8x8 LU solve, no inversion) that must explain the image: a gray ring
//! rising in at least 12 steps, the mark polarity, dark inner squares and ROIs
//! inside the image.
//!
//! For pieces 07 (measureSharpness, measureChromaticAberration) and 08 (plots):
//! - `esfr_value(e, &value)` gives the `Arc<Chart>` of an argument;
//! - `Chart::edge_rois()` / `gray_rois()` / `color_rois()`: zero-based
//!   `[x, y, width, height]` pixel rectangles (`None` = excluded edge);
//! - `Chart::edge_is_vertical(i)`, `Chart::style()`, `Chart::points()`,
//!   `Chart::size()` (rows, columns), `Chart::class_max()`;
//! - `Chart::roi_pixels(e, roi)`: the ROI as column-major R, G, B planes (f64,
//!   image class units), read without copying the image;
//! - `reference_gray_lab()` / `reference_color_lab()`; `noise_rows(e, chart, out)`
//!   gives the 20 x 22 measureNoise numbers (see `NOISE_NAMES`) for plotNoise.
use super::image_basic::{self as basic, Kind};
use super::image_color::{arity, bounded, kind, nums, pairs, range, scalar, store};
use super::{Engine, Execution, Value};
use crate::syntax::{Expr, PathStep};
use crate::table_array::{TableArray, TableParts};
use crate::{
    Array, CellArray, CharacterRow, LogicalMatrix, Matrix, NumericClass, Result, StructArray,
};
use nalgebra::{SMatrix, SVector};
use std::sync::Arc;

const WHO: &str = "esfrChart";
pub(super) const PROPERTIES: [&str; 8] = [
    "Image",
    "SlantedEdgeROIs",
    "GrayROIs",
    "ColorROIs",
    "RegistrationPoints",
    "Style",
    "ReferenceGrayLab",
    "ReferenceColorLab",
];
const METHODS: [&str; 3] = ["measureNoise", "measureIlluminant", "displayChart"];

// ----- layout table (chart units, see the module header) -----
const MARK: [f64; 2] = [132.5, 99.4];
const SIDE: f64 = 55.33;
const TILT_DEGREES: f64 = 5.;
/// Second and fourth square column: (top/bottom rows, middle row).
const INNER: [f64; 2] = [188.63, 153.87];
/// Top/bottom row v: (columns 1, 3, 5; columns 2, 4).
const ROW_V: [f64; 2] = [153.86, 138.25];
const GRAY_RIGHT: [[f64; 2]; 10] = [
    [13.0, 86.5],
    [39.5, 79.5],
    [65.5, 65.5],
    [79.5, 39.5],
    [86.5, 13.0],
    [86.5, -13.0],
    [79.5, -39.5],
    [65.5, -65.5],
    [39.5, -79.5],
    [13.0, -86.5],
];
const COLOR: [[f64; 2]; 16] = [
    [-99.5, 73.5],
    [-99.5, 99.5],
    [-73.5, 99.5],
    [73.5, 99.5],
    [99.5, 99.5],
    [99.5, 73.5],
    [99.5, -73.5],
    [99.5, -99.5],
    [73.5, -99.5],
    [-73.5, -99.5],
    [-99.5, -99.5],
    [-99.5, -73.5],
    [-99.5, 125.5],
    [99.5, 125.5],
    [99.5, -125.5],
    [-99.5, -125.5],
];
/// Visual densities of the 20-patch grayscale, light to dark (Imatest page);
/// gray patch k (1 = darkest) has density `DENSITY[20 - k]`.
const DENSITY: [f64; 20] = [
    0.10, 0.16, 0.22, 0.28, 0.35, 0.41, 0.49, 0.57, 0.65, 0.74, 0.83, 0.93, 1.04, 1.16, 1.30, 1.44,
    1.61, 1.80, 2.03, 2.30,
];
/// CIELAB (D50) of colour patches 1..16 (Imatest page).
const COLOR_LAB: [[f64; 3]; 16] = [
    [38.36, 13.80, 14.65],
    [66.06, 17.74, 17.85],
    [50.09, -4.41, -22.51],
    [43.20, -13.46, 21.73],
    [55.36, 8.89, -24.82],
    [70.70, -32.89, -0.24],
    [82.23, 4.05, 79.84],
    [51.82, 49.79, -13.90],
    [50.55, -27.97, -28.14],
    [28.65, 15.60, -50.52],
    [55.05, -38.09, 31.62],
    [42.18, 54.89, 28.79],
    [62.56, 35.13, 58.05],
    [51.71, 47.69, 16.86],
    [30.38, 21.13, -20.31],
    [72.49, -23.46, 57.08],
];
const PATCH_HALF: f64 = 7.5;
const EDGE_ACROSS: f64 = 11.;
const EDGE_ALONG: f64 = 16.6;

/// Variables of the measureNoise table after `ROI`, in column order.
pub(super) const NOISE_NAMES: [&str; 22] = [
    "ROI",
    "MeanIntensity_R",
    "MeanIntensity_G",
    "MeanIntensity_B",
    "RMSNoise_R",
    "RMSNoise_G",
    "RMSNoise_B",
    "PercentNoise_R",
    "PercentNoise_G",
    "PercentNoise_B",
    "SignalToNoiseRatio_R",
    "SignalToNoiseRatio_G",
    "SignalToNoiseRatio_B",
    "SNR_R",
    "SNR_G",
    "SNR_B",
    "PSNR_R",
    "PSNR_G",
    "PSNR_B",
    "RMSNoise_Y",
    "RMSNoise_Cb",
    "RMSNoise_Cr",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Style {
    Enhanced,
    Extended,
}
impl Style {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Enhanced => "Enhanced",
            Self::Extended => "Extended",
        }
    }
    /// Outer square columns: (top/bottom rows, middle row).
    fn outer(self) -> [f64; 2] {
        match self {
            Self::Enhanced => [285.0, 259.81],
            Self::Extended => [323.45, 294.0],
        }
    }
    /// One-based edge ROIs the documentation excludes for this style.
    fn excluded(self) -> &'static [usize] {
        match self {
            Self::Enhanced => &[1, 19, 41, 59],
            Self::Extended => &[],
        }
    }
}

/// Registration marks: top-left, top-right, bottom-right, bottom-left (x, y),
/// one-based pixel coordinates.
pub(super) type Points = [[f64; 2]; 4];
/// Zero-based x, y, width, height.
pub(super) type Roi = [usize; 4];
type Rois = (Vec<Option<Roi>>, Vec<Roi>, Vec<Roi>);

#[derive(Clone, Debug)]
pub(super) struct Chart {
    image: Array, // m-by-n-by-3, immutable shared storage
    rows: usize,
    cols: usize,
    class: Kind,
    points: Points,
    style: Style,
    edges: Vec<Option<Roi>>, // 60
    gray: Vec<Roi>,          // 20
    color: Vec<Roi>,         // 16
}
impl Chart {
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.image.retained_bytes() + 96 * 40
    }
    pub(super) fn body(&self) -> String {
        format!(
            "  esfrChart with properties:\n\n                 Image: [{}x{}x3 {}]\n       SlantedEdgeROIs: [60x1 struct]\n              GrayROIs: [20x1 struct]\n             ColorROIs: [16x1 struct]\n    RegistrationPoints: [4x2 double]\n                 Style: '{}'\n      ReferenceGrayLab: [20x3 double]\n     ReferenceColorLab: [16x3 double]\n",
            self.rows,
            self.cols,
            match self.class {
                Kind::Typed(c) => c.name(),
                _ => "double",
            },
            self.style.name()
        )
    }
    pub(super) fn image(&self) -> &Array {
        &self.image
    }
    /// Largest value of the image class (1 for single and double).
    pub(super) fn class_max(&self) -> f64 {
        let (lo, width) = range(self.class);
        lo + width
    }
    /// Same registration and style (the image is compared by the caller).
    pub(super) fn same_geometry(&self, other: &Self) -> bool {
        self.points == other.points && self.style == other.style
    }
    /// R, G and B planes of one ROI, column-major, in image class units.
    pub(super) fn roi_pixels(&self, e: &Engine, roi: &Roi) -> Result<[Vec<f64>; 3]> {
        let px = Pixels::of(&self.image)?;
        let &[x, y, w, h] = roi;
        e.preflight_elements(3 * w * h)?;
        let plane = self.rows * self.cols;
        let mut out = [
            Vec::with_capacity(w * h),
            Vec::with_capacity(w * h),
            Vec::with_capacity(w * h),
        ];
        for (channel, values) in out.iter_mut().enumerate() {
            for col in x..x + w {
                basic::poll_column(e, col, h)?;
                let base = channel * plane + col * self.rows + y;
                values.extend((base..base + h).map(|i| px.get(i)));
            }
        }
        Ok(out)
    }
}

/// Accessors for the pieces that build on the object (07 sharpness and
/// chromatic aberration, 08 plots); not all are used inside this module.
#[allow(dead_code)]
impl Chart {
    /// (rows, columns) of the image.
    pub(super) fn size(&self) -> (usize, usize) {
        (self.rows, self.cols)
    }
    pub(super) fn points(&self) -> &Points {
        &self.points
    }
    pub(super) fn style(&self) -> Style {
        self.style
    }
    pub(super) fn edge_rois(&self) -> &[Option<Roi>] {
        &self.edges
    }
    pub(super) fn gray_rois(&self) -> &[Roi] {
        &self.gray
    }
    pub(super) fn color_rois(&self) -> &[Roi] {
        &self.color
    }
    /// Zero-based edge ROI index: left and right edges of a square are vertical.
    pub(super) fn edge_is_vertical(index: usize) -> bool {
        index.is_multiple_of(2)
    }
}

/// Read-only view of the stored image elements (the image is never copied).
enum Pixels<'a> {
    Double(&'a [f64]),
    Typed(&'a crate::TypedArray),
}
impl Pixels<'_> {
    fn of(a: &Array) -> Result<Pixels<'_>> {
        match a {
            Array::Numeric(m) => Ok(Pixels::Double(m.data())),
            Array::Typed(t) => Ok(Pixels::Typed(t)),
            _ => Err(format!("{WHO}: unsupported image storage")),
        }
    }
    #[inline]
    fn get(&self, i: usize) -> f64 {
        match self {
            Self::Double(d) => d[i],
            Self::Typed(t) => t.real(i),
        }
    }
}

/// Mean of R, G, B in [0, 1] at zero-based integer pixel (x, y).
struct Luma<'a> {
    px: Pixels<'a>,
    rows: usize,
    cols: usize,
    lo: f64,
    width: f64,
}
impl Luma<'_> {
    #[inline]
    fn at(&self, x: usize, y: usize) -> f64 {
        let i = x * self.rows + y;
        let plane = self.rows * self.cols;
        let sum = self.px.get(i) + self.px.get(i + plane) + self.px.get(i + 2 * plane);
        ((sum / 3. - self.lo) / self.width).clamp(0., 1.)
    }
    /// Bilinear sample at zero-based (x, y); None outside the image.
    fn bilinear(&self, x: f64, y: f64) -> Option<f64> {
        if x.is_nan() || y.is_nan() || x < 0. || y < 0. {
            return None;
        }
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        if x0 + 1 >= self.cols || y0 + 1 >= self.rows {
            return None;
        }
        let (fx, fy) = (x - x0 as f64, y - y0 as f64);
        Some(
            self.at(x0, y0) * (1. - fx) * (1. - fy)
                + self.at(x0 + 1, y0) * fx * (1. - fy)
                + self.at(x0, y0 + 1) * (1. - fx) * fy
                + self.at(x0 + 1, y0 + 1) * fx * fy,
        )
    }
    /// Mean of the (2r+1)^2 block around one-based (x, y); None outside.
    fn block(&self, x: f64, y: f64, r: usize) -> Option<f64> {
        let (cx, cy) = ((x - 1.).round(), (y - 1.).round());
        if cx.is_nan() || cy.is_nan() || cx < r as f64 || cy < r as f64 {
            return None;
        }
        let (cx, cy) = (cx as usize, cy as usize);
        if cx + r >= self.cols || cy + r >= self.rows {
            return None;
        }
        let mut sum = 0.;
        for x in cx - r..=cx + r {
            for y in cy - r..=cy + r {
                sum += self.at(x, y);
            }
        }
        Some(sum / ((2 * r + 1) * (2 * r + 1)) as f64)
    }
}

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "esfrChart" | "measureNoise" | "measureIlluminant" | "measureIlluminance"
    )
}
/// `displayChart(chart, ...)` with an esfrChart first argument; the name alone
/// belongs to the colorChecker module.
pub fn displays(e: &Engine, name: &str, a: &[Value]) -> bool {
    name == "displayChart" && a.first().is_some_and(|v| esfr_value(e, v).is_some())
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
    if name == "esfrChart" {
        return Ok(vec![construct(e, a)?]);
    }
    arity(name, a, 1, if name == "displayChart" { 11 } else { 2 })?;
    let Some(c) = esfr_value(e, &a[0]) else {
        return Err(if a.len() == 2 && name != "displayChart" {
            format!(
                "{name}: the (image, roiPositions) form is not supported yet; pass an esfrChart object"
            )
        } else {
            format!("{name}: expected an esfrChart object")
        });
    };
    if name == "displayChart" {
        display(e, &c, &a[1..], out)?;
        return Ok(vec![Value::Void]);
    }
    if a.len() > 1 {
        return Err(format!("{name}: too many input arguments"));
    }
    Ok(vec![if name == "measureNoise" {
        noise_table(e, &c, out)?
    } else {
        illuminant(e, &c)?
    }])
}

fn matrix(rows: usize, cols: usize, data: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(rows, cols, data)?))
}
fn columns<const N: usize>(rows: &[[f64; N]]) -> Vec<f64> {
    (0..N)
        .flat_map(|k| rows.iter().map(move |v| v[k]))
        .collect()
}
/// CIELAB of the gray patches from the published densities: Y = 10^-D,
/// L* = 116 f(Y) - 16, a* = b* = 0. Row k is patch k (1 = darkest).
pub(super) fn reference_gray_lab() -> [[f64; 3]; 20] {
    std::array::from_fn(|k| {
        let y = 10f64.powf(-DENSITY[19 - k]);
        [116. * super::image_color::lab_f(y) - 16., 0., 0.]
    })
}
#[allow(dead_code)] // for piece 07/08 (measureColor on an esfrChart, plots)
pub(super) fn reference_color_lab() -> &'static [[f64; 3]; 16] {
    &COLOR_LAB
}
fn boolean(name: &str, v: &Value) -> Result<bool> {
    let numeric = matches!(
        v,
        Value::Matrix(_)
            | Value::Logical(_)
            | Value::Container(Array::Typed(_) | Array::Numeric(_) | Array::Logical(_))
    );
    match numeric.then(|| scalar(name, v)) {
        Some(Ok(x)) if x == 0. || x == 1. => Ok(x == 1.),
        _ => Err(format!("{name}: expected logical or numeric scalar 0 or 1")),
    }
}
fn points(v: &Value) -> Result<Points> {
    let numeric = matches!(
        v,
        Value::Matrix(_) | Value::Container(Array::Numeric(_) | Array::Typed(_))
    );
    if v.dims().as_ref() != [4, 2] || !numeric {
        return Err(format!(
            "{WHO}: RegistrationPoints must be a 4-by-2 numeric matrix of [x y] rows"
        ));
    }
    let p = nums("RegistrationPoints", v)?;
    if p.iter().any(|x| !x.is_finite()) {
        return Err(format!("{WHO}: RegistrationPoints must be finite"));
    }
    Ok(std::array::from_fn(|i| [p[i], p[i + 4]]))
}

fn construct(e: &mut Engine, a: &[Value]) -> Result<Value> {
    arity(WHO, a, 1, 11)?;
    let d = a[0].dims();
    let class_ok = matches!(a[0], Value::Matrix(_) | Value::Container(Array::Numeric(_)))
        || matches!(&a[0], Value::Container(Array::Typed(t)) if matches!(t.class(), NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16));
    if !class_ok || !(d.len() == 2 || d.len() == 3 && d[2] == 3) || d[0] < 16 || d[1] < 16 {
        return Err(format!(
            "{WHO}: the image must be an m-by-n-by-3 RGB or m-by-n grayscale array of class single, double, uint8 or uint16"
        ));
    }
    let (rows, cols) = (d[0], d[1]);
    basic::admit(WHO, rows, cols, 3)?;
    let len = rows * cols * 3;
    let mut manual = None;
    let mut style = None;
    let mut sensitivity = 0.5;
    for (key, v) in pairs(e, WHO, &a[1..])? {
        match key.as_str() {
            "registrationpoints" => manual = Some(points(v)?),
            "sensitivity" => {
                let numeric = matches!(
                    v,
                    Value::Matrix(_) | Value::Container(Array::Numeric(_) | Array::Typed(_))
                );
                let value = numeric.then(|| scalar("Sensitivity", v).ok()).flatten();
                sensitivity = value.filter(|s| (0. ..=1.).contains(s)).ok_or_else(|| {
                    format!("{WHO}: Sensitivity must be a numeric scalar in [0,1]")
                })?;
            }
            "style" => {
                let name = basic::text(e, v).unwrap_or_default().to_ascii_lowercase();
                style = Some(match name.as_str() {
                    "enhanced" => Style::Enhanced,
                    "extended" => Style::Extended,
                    "wedgeenhanced" | "wedgeextended" => {
                        return Err(format!(
                            "{WHO}: Style '{name}' is not supported yet (supported: 'Enhanced', 'Extended')"
                        ));
                    }
                    _ => {
                        return Err(format!(
                            "{WHO}: Style must be 'Enhanced', 'Extended', 'WedgeEnhanced' or 'WedgeExtended'"
                        ));
                    }
                });
            }
            // ROI positions come from the projective fit alone, with or without it.
            "refinepoints" => {
                boolean("RefinePoints", v)?;
            }
            "cameraparameters" => {
                return Err(format!(
                    "{WHO}: CameraParameters (lens distortion compensation) is not supported yet"
                ));
            }
            _ => return Err(format!("{WHO}: unsupported option '{key}'")),
        }
    }
    let class = kind(&a[0]);
    let image = if d.len() == 2 {
        // Grayscale input: the documented object replicates it to three channels.
        // (An RGB image is shared, not copied.)
        bounded(e, WHO, len, 2)?;
        e.preflight_elements(len)?;
        let plane = nums(WHO, &a[0])?;
        let mut rgb = Vec::with_capacity(len);
        for _ in 0..3 {
            e.check_cancel()?;
            rgb.extend_from_slice(&plane);
        }
        store(e, &[rows, cols, 3], rgb, class)?.array(&e.cancel)?
    } else {
        a[0].clone().array(&e.cancel)?
    };
    let chart = {
        let px = Pixels::of(&image)?;
        if !matches!(class, Kind::Typed(c) if c != NumericClass::Single) {
            for i in 0..len {
                basic::poll(e, i)?;
                if !px.get(i).is_finite() {
                    return Err(format!("{WHO}: image values must be finite"));
                }
            }
        }
        let (lo, width) = range(class);
        let luma = Luma {
            px,
            rows,
            cols,
            lo,
            width,
        };
        let points = match manual {
            Some(p) => p,
            None => detect(e, &luma, sensitivity)?,
        };
        let (style, (edges, gray, color)) = match style {
            Some(s) => (s, layout(&points, s, rows, cols)?),
            None => choose_style(&luma, &points)?,
        };
        (points, style, edges, gray, color)
    };
    let (points, style, edges, gray, color) = chart;
    esfr_new(
        e,
        Chart {
            image,
            rows,
            cols,
            class,
            points,
            style,
            edges,
            gray,
            color,
        },
    )
}

// ----- geometry -----

const OUTSIDE: &str = "esfrChart: the registration points must be the top-left, top-right, bottom-right and bottom-left marks of a chart that lies inside the image (check RegistrationPoints and Style)";

/// Exact projective map from chart units to one-based image coordinates.
struct Projective([f64; 8]);
impl Projective {
    /// Convex, clockwise on screen (TL, TR, BR, BL) and solvable; else None.
    fn fit(p: &Points) -> Option<Self> {
        for i in 0..4 {
            let (a, b, c) = (p[i], p[(i + 1) % 4], p[(i + 2) % 4]);
            let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
            if cross.is_nan() || cross <= 1e-6 {
                return None;
            }
        }
        let model = [
            [-MARK[0], -MARK[1]],
            [MARK[0], -MARK[1]],
            [MARK[0], MARK[1]],
            [-MARK[0], MARK[1]],
        ];
        let mut a = SMatrix::<f64, 8, 8>::zeros();
        let mut b = SVector::<f64, 8>::zeros();
        for (i, ([u, v], [x, y])) in model.into_iter().zip(*p).enumerate() {
            for (j, value) in [u, v, 1., 0., 0., 0., -x * u, -x * v]
                .into_iter()
                .enumerate()
            {
                a[(2 * i, j)] = value;
            }
            for (j, value) in [0., 0., 0., u, v, 1., -y * u, -y * v]
                .into_iter()
                .enumerate()
            {
                a[(2 * i + 1, j)] = value;
            }
            b[2 * i] = x;
            b[2 * i + 1] = y;
        }
        let t = a.lu().solve(&b)?;
        t.iter()
            .all(|v| v.is_finite())
            .then(|| Self(std::array::from_fn(|i| t[i])))
    }
    fn project(&self, u: f64, v: f64) -> Option<[f64; 2]> {
        let t = &self.0;
        let z = t[6] * u + t[7] * v + 1.;
        if z.is_nan() || z <= 1e-6 {
            return None;
        }
        let q = [
            (t[0] * u + t[1] * v + t[2]) / z,
            (t[3] * u + t[4] * v + t[5]) / z,
        ];
        q.iter().all(|v| v.is_finite()).then_some(q)
    }
    /// Axis-aligned ROI of half extents (hu, hv) chart units around (u, v).
    fn roi(&self, [u, v]: [f64; 2], hu: f64, hv: f64, rows: usize, cols: usize) -> Option<Roi> {
        let q = self.project(u, v)?;
        let a = self.project(u + hu, v)?;
        let b = self.project(u, v + hv)?;
        let w = (2. * (a[0] - q[0]).hypot(a[1] - q[1]) + 1e-8)
            .floor()
            .max(1.);
        let h = (2. * (b[0] - q[0]).hypot(b[1] - q[1]) + 1e-8)
            .floor()
            .max(1.);
        let x = (q[0] - (w - 1.) / 2.).round();
        let y = (q[1] - (h - 1.) / 2.).round();
        (x >= 1. && y >= 1. && x + w - 1. <= cols as f64 && y + h - 1. <= rows as f64)
            .then(|| [x as usize - 1, y as usize - 1, w as usize, h as usize])
    }
}

fn gray_centres() -> [[f64; 2]; 20] {
    std::array::from_fn(|k| {
        let [u, v] = GRAY_RIGHT[k / 2];
        [if k % 2 == 0 { u } else { -u }, v]
    })
}
fn square_centres(style: Style) -> [[f64; 2]; 15] {
    let outer = style.outer();
    std::array::from_fn(|k| {
        let (row, col) = (k / 5, k % 5);
        let middle = usize::from(row == 1);
        let u = match col {
            0 => -outer[middle],
            1 => -INNER[middle],
            2 => 0.,
            3 => INNER[middle],
            _ => outer[middle],
        };
        let v = match row {
            0 => -ROW_V[col % 2],
            1 => 0.,
            _ => ROW_V[col % 2],
        };
        [u, v]
    })
}
/// Unit vectors along a square's right and down sides.
fn square_axes() -> ([f64; 2], [f64; 2]) {
    let (s, c) = TILT_DEGREES.to_radians().sin_cos();
    ([c, -s], [s, c])
}
/// Edge ROI centres and half extents: left, top, right, bottom of each square.
fn edge_table(style: Style) -> Vec<([f64; 2], f64, f64)> {
    let (e1, e2) = square_axes();
    let half = SIDE / 2.;
    square_centres(style)
        .iter()
        .flat_map(|&[u, v]| {
            [
                (
                    [u - half * e1[0], v - half * e1[1]],
                    EDGE_ACROSS,
                    EDGE_ALONG,
                ),
                (
                    [u - half * e2[0], v - half * e2[1]],
                    EDGE_ALONG,
                    EDGE_ACROSS,
                ),
                (
                    [u + half * e1[0], v + half * e1[1]],
                    EDGE_ACROSS,
                    EDGE_ALONG,
                ),
                (
                    [u + half * e2[0], v + half * e2[1]],
                    EDGE_ALONG,
                    EDGE_ACROSS,
                ),
            ]
        })
        .collect()
}
fn layout(p: &Points, style: Style, rows: usize, cols: usize) -> Result<Rois> {
    let t = Projective::fit(p).ok_or(OUTSIDE)?;
    let mut edges = Vec::with_capacity(60);
    for (i, (centre, hu, hv)) in edge_table(style).into_iter().enumerate() {
        edges.push(if style.excluded().contains(&(i + 1)) {
            None
        } else {
            Some(t.roi(centre, hu, hv, rows, cols).ok_or(OUTSIDE)?)
        });
    }
    let patch = |centres: &[[f64; 2]]| -> Result<Vec<Roi>> {
        centres
            .iter()
            .map(|&c| {
                t.roi(c, PATCH_HALF, PATCH_HALF, rows, cols)
                    .ok_or_else(|| OUTSIDE.into())
            })
            .collect()
    };
    Ok((edges, patch(&gray_centres())?, patch(&COLOR)?))
}
/// Without a Style argument: the style whose outer squares are where the image
/// is dark between light surroundings, if its ROIs fit the image.
fn choose_style(luma: &Luma, p: &Points) -> Result<(Style, Rois)> {
    let t = Projective::fit(p).ok_or(OUTSIDE)?;
    let (e1, e2) = square_axes();
    let score = |style: Style| -> f64 {
        let (mut inside, mut outside) = ((0., 0), (0., 0));
        let add = |acc: &mut (f64, i32), u: f64, v: f64| {
            if let Some(value) = t.project(u, v).and_then(|q| luma.block(q[0], q[1], 1)) {
                acc.0 += value;
                acc.1 += 1;
            }
        };
        for k in [0, 4, 5, 9, 10, 14] {
            let [u, v] = square_centres(style)[k];
            let inward = if u < 0. { 1. } else { -1. };
            for (a, b) in [(1., 1.), (1., -1.), (-1., 1.), (-1., -1.)] {
                let (a, b) = (0.35 * SIDE * a, 0.35 * SIDE * b);
                add(
                    &mut inside,
                    u + a * e1[0] + b * e2[0],
                    v + a * e1[1] + b * e2[1],
                );
            }
            let far = 0.8 * SIDE;
            add(&mut outside, u + far * e2[0], v + far * e2[1]);
            add(&mut outside, u - far * e2[0], v - far * e2[1]);
            add(
                &mut outside,
                u + inward * far * e1[0],
                v + inward * far * e1[1],
            );
        }
        if inside.1 < 24 || outside.1 == 0 {
            return f64::NEG_INFINITY;
        }
        outside.0 / f64::from(outside.1) - inside.0 / f64::from(inside.1)
    };
    let (extended, enhanced) = (score(Style::Extended), score(Style::Enhanced));
    let order = if enhanced > extended {
        [Style::Enhanced, Style::Extended]
    } else {
        [Style::Extended, Style::Enhanced]
    };
    let mut last = OUTSIDE.to_owned();
    for style in order {
        match layout(p, style, luma.rows, luma.cols) {
            Ok(rois) => return Ok((style, rois)),
            Err(error) => last = error,
        }
    }
    Err(last)
}

// ----- registration mark detection -----

fn not_found() -> String {
    format!("{WHO}: could not detect an eSFR chart; specify RegistrationPoints")
}
/// Ring of radius ~5 with 16 points at multiples of 22.5 degrees (within 0.7).
const RING: [[isize; 2]; 16] = [
    [5, 0],
    [5, 2],
    [4, 4],
    [2, 5],
    [0, 5],
    [-2, 5],
    [-4, 4],
    [-5, 2],
    [-5, 0],
    [-5, -2],
    [-4, -4],
    [-2, -5],
    [0, -5],
    [2, -5],
    [4, -4],
    [5, -2],
];
const MAX_CANDIDATES: usize = 24;

/// Saddle point of a quadratic fitted to the luminance around zero-based
/// (cx, cy), iterated to a fixed point: the centre of an X corner.
fn refine(luma: &Luma, start: [f64; 2], spacing: f64) -> Option<[f64; 2]> {
    let [mut cx, mut cy] = start;
    for _ in 0..12 {
        let mut ata = SMatrix::<f64, 6, 6>::zeros();
        let mut atz = SVector::<f64, 6>::zeros();
        for dy in -4..=4_i32 {
            for dx in -4..=4_i32 {
                if dx * dx + dy * dy > 18 {
                    continue;
                }
                let (x, y) = (f64::from(dx), f64::from(dy));
                let z = luma.bilinear(cx + x * spacing, cy + y * spacing)?;
                let row = SVector::<f64, 6>::from([1., x, y, x * x, x * y, y * y]);
                ata += row * row.transpose();
                atz += row * z;
            }
        }
        let s = ata.cholesky()?.solve(&atz);
        let (b, c, d, m, f) = (s[1], s[2], s[3], s[4], s[5]);
        let det = 4. * d * f - m * m;
        if det.is_nan() || det >= -1e-12 {
            return None; // not a saddle
        }
        let mut step = [-(2. * f * b - m * c) / det, -(2. * d * c - m * b) / det];
        let norm = step[0].hypot(step[1]);
        if !norm.is_finite() {
            return None;
        }
        if norm > 1.5 {
            step = [step[0] * 1.5 / norm, step[1] * 1.5 / norm];
        }
        cx += step[0] * spacing;
        cy += step[1] * spacing;
        if (cx - start[0]).hypot(cy - start[1]) > 4. * spacing {
            return None;
        }
        if norm < 0.005 {
            return Some([cx, cy]);
        }
    }
    None
}

fn detect(e: &Engine, luma: &Luma, sensitivity: f64) -> Result<Points> {
    let (rows, cols) = (luma.rows, luma.cols);
    // Block means bound the work on large images and keep marks >= ring size.
    let step = rows.max(cols).div_ceil(1600).max(1);
    let (sh, sw) = (rows / step, cols / step);
    if sh < 32 || sw < 32 {
        return Err(not_found());
    }
    bounded(e, "esfrChart detection", sh * sw, 2)?;
    e.preflight_elements(2 * sh * sw)?;
    let mut plane = vec![0.; sh * sw];
    let scale = 1. / (step * step) as f64;
    for x in 0..sw {
        basic::poll_column(e, x, sh * step * step)?;
        for y in 0..sh {
            let mut sum = 0.;
            for bx in 0..step {
                for by in 0..step {
                    sum += luma.at(x * step + bx, y * step + by);
                }
            }
            plane[x * sh + y] = sum * scale;
        }
    }
    // Second minus first angular harmonic on the ring: X corners score
    // 0.64 x contrast, straight edges and flat areas score <= 0.
    let trig: [[f64; 4]; 16] = std::array::from_fn(|k| {
        let t = k as f64 * std::f64::consts::FRAC_PI_8;
        [(2. * t).cos(), (2. * t).sin(), t.cos(), t.sin()]
    });
    let offsets: [isize; 16] = std::array::from_fn(|k| RING[k][0] * sh as isize + RING[k][1]);
    let threshold = 0.5 * (0.7 - 0.6 * sensitivity);
    let mut response = vec![0.; sh * sw];
    for x in 5..sw - 5 {
        basic::poll_column(e, x, sh * 16)?;
        for y in 5..sh - 5 {
            let i = x * sh + y;
            let mut acc = [0.; 4];
            for (offset, harmonics) in offsets.iter().zip(&trig) {
                let s = plane[(i as isize + offset) as usize];
                for (a, t) in acc.iter_mut().zip(harmonics) {
                    *a += s * t;
                }
            }
            response[i] = (acc[0].hypot(acc[1]) - acc[2].hypot(acc[3])) / 8.;
        }
    }
    let mut peaks = Vec::new();
    for x in 5..sw - 5 {
        basic::poll_column(e, x, sh)?;
        for y in 5..sh - 5 {
            let r = response[x * sh + y];
            if r <= threshold {
                continue;
            }
            let mut best = true;
            'window: for nx in x - 4..=x + 4 {
                for ny in y - 4..=y + 4 {
                    let other = response[nx * sh + ny];
                    if other > r || other == r && (nx, ny) < (x, y) {
                        best = false;
                        break 'window;
                    }
                }
            }
            if best {
                peaks.push((r, x, y));
            }
        }
    }
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
    peaks.truncate(MAX_CANDIDATES);
    let mut candidates = Vec::with_capacity(peaks.len());
    for (_, x, y) in peaks {
        e.check_cancel()?;
        let centre = (step as f64 - 1.) / 2.;
        let mut q = Some([(x * step) as f64 + centre, (y * step) as f64 + centre]);
        if step > 1 {
            q = q.and_then(|q| refine(luma, q, step as f64));
        }
        if let Some(q) = q.and_then(|q| refine(luma, q, 1.)) {
            candidates.push([q[0] + 1., q[1] + 1.]);
        }
    }
    if candidates.len() < 4 {
        return Err(not_found());
    }
    // Choose the four marks whose projective fit explains the image: the gray
    // ring rises from patch 1 to patch 20 in many distinct steps, each mark
    // has its black quadrants top-left and bottom-right in the chart frame,
    // the inner squares are darker than the background between them, and the
    // ROIs of one style fit the image. This also turns an upside-down chart.
    let centres = gray_centres();
    let (e1, e2) = square_axes();
    let n = candidates.len();
    let mut best: Option<(i32, Points)> = None;
    for a in 0..n {
        for b in a + 1..n {
            for c in b + 1..n {
                for d in c + 1..n {
                    e.check_cancel()?;
                    let mut q = [candidates[a], candidates[b], candidates[c], candidates[d]];
                    let centre = [
                        q.iter().map(|p| p[0]).sum::<f64>() / 4.,
                        q.iter().map(|p| p[1]).sum::<f64>() / 4.,
                    ];
                    // Ascending angle with y down is clockwise on screen.
                    q.sort_by(|a, b| {
                        (a[1] - centre[1])
                            .atan2(a[0] - centre[0])
                            .total_cmp(&(b[1] - centre[1]).atan2(b[0] - centre[0]))
                    });
                    for start in 0..4 {
                        let p: Points = std::array::from_fn(|i| q[(start + i) % 4]);
                        let Some(t) = Projective::fit(&p) else {
                            continue;
                        };
                        let sample = |u: f64, v: f64, r: usize| {
                            t.project(u, v).and_then(|q| luma.block(q[0], q[1], r))
                        };
                        let mut ring = [0.; 20];
                        let mut complete = true;
                        for (value, &[u, v]) in ring.iter_mut().zip(&centres) {
                            match sample(u, v, step + 1) {
                                Some(s) => *value = s,
                                None => {
                                    complete = false;
                                    break;
                                }
                            }
                        }
                        if !complete {
                            continue;
                        }
                        let rises = ring.windows(2).filter(|w| w[1] - w[0] > 0.003).count();
                        let falls = ring.windows(2).filter(|w| w[0] - w[1] > 0.003).count();
                        let score = rises as i32 - falls as i32;
                        if rises < 12
                            || falls > 3
                            || ring[19] - ring[0] < 0.1
                            || best.as_ref().is_some_and(|b| b.0 >= score)
                        {
                            continue;
                        }
                        let polarity =
                            [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]]
                                .iter()
                                .all(|&[su, sv]| {
                                    let at = |du: f64, dv: f64| {
                                        sample(
                                            su * MARK[0] + 5. * du,
                                            sv * MARK[1] + 5. * dv,
                                            step - 1,
                                        )
                                    };
                                    match (at(-1., -1.), at(1., 1.), at(1., -1.), at(-1., 1.)) {
                                        (Some(d1), Some(d2), Some(l1), Some(l2)) => {
                                            l1.min(l2) - d1.max(d2) >= 0.15
                                        }
                                        _ => false,
                                    }
                                });
                        if !polarity {
                            continue;
                        }
                        // Background between the squares and the ring, against
                        // two interior points of each of the nine inner squares.
                        let background = [[111.5, 0.], [-111.5, 0.], [0., 111.5], [0., -111.5]]
                            .iter()
                            .filter_map(|&[u, v]| sample(u, v, step))
                            .collect::<Vec<_>>();
                        let mut squares = Vec::with_capacity(18);
                        for (k, [u, v]) in square_centres(Style::Extended).into_iter().enumerate() {
                            if k % 5 == 0 || k % 5 == 4 {
                                continue;
                            }
                            for sign in [-1., 1.] {
                                let r = sign * 0.35 * SIDE;
                                squares.extend(sample(
                                    u + r * (e1[0] + e2[0]),
                                    v + r * (e1[1] + e2[1]),
                                    step,
                                ));
                            }
                        }
                        if background.len() < 4 || squares.len() < 18 {
                            continue;
                        }
                        let contrast =
                            background.iter().sum::<f64>() / 4. - squares.iter().sum::<f64>() / 18.;
                        if contrast >= 0.05
                            && [Style::Extended, Style::Enhanced]
                                .iter()
                                .any(|&style| layout(&p, style, rows, cols).is_ok())
                        {
                            best = Some((score, p));
                        }
                    }
                }
            }
        }
    }
    best.map(|b| b.1).ok_or_else(not_found)
}

// ----- properties -----

fn points_value(p: &Points) -> Result<Value> {
    matrix(4, 2, columns(p))
}
fn roi_struct(e: &Engine, c: &Chart, rois: &[Option<Roi>]) -> Result<Value> {
    let mut slots = Vec::with_capacity(2 * rois.len());
    for roi in rois {
        e.check_cancel()?;
        let (position, intensity) = match roi {
            Some(roi) => {
                let &[x, y, w, h] = roi;
                let [mut r, g, b] = c.roi_pixels(e, roi)?;
                r.extend(g);
                r.extend(b);
                (
                    vec![(x + 1) as f64, (y + 1) as f64, w as f64, h as f64],
                    store(e, &[h, w, 3], r, c.class)?,
                )
            }
            // Documented for excluded edges: ROI is NaN and ROIIntensity is [].
            None => (vec![f64::NAN; 4], matrix(0, 0, Vec::new())?),
        };
        slots.push(Arc::new(matrix(1, 4, position)?.array(&e.cancel)?));
        slots.push(Arc::new(intensity.array(&e.cancel)?));
    }
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        rois.len(),
        1,
        vec!["ROI".into(), "ROIIntensity".into()],
        slots,
        &e.cancel,
    )?)))
}
pub(super) fn property(e: &Engine, c: &Chart, name: &str) -> Result<Value> {
    let some = |rois: &[Roi]| rois.iter().copied().map(Some).collect::<Vec<_>>();
    match name {
        "Image" => Ok(Value::from(c.image.clone())),
        "RegistrationPoints" => points_value(&c.points),
        "Style" => Ok(Value::Text(c.style.name().into())),
        "ReferenceGrayLab" => matrix(20, 3, columns(&reference_gray_lab())),
        "ReferenceColorLab" => matrix(16, 3, columns(&COLOR_LAB)),
        "SlantedEdgeROIs" => roi_struct(e, c, &c.edges),
        "GrayROIs" => roi_struct(e, c, &some(&c.gray)),
        "ColorROIs" => roi_struct(e, c, &some(&c.color)),
        _ => Err(format!("{WHO}: unrecognized property '{name}'")),
    }
}

// ----- measurements -----

fn mean_std(values: &[f64]) -> (f64, f64) {
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let ss = values.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>();
    // Sample standard deviation (N-1), the std default; a single pixel has none.
    (mean, if n > 1. { (ss / (n - 1.)).sqrt() } else { 0. })
}
/// The 20-by-22 measureNoise numbers, row-major by gray patch, columns in
/// `NOISE_NAMES` order.
pub(super) fn noise_rows(e: &mut Engine, c: &Chart, out: &mut Execution) -> Result<Vec<[f64; 22]>> {
    let peak = c.class_max();
    let mut rows = Vec::with_capacity(20);
    for (i, roi) in c.gray.iter().enumerate() {
        e.check_cancel()?;
        let planes = c.roi_pixels(e, roi)?;
        let mut row = [0.; 22];
        row[0] = (i + 1) as f64;
        for (channel, plane) in planes.iter().enumerate() {
            let (mean, rms) = mean_std(plane);
            row[1 + channel] = mean;
            row[4 + channel] = rms;
            row[7 + channel] = rms / peak * 100.;
            row[10 + channel] = mean / rms;
            row[13 + channel] = 20. * (mean / rms).log10();
            row[16 + channel] = 20. * (peak / rms).log10();
        }
        // Y'CbCr noise: rgb2ycbcr of the ROI in the image class (ITU-R BT.601).
        let [mut rgb, g, b] = planes;
        rgb.extend(g);
        rgb.extend(b);
        let block = store(e, &[roi[3], roi[2], 3], rgb, c.class)?;
        let ycbcr = super::image_color::call(e, "rgb2ycbcr", &[block], 1, out)?.remove(0);
        let ycbcr = nums("measureNoise", &ycbcr)?;
        let n = roi[2] * roi[3];
        for channel in 0..3 {
            row[19 + channel] = mean_std(&ycbcr[channel * n..(channel + 1) * n]).1;
        }
        rows.push(row);
    }
    Ok(rows)
}
fn noise_table(e: &mut Engine, c: &Chart, out: &mut Execution) -> Result<Value> {
    let rows = noise_rows(e, c, out)?;
    let columns = (0..22)
        .map(|k| matrix(20, 1, rows.iter().map(|r| r[k]).collect())?.array(&e.cancel))
        .collect::<Result<Vec<_>>>()?;
    let table = TableArray::new(TableParts::new(
        NOISE_NAMES.map(String::from).to_vec(),
        columns,
        20,
    ))?;
    Ok(Value::Container(Array::Table(table)))
}
/// Mean over the 20 gray patches of the per-patch channel means.
fn illuminant(e: &mut Engine, c: &Chart) -> Result<Value> {
    let mut sum = [0.; 3];
    for roi in &c.gray {
        e.check_cancel()?;
        for (total, plane) in sum.iter_mut().zip(c.roi_pixels(e, roi)?) {
            *total += plane.iter().sum::<f64>() / plane.len() as f64;
        }
    }
    matrix(1, 3, sum.map(|v| v / 20.).to_vec())
}

// ----- display -----

fn display(e: &mut Engine, c: &Chart, a: &[Value], out: &mut Execution) -> Result<()> {
    let (mut edges, mut gray, mut color, mut registration) = (true, true, true, true);
    for (key, v) in pairs(e, "displayChart", a)? {
        match key.as_str() {
            "displayedgerois" => edges = boolean("displayEdgeROIs", v)?,
            "displaygrayrois" => gray = boolean("displayGrayROIs", v)?,
            "displaycolorrois" => color = boolean("displayColorROIs", v)?,
            "displayregistrationpoints" => {
                registration = boolean("displayRegistrationPoints", v)?;
            }
            "parent" => return Err("displayChart: Parent is not supported yet".into()),
            _ => return Err(format!("displayChart: unsupported option '{key}'")),
        }
    }
    e.image_draw("imshow", &[Value::from(c.image.clone())], out)?;
    let held = e.figure.as_ref().is_some_and(|f| f.hold);
    e.call("hold", vec![Value::Text("on".into())], out)?;
    let some = |rois: &[Roi]| rois.iter().copied().map(Some).collect::<Vec<_>>();
    // Documented colours: pale yellow edges, blue gray patches, dark yellow colours.
    let groups = [
        (edges, c.edges.clone(), [1., 1., 0.6]),
        (gray, some(&c.gray), [0., 0., 1.]),
        (color, some(&c.color), [0.8, 0.7, 0.]),
    ];
    let result = (|| {
        for (shown, rois, rgb) in groups {
            if !shown {
                continue;
            }
            for (i, roi) in rois.iter().enumerate() {
                e.check_cancel()?;
                let Some([x, y, w, h]) = *roi else { continue };
                let (x, y, w, h) = ((x + 1) as f64, (y + 1) as f64, w as f64, h as f64);
                e.call(
                    "rectangle",
                    vec![
                        Value::Text("Position".into()),
                        matrix(1, 4, vec![x, y, w, h])?,
                        Value::Text("EdgeColor".into()),
                        matrix(1, 3, rgb.to_vec())?,
                    ],
                    out,
                )?;
                e.call(
                    "text",
                    vec![
                        Value::Matrix(Matrix::scalar(x + w / 2.)),
                        Value::Matrix(Matrix::scalar(y + h / 2.)),
                        Value::Text((i + 1).to_string()),
                        Value::Text("Color".into()),
                        matrix(1, 3, rgb.to_vec())?,
                    ],
                    out,
                )?;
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

// ----- object protocol -----

pub(super) fn object_method(
    e: &mut Engine,
    c: &Chart,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let logical = |b| Ok(Some(Value::Logical(LogicalMatrix::scalar(b))));
    match name {
        "class" if rest.is_empty() => Ok(Some(Value::Text(WHO.into()))),
        "isa" if rest.len() == 1 => {
            logical(super::image_color::text(e, name, &rest[0])? == "esfrchart")
        }
        "isobject" if rest.is_empty() => logical(true),
        "isstruct" | "iscell" | "isnumeric" | "ischar" | "islogical" | "isfloat"
            if rest.is_empty() =>
        {
            logical(false)
        }
        "isprop" | "ismethod" if rest.len() == 1 => {
            let n = basic::text(e, &rest[0])
                .ok_or_else(|| format!("{WHO}: expected a property or method name"))?;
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
        "measureNoise" if rest.is_empty() => Ok(Some(noise_table(e, c, out)?)),
        "measureIlluminant" | "measureIlluminance" if rest.is_empty() => {
            Ok(Some(illuminant(e, c)?))
        }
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
    if METHODS.contains(&name) || name == "measureIlluminance" {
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
/// Every property is read-only: a chart is rebuilt with esfrChart.
pub(super) fn assign(
    e: &mut Engine,
    steps: &[PathStep],
    out: &mut Execution,
) -> Result<std::convert::Infallible> {
    let name = match steps.first() {
        Some(PathStep::Field(n)) => n.clone(),
        Some(PathStep::Dynamic(expr)) => e.dynamic_field_name(expr, out)?,
        _ => return Err(format!("{WHO}: use property access (chart.Name)")),
    };
    Err(if PROPERTIES.contains(&name.as_str()) {
        format!("{WHO}: property '{name}' is read-only; create a new chart with esfrChart(I, ...)")
    } else {
        format!("{WHO}: unrecognized property '{name}'")
    })
}

use crate::engine::objects::{
    ObjExtAssign, ObjExtEqual, ObjExtMember, ObjExtMethod, ObjExtValueAssign, ObjRhs,
    SharedObjectState,
};

/// The esfrChart object an argument holds, if any.
pub(in crate::engine) fn esfr_value(
    e: &crate::engine::Engine,
    v: &crate::engine::Value,
) -> Option<std::sync::Arc<Chart>> {
    crate::engine::objects::obj_ext::<std::sync::Arc<Chart>>(e, v).cloned()
}
/// A new esfrChart object (a fresh entry: value semantics).
pub(in crate::engine) fn esfr_new(
    e: &mut crate::engine::Engine,
    x: Chart,
) -> crate::Result<crate::engine::Value> {
    crate::engine::objects::obj_new_ext(e, Box::new(std::sync::Arc::new(x)))
}

/// esfrChart object: value semantics.
impl SharedObjectState for Chart {
    fn class_name(&self) -> &'static str {
        "esfrChart"
    }
    fn bytes(&self) -> usize {
        Chart::bytes(self)
    }
    fn equal_engine(&self) -> Option<ObjExtEqual> {
        Some(esfr_equal)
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
        Some(esfr_member)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(esfr_method)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(esfr_assign_in_place)
    }
    fn value_assign(&self) -> Option<ObjExtValueAssign> {
        Some(esfr_value_assign)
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
        Some("an esfrChart".into())
    }
}

/// Same geometry and equal images.
fn esfr_equal(e: &mut Engine, id: u64, other: u64) -> Result<Option<bool>> {
    let (Some(a), Some(b)) = (
        crate::engine::objects::obj_ext_any::<Arc<Chart>>(e, id).cloned(),
        crate::engine::objects::obj_ext_any::<Arc<Chart>>(e, other).cloned(),
    ) else {
        return Ok(None);
    };
    Ok(Some(
        a.same_geometry(&b) && e.equal_arrays(a.image(), b.image())?,
    ))
}

fn esfr_member(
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

fn esfr_method(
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

fn esfr_assign_in_place(
    e: &mut crate::engine::Engine,
    _id: u64,
    _name: &str,
    steps: &[crate::syntax::PathStep],
    _value: crate::Array,
    out: &mut crate::engine::Execution,
) -> crate::Result<()> {
    match assign(e, steps, out)? {}
}

fn esfr_value_assign(
    e: &mut crate::engine::Engine,
    _id: u64,
    steps: &[crate::syntax::PathStep],
    _rhs: ObjRhs<'_>,
    out: &mut crate::engine::Execution,
) -> crate::Result<Option<crate::engine::Value>> {
    match assign(e, steps, out)? {}
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_esfr` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_esfr, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_esfr::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_esfr::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}

/// `graphics_call_with_line_defaults` object query pre-hook for `esfrChart`.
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
        .is_some_and(|v| esfr_value(engine, v).is_some())
        && engine.resolve_function(name)?.is_none()
    {
        return engine
            .obj_call(name, args, out)?
            .ok_or_else(|| format!("esfrChart: invalid {name} query"))
            .map(Some);
    }
    Ok(None)
}
