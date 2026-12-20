//! The `images.roi` class identities and their outline kinds. They live with
//! [`super::GraphicsKind`] (`GraphicsKind::Roi`); the ROI objects themselves are
//! in `crate::plot::roi`, which re-exports these types.
use serde::{Deserialize, Serialize};

/// The ROI classes (`images.roi.<Name>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RoiShape {
    Point,
    Line,
    Rectangle,
    Circle,
    Ellipse,
    Crosshair,
    Polygon,
    Polyline,
    Freehand,
    AssistedFreehand,
    Cuboid,
}

/// How a shape is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoiOutline {
    /// A filled, outlined region (face alpha, edge colour).
    Closed,
    /// A polyline with markers at its points.
    Open,
    /// One marker.
    Marker,
    /// A horizontal and a vertical line across the axes.
    Cross,
}

impl RoiShape {
    pub const ALL: &'static [Self] = &[
        Self::Point,
        Self::Line,
        Self::Rectangle,
        Self::Circle,
        Self::Ellipse,
        Self::Crosshair,
        Self::Polygon,
        Self::Polyline,
        Self::Freehand,
        Self::AssistedFreehand,
        Self::Cuboid,
    ];
    /// The class's own name (`Rectangle`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Point => "Point",
            Self::Line => "Line",
            Self::Rectangle => "Rectangle",
            Self::Circle => "Circle",
            Self::Ellipse => "Ellipse",
            Self::Crosshair => "Crosshair",
            Self::Polygon => "Polygon",
            Self::Polyline => "Polyline",
            Self::Freehand => "Freehand",
            Self::AssistedFreehand => "AssistedFreehand",
            Self::Cuboid => "Cuboid",
        }
    }
    /// `class(roi)`.
    pub fn class_name(self) -> &'static str {
        match self {
            Self::Point => "images.roi.Point",
            Self::Line => "images.roi.Line",
            Self::Rectangle => "images.roi.Rectangle",
            Self::Circle => "images.roi.Circle",
            Self::Ellipse => "images.roi.Ellipse",
            Self::Crosshair => "images.roi.Crosshair",
            Self::Polygon => "images.roi.Polygon",
            Self::Polyline => "images.roi.Polyline",
            Self::Freehand => "images.roi.Freehand",
            Self::AssistedFreehand => "images.roi.AssistedFreehand",
            Self::Cuboid => "images.roi.Cuboid",
        }
    }
    /// The `draw*` function that creates this class.
    pub fn draw_function(self) -> &'static str {
        match self {
            Self::Point => "drawpoint",
            Self::Line => "drawline",
            Self::Rectangle => "drawrectangle",
            Self::Circle => "drawcircle",
            Self::Ellipse => "drawellipse",
            Self::Crosshair => "drawcrosshair",
            Self::Polygon => "drawpolygon",
            Self::Polyline => "drawpolyline",
            Self::Freehand => "drawfreehand",
            Self::AssistedFreehand => "drawassisted",
            Self::Cuboid => "drawcuboid",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|s| s.name() == name)
    }
    pub fn from_draw_function(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|s| s.draw_function() == name)
    }
    pub fn outline(self) -> RoiOutline {
        match self {
            Self::Rectangle
            | Self::Circle
            | Self::Ellipse
            | Self::Polygon
            | Self::Freehand
            | Self::AssistedFreehand
            | Self::Cuboid => RoiOutline::Closed,
            Self::Line | Self::Polyline => RoiOutline::Open,
            Self::Point => RoiOutline::Marker,
            Self::Crosshair => RoiOutline::Cross,
        }
    }
    /// Columns of one `Position` row and the exact row count (0 = any), or
    /// None for a class without a `Position` property.
    pub fn position_shape(self) -> Option<(usize, usize)> {
        match self {
            Self::Point | Self::Crosshair => Some((1, 2)),
            Self::Line => Some((2, 2)),
            Self::Rectangle => Some((1, 4)),
            Self::Cuboid => Some((1, 6)),
            Self::Polygon | Self::Polyline | Self::Freehand | Self::AssistedFreehand => {
                Some((0, 2))
            }
            Self::Circle | Self::Ellipse => None,
        }
    }
}
