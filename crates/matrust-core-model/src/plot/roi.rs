//! `images.roi` objects owned by an axes. Native `.mrfig` and session files
//! store them without their callbacks and `UserData` (`files/axes_look.rs`).
//!
//! A ROI has no renderer of its own. [`RoiObject::display_series`] lowers it
//! to ordinary patch and line series, which the SVG and desktop renderers
//! draw with their existing series code. ROIs never change the axes limits.
//!
//! Adding a class: one [`RoiShape`] variant, its row in the `match`es of
//! `graphics_objects/roi_shape.rs` (`class_name`, `outline`) and of this file
//! (`is_defined`, `vertices`, `contains`), and its property list in
//! `engine/image_roi/props.rs`.
use super::{Axes, LinePattern, MarkerShape, PlotKind, Series, TextObject, VerticalAlign};
pub use crate::graphics_objects::{RoiOutline, RoiShape};
use crate::{Matrix, ObjectIdentity, Result};
use std::sync::atomic::AtomicBool;

pub const MAX_ROIS: usize = 256;
/// Bound on the rows of a stored `Position` matrix.
pub const MAX_ROI_POINTS: usize = 65_536;
/// Perimeter points of a circle or ellipse outline (`Vertices`).
pub const ROI_CURVE_POINTS: usize = 100;
pub const MAX_ROI_LISTENERS: usize = 64;

/// Exact sine and cosine at multiples of 90 degrees.
pub fn roi_sin_cos(degrees: f64) -> (f64, f64) {
    let r = degrees.rem_euclid(360.);
    if r == 0. {
        (0., 1.)
    } else if r == 90. {
        (1., 0.)
    } else if r == 180. {
        (0., -1.)
    } else if r == 270. {
        (-1., 0.)
    } else {
        r.to_radians().sin_cos()
    }
}

/// The interior of a closed ROI: a rectangle or an ellipse in its own
/// rotated frame.
#[derive(Clone, Copy, Debug)]
pub struct RoiRegion {
    center: [f64; 2],
    half: [f64; 2],
    sin: f64,
    cos: f64,
    rectangular: bool,
}

impl RoiRegion {
    /// Coordinates of `point` in the region's own unrotated, centred frame.
    fn local(&self, point: [f64; 2]) -> [f64; 2] {
        let (dx, dy) = (point[0] - self.center[0], point[1] - self.center[1]);
        [
            dx * self.cos + dy * self.sin,
            -dx * self.sin + dy * self.cos,
        ]
    }

    /// The x and y ranges that hold the whole region.
    pub fn bounds(&self) -> ([f64; 2], [f64; 2]) {
        let [a, b] = self.half;
        let (s, c) = (self.sin, self.cos);
        let [ex, ey] = if self.rectangular {
            [(a * c).abs() + (b * s).abs(), (a * s).abs() + (b * c).abs()]
        } else {
            [(a * c).hypot(b * s), (a * s).hypot(b * c)]
        };
        (
            [self.center[0] - ex, self.center[0] + ex],
            [self.center[1] - ey, self.center[1] + ey],
        )
    }

    /// Whether `point` is inside the region or on its boundary (`inROI`).
    pub fn contains(&self, point: [f64; 2]) -> bool {
        let [x, y] = self.local(point);
        let [a, b] = self.half;
        if self.rectangular || a <= 0. || b <= 0. {
            x.abs() <= a && y.abs() <= b
        } else {
            (x / a).powi(2) + (y / b).powi(2) <= 1.
        }
    }

    /// Mask membership of a pixel centre (`createMask`). As
    /// [`Self::contains`], except on the boundary itself: there the point
    /// counts as inside only when the region lies towards smaller x (then
    /// smaller y), so that a boundary through pixel centres keeps the pixels
    /// of its right and bottom edges and drops those of its left and top
    /// edges (the `poly2mask` rule).
    pub fn mask_contains(&self, point: [f64; 2]) -> bool {
        let [x, y] = self.local(point);
        let [a, b] = self.half;
        // Change of the local coordinates for a step towards -x, then -y.
        let steps = [[-self.cos, self.sin], [-self.sin, -self.cos]];
        if self.rectangular {
            let inside = |v: f64, half: f64, axis: usize| {
                if v.abs() < half {
                    return true;
                }
                if v.abs() > half {
                    return false;
                }
                // On this edge: inside when the step moves towards the centre.
                steps
                    .iter()
                    .map(|d| d[axis] * v.signum())
                    .find(|d| *d != 0.)
                    .is_some_and(|d| d < 0.)
            };
            return inside(x, a, 0) && inside(y, b, 1);
        }
        if a <= 0. || b <= 0. {
            return false;
        }
        let f = (x / a).powi(2) + (y / b).powi(2);
        if f != 1. {
            return f < 1.;
        }
        let gradient = [x / (a * a), y / (b * b)];
        steps
            .iter()
            .map(|d| d[0] * gradient[0] + d[1] * gradient[1])
            .find(|d| *d != 0.)
            .is_some_and(|d| d < 0.)
    }
}

/// Legacy ROI tool class (`imrect`, `imellipse`, `impoly`, `imline`,
/// `impoint`, `imfreehand`, `imdistline`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyKind {
    Imrect,
    Imellipse,
    Impoly,
    Imline,
    Impoint,
    Imfreehand,
    Imdistline,
}

impl LegacyKind {
    pub fn class_name(self) -> &'static str {
        match self {
            Self::Imrect => "imrect",
            Self::Imellipse => "imellipse",
            Self::Impoly => "impoly",
            Self::Imline => "imline",
            Self::Impoint => "impoint",
            Self::Imfreehand => "imfreehand",
            Self::Imdistline => "imdistline",
        }
    }
    pub fn shape(self) -> RoiShape {
        match self {
            Self::Imrect => RoiShape::Rectangle,
            Self::Imellipse => RoiShape::Ellipse,
            Self::Impoly => RoiShape::Polygon,
            Self::Imline | Self::Imdistline => RoiShape::Line,
            Self::Impoint => RoiShape::Point,
            Self::Imfreehand => RoiShape::Freehand,
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "imrect" => Some(Self::Imrect),
            "imellipse" => Some(Self::Imellipse),
            "impoly" => Some(Self::Impoly),
            "imline" => Some(Self::Imline),
            "impoint" => Some(Self::Impoint),
            "imfreehand" => Some(Self::Imfreehand),
            "imdistline" => Some(Self::Imdistline),
            _ => None,
        }
    }
}

/// State specific to legacy `imroi` objects stored on an [`RoiObject`].
#[derive(Clone, Debug)]
pub struct LegacyRoi {
    pub kind: LegacyKind,
    /// `(id, callback)` pairs in registration order (`addNewPositionCallback`).
    pub callbacks: Vec<(u64, super::HostValue)>,
    pub next_callback_id: u64,
    /// Optional position constraint function (`setPositionConstraintFcn`).
    pub constraint_fcn: Option<super::HostValue>,
    pub resizable: bool,
    pub fixed_aspect_ratio: bool,
    /// `imdistline` `sprintf` format string for the distance label.
    pub label_formatter: String,
    /// `imdistline` label visibility (`setLabelVisible`).
    pub label_visible: bool,
    /// `imdistline` backing `TextObject` identity in the parent axes.
    pub label_handle: Option<ObjectIdentity>,
}

impl LegacyRoi {
    pub fn new(kind: LegacyKind) -> Self {
        Self {
            kind,
            callbacks: Vec::new(),
            next_callback_id: 1,
            constraint_fcn: None,
            resizable: true,
            fixed_aspect_ratio: false,
            label_formatter: "%0.2f".into(),
            label_visible: true,
            label_handle: None,
        }
    }
}

/// One ROI. Geometry fields a class does not use stay at their defaults.
#[derive(Clone, Debug)]
pub struct RoiObject {
    pub identity: ObjectIdentity,
    pub shape: RoiShape,
    /// `Position` in row-major order (`[x y]`, `[x1 y1 x2 y2]`,
    /// `[xmin ymin width height]`); empty until it is set.
    pub position: Vec<f64>,
    pub center: Option<[f64; 2]>,
    pub radius: Option<f64>,
    pub semi_axes: Option<[f64; 2]>,
    /// `RotationAngle` in degrees. A positive angle turns the shape from the
    /// +x axis towards the +y axis: clockwise on an image, whose y axis
    /// points down.
    pub rotation: f64,
    pub rotation3: [f64; 3],
    pub closed: bool,
    pub waypoints: Vec<u8>,
    pub color: [f64; 3],
    pub face_alpha: f64,
    /// Points.
    pub line_width: f64,
    /// Points.
    pub marker_size: f64,
    pub stripe_color: Option<[f64; 3]>,
    pub selected_color: Option<[f64; 3]>,
    pub selected: bool,
    pub label: String,
    /// `on`, `off`, `hover` or `inside`.
    pub label_visible: String,
    pub label_text_color: [f64; 3],
    pub label_alpha: f64,
    pub visible: bool,
    pub tag: String,
    pub user_data: Option<super::HostValue>,
    pub handle_visibility: String,
    /// Documented properties that are stored and returned but have no
    /// behaviour yet: (lower-case name, value). Absent names report the
    /// class default.
    pub stored: Vec<(String, super::HostValue)>,
    /// `addlistener` records (event name, callback), in creation order. The
    /// interactive pipeline fires them.
    pub listeners: Vec<(String, super::HostValue)>,
    /// Present for legacy ROI objects (`imrect`, `imellipse`, ...).
    pub legacy: Option<LegacyRoi>,
}

impl RoiObject {
    /// Default line width and marker size: three and eight screen pixels at
    /// 96 pixels per inch, in points.
    pub const DEFAULT_LINE_WIDTH: f64 = 2.25;
    pub const DEFAULT_MARKER_SIZE: f64 = 6.;
    pub const DEFAULT_COLOR: [f64; 3] = [0., 0.447, 0.741];

    pub fn new(shape: RoiShape) -> Self {
        Self {
            identity: ObjectIdentity::default(),
            shape,
            position: Vec::new(),
            center: None,
            radius: None,
            semi_axes: None,
            rotation: 0.,
            rotation3: [0.; 3],
            closed: true,
            waypoints: Vec::new(),
            color: Self::DEFAULT_COLOR,
            face_alpha: 0.2,
            line_width: Self::DEFAULT_LINE_WIDTH,
            marker_size: Self::DEFAULT_MARKER_SIZE,
            stripe_color: None,
            selected_color: None,
            selected: false,
            label: String::new(),
            label_visible: "on".into(),
            label_text_color: [0.; 3],
            label_alpha: 1.,
            visible: true,
            tag: String::new(),
            user_data: None,
            handle_visibility: "on".into(),
            stored: Vec::new(),
            listeners: Vec::new(),
            legacy: None,
        }
    }

    /// True once the geometry properties describe a shape.
    pub fn is_defined(&self) -> bool {
        match self.shape {
            RoiShape::Point | RoiShape::Crosshair => self.position.len() == 2,
            RoiShape::Line | RoiShape::Rectangle => self.position.len() == 4,
            RoiShape::Cuboid => self.position.len() == 6,
            RoiShape::Polygon
            | RoiShape::Polyline
            | RoiShape::Freehand
            | RoiShape::AssistedFreehand => !self.position.is_empty(),
            RoiShape::Circle => self.center.is_some() && self.radius.is_some(),
            RoiShape::Ellipse => self.center.is_some() && self.semi_axes.is_some(),
        }
    }

    /// Centre of rotation and the half extents along the shape's own axes.
    fn frame(&self) -> Option<([f64; 2], [f64; 2])> {
        if !self.is_defined() {
            return None;
        }
        Some(match self.shape {
            RoiShape::Rectangle => {
                let p = &self.position;
                ([p[0] + p[2] / 2., p[1] + p[3] / 2.], [p[2] / 2., p[3] / 2.])
            }
            RoiShape::Circle => {
                let r = self.radius?;
                (self.center?, [r, r])
            }
            RoiShape::Ellipse => (self.center?, self.semi_axes?),
            _ => return None,
        })
    }

    /// `Vertices`: the outline of a closed shape (first point not repeated)
    /// or the points of an open one. Empty until the shape is defined.
    pub fn vertices(&self) -> Vec<[f64; 2]> {
        if !self.is_defined() {
            return Vec::new();
        }
        let local: Vec<[f64; 2]> = match self.shape {
            RoiShape::Point
            | RoiShape::Crosshair
            | RoiShape::Line
            | RoiShape::Polygon
            | RoiShape::Polyline
            | RoiShape::Freehand
            | RoiShape::AssistedFreehand => {
                return self.position.as_chunks::<2>().0.to_vec();
            }
            RoiShape::Cuboid => {
                return self
                    .cuboid_vertices()
                    .iter()
                    .map(|p| [p[0], p[1]])
                    .collect();
            }
            RoiShape::Rectangle => {
                let [w, h] = self.frame().map_or([0.; 2], |f| f.1);
                vec![[-w, -h], [w, -h], [w, h], [-w, h]]
            }
            RoiShape::Circle | RoiShape::Ellipse => {
                let [a, b] = self.frame().map_or([0.; 2], |f| f.1);
                (0..ROI_CURVE_POINTS)
                    .map(|k| {
                        let t = std::f64::consts::TAU * k as f64 / ROI_CURVE_POINTS as f64;
                        [a * t.cos(), b * t.sin()]
                    })
                    .collect()
            }
        };
        let center = self.frame().map_or([0.; 2], |f| f.0);
        let (s, c) = roi_sin_cos(self.rotation);
        local
            .into_iter()
            .map(|[x, y]| [center[0] + x * c - y * s, center[1] + x * s + y * c])
            .collect()
    }

    pub fn is_open_path(&self) -> bool {
        self.shape == RoiShape::Polyline
            || (matches!(self.shape, RoiShape::Freehand | RoiShape::AssistedFreehand)
                && !self.closed)
            || (self.shape == RoiShape::Polygon && self.legacy.is_some() && !self.closed)
    }

    /// Rotation columns for Rx * Ry * Rz, about the cuboid centroid.
    pub fn cuboid_basis(&self) -> [[f64; 3]; 3] {
        let (sx, cx) = roi_sin_cos(self.rotation3[0]);
        let (sy, cy) = roi_sin_cos(self.rotation3[1]);
        let (sz, cz) = roi_sin_cos(self.rotation3[2]);
        [
            [cy * cz, cx * sz + sx * sy * cz, sx * sz - cx * sy * cz],
            [-cy * sz, cx * cz - sx * sy * sz, sx * cz + cx * sy * sz],
            [sy, -sx * cy, cx * cy],
        ]
    }

    pub fn cuboid_vertices(&self) -> Vec<[f64; 3]> {
        if self.shape != RoiShape::Cuboid || !self.is_defined() {
            return Vec::new();
        }
        let p = &self.position;
        let basis = self.cuboid_basis();
        (0..8)
            .map(|i| {
                std::array::from_fn(|a| {
                    p[a] + p[a + 3] / 2.
                        + (0..3)
                            .map(|b| {
                                basis[b][a] * p[b + 3] * if i & (1 << b) == 0 { -0.5 } else { 0.5 }
                            })
                            .sum::<f64>()
                })
            })
            .collect()
    }

    pub fn cuboid_contains(&self, point: [f64; 3], basis: &[[f64; 3]; 3]) -> bool {
        if self.shape != RoiShape::Cuboid || !self.is_defined() {
            return false;
        }
        let p = &self.position;
        (0..3).all(|b| {
            let local = (0..3)
                .map(|a| basis[b][a] * (point[a] - p[a] - p[a + 3] / 2.))
                .sum::<f64>();
            let half = p[b + 3] / 2.;
            // Allow roundoff from rotating a point on a face back to its frame.
            local.abs() <= half + 16. * f64::EPSILON * half.max(1.)
        })
    }

    /// Six quadrilateral patches, with the twelve shared edges outlined.
    fn cuboid_series(&self) -> Vec<Series> {
        let vertices = self.cuboid_vertices();
        let color = self
            .display_color()
            .map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
        const FACES: [[usize; 4]; 6] = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        FACES
            .iter()
            .filter_map(|face| {
                let x =
                    Matrix::from_column_vec(4, 1, face.iter().map(|&i| vertices[i][0]).collect())
                        .ok()?;
                let y =
                    Matrix::from_column_vec(4, 1, face.iter().map(|&i| vertices[i][1]).collect())
                        .ok()?;
                let mut s =
                    Series::patch_from_matrices(&x, &y, color, &AtomicBool::new(false)).ok()?;
                s.z = face
                    .iter()
                    .map(|&i| vertices[i][2])
                    .collect::<Vec<_>>()
                    .into();
                s.face_alpha = Some(self.face_alpha);
                s.face_edge_color = Some(color);
                s.line_width = Some(self.line_width);
                s.pattern = LinePattern::Solid;
                s.legend_hidden = true;
                Some(s)
            })
            .collect()
    }

    /// The region this ROI encloses, prepared for repeated point tests.
    /// None for a class without an interior and for an undefined shape.
    pub fn region(&self) -> Option<RoiRegion> {
        let (center, half) = self.frame()?;
        let (sin, cos) = roi_sin_cos(self.rotation);
        Some(RoiRegion {
            center,
            half,
            sin,
            cos,
            rectangular: self.shape == RoiShape::Rectangle,
        })
    }

    pub fn validate(&self) -> Result<()> {
        let finite = |v: &[f64]| v.iter().all(|x| x.is_finite());
        if !finite(&self.position)
            || !self.center.is_none_or(|c| finite(&c))
            || !self.radius.is_none_or(|r| r.is_finite() && r >= 0.)
            || !self
                .semi_axes
                .is_none_or(|s| finite(&s) && s[0] >= 0. && s[1] >= 0.)
            || !finite(&self.rotation3)
            || !self.rotation.is_finite()
        {
            return Err("ROI geometry must be finite".into());
        }
        if self.position.len() > 2 * MAX_ROI_POINTS {
            return Err(format!("ROI Position exceeds {MAX_ROI_POINTS} points"));
        }
        if self.shape == RoiShape::Rectangle
            && self.position.len() == 4
            && (self.position[2] < 0. || self.position[3] < 0.)
        {
            return Err("ROI width and height must be nonnegative".into());
        }
        if self.shape == RoiShape::Cuboid
            && self.position.len() == 6
            && self.position[3..].iter().any(|v| *v < 0.)
        {
            return Err("Position width, height and depth must be nonnegative".into());
        }
        if self.shape == RoiShape::Cuboid
            && self.is_defined()
            && self
                .cuboid_vertices()
                .iter()
                .flatten()
                .any(|v| !v.is_finite())
        {
            return Err("Cuboid rotated vertices must be finite".into());
        }
        if !self.waypoints.is_empty() && self.waypoints.len() != self.position.len() / 2 {
            return Err("Waypoints must be a logical N-by-1 vector matching Position".into());
        }
        if !(0. ..=1.).contains(&self.face_alpha) || !(0. ..=1.).contains(&self.label_alpha) {
            return Err("ROI alpha values must be in 0..1".into());
        }
        super::validate_line_width(self.line_width)?;
        if !self.marker_size.is_finite() || self.marker_size <= 0. || self.marker_size > 1000. {
            return Err("ROI MarkerSize must be a positive number up to 1000".into());
        }
        if self.label.len() > super::MAX_TEXT_BYTES || self.tag.len() > super::MAX_TEXT_BYTES {
            return Err("ROI text exceeds 4096 UTF-8 bytes".into());
        }
        if self.listeners.len() > MAX_ROI_LISTENERS {
            return Err(format!("ROI exceeds {MAX_ROI_LISTENERS} listeners"));
        }
        if let Some(legacy) = &self.legacy {
            if legacy.callbacks.len() > MAX_ROI_LISTENERS {
                return Err(format!("ROI exceeds {MAX_ROI_LISTENERS} callbacks"));
            }
            if legacy.label_formatter.len() > super::MAX_TEXT_BYTES {
                return Err("ROI text exceeds 4096 UTF-8 bytes".into());
            }
        }
        Ok(())
    }

    /// Same object with the same drawn state.
    pub(super) fn same(&self, other: &Self) -> bool {
        self.identity.same_object(&other.identity)
            && self.shape == other.shape
            && self.position == other.position
            && self.center == other.center
            && self.radius == other.radius
            && self.semi_axes == other.semi_axes
            && self.rotation == other.rotation
            && self.rotation3 == other.rotation3
            && self.closed == other.closed
            && self.waypoints == other.waypoints
            && self.color == other.color
            && self.face_alpha == other.face_alpha
            && self.line_width == other.line_width
            && self.marker_size == other.marker_size
            && self.stripe_color == other.stripe_color
            && self.selected_color == other.selected_color
            && self.selected == other.selected
            && self.label == other.label
            && self.label_visible == other.label_visible
            && self.label_text_color == other.label_text_color
            && self.label_alpha == other.label_alpha
            && self.visible == other.visible
            && self.tag == other.tag
            && self.handle_visibility == other.handle_visibility
    }

    /// The colour the outline is drawn in.
    pub fn display_color(&self) -> [f64; 3] {
        match self.selected_color {
            Some(color) if self.selected => color,
            _ => self.color,
        }
    }

    /// The patch and line series that draw this ROI; `limits` are the x and
    /// y ranges a crosshair spans. Empty when hidden or undefined.
    pub fn display_series(&self, limits: ([f64; 2], [f64; 2])) -> Vec<Series> {
        if !self.visible || !self.is_defined() {
            return Vec::new();
        }
        if self.shape == RoiShape::Cuboid {
            return self.cuboid_series();
        }
        let rgb = |c: [f64; 3]| c.map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
        let color = rgb(self.display_color());
        let line = |points: Vec<[f64; 2]>, color: [u8; 3], pattern: LinePattern| {
            let mut s = Series::new(points, PlotKind::Line);
            s.color = color;
            s.explicit_color = true;
            s.line_width = Some(self.line_width);
            s.pattern = pattern;
            s.legend_hidden = true;
            s
        };
        let markers = |mut s: Series| {
            s.markers = true;
            s.marker_shape = Some(MarkerShape::Circle);
            s.marker_size = Some(self.marker_size);
            s.marker_filled = true;
            s
        };
        let vertices = self.vertices();
        let mut out = Vec::new();
        // The stripe is a dashed copy of the outline in the stripe colour.
        let stripe = |points: &[[f64; 2]], out: &mut Vec<Series>| {
            if let Some(stripe) = self.stripe_color {
                out.push(line(points.to_vec(), rgb(stripe), LinePattern::Dashed));
            }
        };
        match if self.is_open_path() {
            RoiOutline::Open
        } else {
            self.shape.outline()
        } {
            RoiOutline::Closed => {
                let column = |axis: usize| {
                    Matrix::from_column_vec(
                        vertices.len(),
                        1,
                        vertices.iter().map(|p| p[axis]).collect(),
                    )
                };
                if let (Ok(x), Ok(y)) = (column(0), column(1))
                    && let Ok(mut s) =
                        Series::patch_from_matrices(&x, &y, color, &AtomicBool::new(false))
                {
                    s.face_alpha = Some(self.face_alpha);
                    s.face_edge_color = Some(color);
                    s.line_width = Some(self.line_width);
                    s.pattern = LinePattern::Solid;
                    s.legend_hidden = true;
                    out.push(s);
                }
                let mut ring = vertices.clone();
                ring.extend(vertices.first().copied());
                stripe(&ring, &mut out);
            }
            RoiOutline::Open => {
                out.push(markers(line(vertices.clone(), color, LinePattern::Solid)));
                stripe(&vertices, &mut out);
            }
            RoiOutline::Marker => {
                out.push(markers(line(vertices, color, LinePattern::None)));
            }
            RoiOutline::Cross => {
                let [x, y] = vertices[0];
                let (xs, ys) = limits;
                for points in [vec![[xs[0], y], [xs[1], y]], vec![[x, ys[0]], [x, ys[1]]]] {
                    stripe(&points, &mut out);
                    out.insert(0, line(points, color, LinePattern::Solid));
                }
            }
        }
        out
    }

    /// Where the label sits: the corner of the bounding box that is at the
    /// upper left on screen. None without a visible label.
    pub fn label_anchor(&self, x_reversed: bool, y_reversed: bool) -> Option<[f64; 2]> {
        if self.label.is_empty()
            || !self.visible
            || !matches!(self.label_visible.as_str(), "on" | "inside")
        {
            return None;
        }
        let vertices = self.vertices();
        let pick = |axis: usize, max: bool| {
            let choose: fn(f64, f64) -> f64 = if max { f64::max } else { f64::min };
            vertices.iter().map(|p| p[axis]).reduce(choose)
        };
        Some([pick(0, x_reversed)?, pick(1, !y_reversed)?])
    }
}

impl Axes {
    /// The series that draw this axes' ROIs, back to front. `limits` are the
    /// visible x and y ranges; None uses the axes' own.
    pub fn roi_series(&self, limits: Option<([f64; 2], [f64; 2])>) -> Vec<Series> {
        if self
            .extras
            .rois
            .iter()
            .all(|r| !r.visible || !r.is_defined())
        {
            return Vec::new();
        }
        let limits = limits.unwrap_or_else(|| self.bounds());
        self.extras
            .rois
            .iter()
            .flat_map(|r| r.display_series(limits))
            .collect()
    }

    /// A display copy with every ROI lowered to series and its label to a
    /// text object. None when there is nothing to lower. The copy keeps the
    /// limits of this axes: ROIs never stretch them.
    pub fn roi_display(&self) -> Option<Axes> {
        let (x, y) = if self.extras.rois.is_empty() {
            return None;
        } else {
            self.bounds()
        };
        let series = self.roi_series(Some((x, y)));
        if series.is_empty() {
            return None;
        }
        let mut copy = self.clone();
        copy.xlim = Some(x);
        copy.ylim = Some(y);
        copy.zlim = Some(self.zbounds());
        copy.series.extend(series);
        for roi in std::mem::take(&mut copy.extras.rois) {
            if let Some([x, y]) = roi.label_anchor(self.extras.x_reversed, self.extras.y_reversed)
                && copy.extras.texts.len() < super::MAX_TEXTS
            {
                let mut text = TextObject::new(x, y, roi.label.clone());
                text.color = Some(roi.label_text_color);
                text.vertical = VerticalAlign::Top;
                copy.extras.texts.push(text);
            }
        }
        Some(copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(position: [f64; 4], rotation: f64) -> RoiObject {
        let mut roi = RoiObject::new(RoiShape::Rectangle);
        roi.position = position.to_vec();
        roi.rotation = rotation;
        roi
    }

    #[test]
    fn roi_mask_rule_keeps_right_and_bottom_boundary_pixels() {
        // poly2mask Tips: the square with corners at pixel centres 4 and 10
        // holds rows and columns 5..10.
        let roi = rectangle([4., 4., 6., 6.], 0.);
        for v in 3..=11 {
            let inside = (5..=10).contains(&v);
            let region = roi.region().unwrap();
            assert_eq!(region.mask_contains([f64::from(v), 7.]), inside, "x {v}");
            assert_eq!(region.mask_contains([7., f64::from(v)]), inside, "y {v}");
            // inROI counts the whole boundary.
            assert_eq!(region.contains([f64::from(v), 7.]), (4..=10).contains(&v));
        }
        // Quarter turns keep the rule: it is stated in axes coordinates.
        for angle in [90., 180., 270.] {
            let roi = rectangle([4., 4., 6., 6.], angle);
            assert!(!roi.region().unwrap().mask_contains([4., 7.]), "{angle}");
            assert!(roi.region().unwrap().mask_contains([10., 7.]), "{angle}");
            assert!(!roi.region().unwrap().mask_contains([7., 4.]), "{angle}");
            assert!(roi.region().unwrap().mask_contains([7., 10.]), "{angle}");
        }
        let mut circle = RoiObject::new(RoiShape::Circle);
        circle.center = Some([5., 5.]);
        circle.radius = Some(3.);
        assert!(circle.region().unwrap().mask_contains([8., 5.]));
        assert!(!circle.region().unwrap().mask_contains([2., 5.]));
        assert!(circle.region().unwrap().mask_contains([5., 8.]));
        assert!(!circle.region().unwrap().mask_contains([5., 2.]));
        assert!(circle.region().unwrap().contains([2., 5.]));
    }

    #[test]
    fn roi_lowers_to_patch_and_line_series_without_changing_limits() {
        let mut axes = Axes::default();
        axes.series
            .push(Series::new(vec![[0., 0.], [10., 10.]], PlotKind::Line));
        let before = axes.bounds();
        let mut roi = rectangle([20., 20., 5., 5.], 30.);
        roi.stripe_color = Some([1., 0., 0.]);
        roi.label = "A".into();
        axes.extras.rois.push(roi);
        let mut point = RoiObject::new(RoiShape::Point);
        point.position = vec![3., 4.];
        axes.extras.rois.push(point);
        let mut cross = RoiObject::new(RoiShape::Crosshair);
        cross.position = vec![5., 6.];
        axes.extras.rois.push(cross);
        assert_eq!(axes.bounds(), before);
        let display = axes.roi_display().unwrap();
        assert_eq!(display.bounds(), before);
        assert!(display.extras.rois.is_empty());
        assert_eq!(display.extras.texts.len(), 1);
        let kinds: Vec<_> = display.series[1..].iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            [
                PlotKind::Patch,
                PlotKind::Line,
                PlotKind::Line,
                PlotKind::Line,
                PlotKind::Line
            ]
        );
        let patch = &display.series[1];
        assert_eq!(patch.face_alpha, Some(0.2));
        assert_eq!(patch.face_edge_color, Some([0, 114, 189]));
        assert!(display.series[1..].iter().all(|s| s.legend_hidden));
        assert!(display.svg().contains("<svg"));
        axes.extras.rois.iter_mut().for_each(|r| r.visible = false);
        assert!(axes.roi_display().is_none());
    }
}
