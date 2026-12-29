use crate::{Matrix, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
mod appearance;
mod axes_colors;
#[cfg(test)]
mod axes_colors_tests;
pub use axes_colors::{AxesColors, AxesGridStyle, LegendColors, ResolvedAxesColors};
mod axis;
pub use appearance::{BaseTheme, ColorMode, FigureAppearance, FigureTheme, ResolvedAppearance};
pub mod baseline;
pub use baseline::{
    Baseline, BaselineObservation, BaselineStyle, BaselineValue, MAX_BASELINE_MEMBERS,
    MAX_BASELINES,
};
pub mod coordinates;
mod patch;
pub use patch::{IndexedColor, IndexedPatch, gouraud_patch_tiles, gouraud_patch_triangle};
mod points;
pub use points::{PointFace, PointIter, SeriesPoints, WeakSeriesPoints};
mod annotation;
mod textbox;
pub use annotation::{
    Annotation, AnnotationHeadStyle, AnnotationKind, MAX_ANNOTATION_BYTES, MAX_ANNOTATIONS,
};
pub use patch::{
    ClippedFace, FaceStyle, FaceStyles, MAX_INTERP_BANDS, MAX_INTERP_SERIES_BANDS, MAX_PATCH_FACES,
    MAX_PATCH_OBJECT_FACES, PatchFaces, VertexCData, clip_face_edge, clip_patch_face,
    indexed_face_len, interp_band_limit, interp_triangle_bands, patch_face_needs_triangulation,
    patch_screen_point, triangulate_patch_face,
};
pub use textbox::{MAX_TEXTBOX_BYTES, MAX_TEXTBOXES, TextAlign, TextBox};
mod complex_data;
pub use complex_data::series_from_plot_data_with_budget;
pub use complex_data::{PlotData, series_from_plot_data};
mod host_value;
pub use host_value::{HostData, HostValue};
mod layout;
mod legend;
mod legend_state;
mod live_handles;
pub(crate) use legend_state::LegendMetadata;
pub use legend_state::LegendState;
mod legend_best;
mod legend_layout;
pub use layout::{AxisLink, Layout, Panel, Position, TilePadding, TileSpacing};
pub use legend::{LegendBox, LegendLocation, LegendOrientation};
pub use legend_best::{
    LEGEND_PROBE_LIMIT, LegendBestCache, LegendBestPrepared, LegendBestResult, LegendBestView,
    best_legend_location,
};
pub use legend_layout::{
    AxesPlacement, AxesUnits, LegendGeometry, LegendRect, PositionConstraint, legend_geometry,
    outer_allocations,
};
mod tiled;
pub use tiled::{Arrangement, TileGrid};
mod canvas;
mod marker;
mod sample;
mod series_palette;
mod stamp;
pub use marker::{
    MarkerColor, MarkerShape, ScatterCData, validate_alpha, validate_marker_area,
    validate_marker_size,
};
pub use series_palette::{AutoPalette, PaletteCycle, PaletteVersion};
pub use stamp::SnapshotStamp;
pub mod colormap;
mod graphics_extras;
mod image;
mod roi;
pub use roi::{
    LegacyKind, LegacyRoi, MAX_ROI_LISTENERS, MAX_ROI_POINTS, MAX_ROIS, ROI_CURVE_POINTS,
    RoiObject, RoiOutline, RoiRegion, RoiShape, roi_sin_cos,
};
pub mod markup_layout;
pub mod slice_viewer;
mod svg;
pub mod text_markup;
pub mod time_axes;
pub mod view3d;
pub mod volume;
pub use axis::{
    AxisScale, AxisTransform, MAX_MINOR_TICKS, MINOR_GRID_ALPHA, axis_numbers, minor_ticks,
    number_step, tick_aligned_limits,
};
pub use canvas::Canvas;
pub use graphics_extras::{
    AxesExtras, AxesLayer, AxesPart, AxisRuler, Colorbar, ColorbarLocation, ConstantLineHAlign,
    ConstantLineObject, ConstantLineVAlign, InterceptAxis, LabelStyle, LimitMethod,
    MAX_COLOR_ORDER_ROWS, MAX_COLORMAP_ROWS, MAX_CONSTANT_LINES, MAX_RECTANGLES, MAX_TEXT_BYTES,
    MAX_TEXTS, MAX_TICKS, RectangleObject, RulerKind, Subtitle, TextObject, TickDir, VerticalAlign,
    YyAxis, default_color_order, horizontal_name, parse_horizontal, validate_font_size,
    validate_tick_labels, validate_tick_length, validate_ticks,
};
pub use image::{
    ImageDataClass, ImageMapping, ImageObject, MAX_IMAGE_PIXELS, MAX_IMAGES, base64,
    direct_colormap_index, encode_png, encode_png_rgba, screen_raster,
};
pub use sample::{SampleHit, SampleQuery};
pub use slice_viewer::{OrthosliceViewerObject, SliceDirection, SliceViewerObject};
pub use volume::{
    DEFAULT_ISOSURFACE_COLOR, MAX_VOLUME_VOXELS, MAX_VOLUMES, OverlayDataClass,
    OverlayRenderingStyle, OverlayVolume, RenderingStyle, VolumeObject,
    default_alphamap as default_volume_alphamap, default_colormap as default_volume_colormap,
    default_overlay_alphamap, default_overlay_colormap, display_render_size,
    projected_display_bounds, render_volume, render_volume_cancellable, render_volume_with_step,
};
/// Axis transforms paired with their two data-coordinate bounds.
pub type DisplayAxesBounds = ([AxisTransform; 2], ([f64; 2], [f64; 2]));

// Legacy limits for specialized chart, recipe and interchange formats.
pub const MAX_SERIES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum AxesDataChild {
    Series(usize),
    Volume(usize),
}

/// Data children in public Children order (topmost first).
pub(crate) fn axes_data_children(axes: &Axes) -> Vec<AxesDataChild> {
    let mut children: Vec<_> = (0..axes.series.len())
        .rev()
        .map(AxesDataChild::Series)
        .collect();
    if !axes.extras.volumes.is_empty() {
        children.extend((0..axes.extras.volumes.len()).map(AxesDataChild::Volume));
        children.sort_by_key(|child| {
            std::cmp::Reverse(match *child {
                AxesDataChild::Series(i) => axes.series[i].identity.creation_order(),
                AxesDataChild::Volume(i) => axes.extras.volumes[i].stack_order.creation_order(),
            })
        });
    }
    children
}
pub const MAX_POINTS: usize = coordinates::MAX_SOURCE_UNITS;
// Short traces also allocate series records and their shared storage headers.
// Size the series cap from the session memory budget while keeping a hard cap.
// Pinned to main 399262e8 (size_of::<Series>() + 64 = 1272 while Series held a Value) so the
// workspace split keeps the series cap at 26,379.
const SERIES_METADATA_BYTES: usize = 1272;
pub const MAX_PLOT_SERIES: usize = crate::files::MAX_SESSION_BYTES / SERIES_METADATA_BYTES;
pub const COLORS: [[u8; 3]; 7] = [
    [0, 114, 189],
    [217, 83, 25],
    [237, 177, 32],
    [126, 47, 142],
    [119, 172, 48],
    [77, 190, 238],
    [162, 20, 47],
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum PlotKind {
    #[default]
    Line,
    Scatter,
    Bar,
    Stairs,
    Stem,
    Patch,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[repr(u8)]
pub enum LinePattern {
    // Preserve the old variants, discriminants and serde names.
    #[default]
    Solid = 0,
    Dashed = 1,
    Dotted = 2,
    DashDot = 3,
    None = 4,
}
impl LinePattern {
    /// Dash and gap lengths in logical pixels, matching SVG `stroke-dasharray`.
    pub fn dash_gap(self) -> Option<(&'static [f32], &'static [f32])> {
        match self {
            Self::Dashed => Some((&[8.], &[5.])),
            Self::Dotted => Some((&[2.], &[4.])),
            Self::DashDot => Some((&[8., 2.], &[4., 4.])),
            Self::Solid | Self::None => None,
        }
    }
    /// SVG `stroke-dasharray` attribute value, if patterned.
    pub fn svg_dasharray(self) -> Option<&'static str> {
        match self {
            Self::Dashed => Some("8 5"),
            Self::Dotted => Some("2 4"),
            Self::DashDot => Some("8 4 2 4"),
            Self::Solid | Self::None => None,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarLayout {
    #[default]
    Grouped,
    Stacked,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FaceColorMode {
    #[default]
    Color,
    Flat,
    None,
}
#[derive(Clone, Debug)]
pub struct QuiverData {
    pub x: std::sync::Arc<[f64]>,
    pub y: std::sync::Arc<[f64]>,
    pub z: Option<std::sync::Arc<[f64]>>,
    pub u: Matrix,
    pub v: Matrix,
    pub w: Option<Matrix>,
    pub auto_scale: bool,
    pub auto_scale_factor: f64,
    pub max_head_size: f64,
    pub show_arrow_head: bool,
    pub x_matrix: bool,
    pub marker: Option<String>,
    pub marker_identity: Option<crate::ObjectIdentity>,
}
impl QuiverData {
    pub fn validate(&self) -> Result<()> {
        let n = self.u.len();
        if n > MAX_POINTS / 3
            || self.x.len() != n
            || self.y.len() != n
            || self.v.len() != n
            || self.w.as_ref().is_some_and(|m| m.len() != n)
            || self.z.as_ref().is_some_and(|z| z.len() != n)
            || self.w.is_some() != self.z.is_some()
        {
            return Err("Quiver coordinates and vectors must have the same bounded size".into());
        }
        if !self.auto_scale_factor.is_finite()
            || self.auto_scale_factor < 0.
            || !self.max_head_size.is_finite()
            || self.max_head_size < 0.
        {
            return Err("Quiver scaling and head size must be finite and non-negative".into());
        }
        Ok(())
    }
    fn same_metadata(&self, other: &Self) -> bool {
        self.auto_scale == other.auto_scale
            && self.auto_scale_factor == other.auto_scale_factor
            && self.max_head_size == other.max_head_size
            && self.show_arrow_head == other.show_arrow_head
            && self.marker == other.marker
            && self.x_matrix == other.x_matrix
            && self.u.dims() == other.u.dims()
            && self.w.is_some() == other.w.is_some()
    }
}

/// Recompute the automatic CLim from any Scatter series with indexed CData,
/// keeping `axes.extras.clim` unset so `CLimMode` stays `'auto'`.
pub fn refresh_scatter_clim(axes: &mut Axes) {
    let mut range: Option<[f64; 2]> = None;
    for s in &axes.series {
        if let Some(ScatterCData::Indexed(vals)) = &s.scatter_cdata {
            for &v in vals.iter() {
                if v.is_finite() {
                    range = Some(range.map_or([v, v], |r| [r[0].min(v), r[1].max(v)]));
                }
            }
        }
        if s.kind == PlotKind::Patch
            && s.face_color_mode == FaceColorMode::Flat
            && let Some(v) = s.patch_cdata
            && v.is_finite()
        {
            range = Some(range.map_or([v, v], |r| [r[0].min(v), r[1].max(v)]));
        }
        if s.kind == PlotKind::Patch
            && s.face_color_mode == FaceColorMode::Flat
            && let Some(vertex) = &s.patch_vertex_cdata
        {
            for &v in vertex.source.iter().filter(|v| v.is_finite()) {
                range = Some(range.map_or([v, v], |r| [r[0].min(v), r[1].max(v)]));
            }
        }
    }
    axes.extras.auto_clim = range.map(|[a, b]| if a < b { [a, b] } else { [a - 1., a + 1.] });
}

/// Stored material properties (FaceLighting, EdgeLighting, BackFaceLighting,
/// then AmbientStrength, DiffuseStrength, SpecularStrength, SpecularExponent,
/// SpecularColorReflectance); rendering currently ignores lighting.
#[derive(Clone, Debug)]
pub struct Lighting {
    pub names: [&'static str; 3],
    pub strengths: [f64; 5],
}
impl Default for Lighting {
    fn default() -> Self {
        Self {
            names: ["flat", "none", "reverselit"],
            strengths: [0.3, 0.6, 0.9, 10., 1.],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Series {
    pub tag: String,
    pub user_data: Option<HostValue>,
    pub handle_visibility: String,
    pub lighting: Lighting,
    /// Source vectors and arrow policy; tessellated points retain Line compatibility.
    pub quiver: Option<QuiverData>,
    /// Process-local identity; cloned snapshots retain it, decoded objects do not.
    pub identity: crate::ObjectIdentity,
    /// Latent chart-baseline token. Shared by an admitted Bar group, independent per Stem.
    /// Clones retain it; imports create fresh identities. It retains no samples.
    pub baseline_identity: crate::ObjectIdentity,
    /// Implicit group policy. Native absence decodes false; new Bar charts use true.
    pub bar_baseline_visible: bool,
    pub points: SeriesPoints,
    pub patch: Option<PatchFaces>,
    pub indexed_patch: Option<patch::IndexedPatch>,
    /// Scalar CData of a contourslice patch. Its geometry is an open polyline.
    pub slice_contour_level: Option<f64>,
    /// X and Y range of the data behind the points when that is wider than the
    /// points: the grid of a contour, whose lines end before it does. Automatic
    /// limits include it.
    pub data_range: Option<[[f64; 2]; 2]>,
    /// Scalar CData of a fill/patch series when mapped through axes CLim and colormap.
    pub patch_cdata: Option<f64>,
    /// Per-vertex scalar CData of a fill drawn with FaceColor 'interp'
    /// (face_color_mode Flat). None for every other series.
    pub patch_vertex_cdata: Option<patch::VertexCData>,
    /// None retains the historical automatic stem baseline.
    pub base_value: Option<f64>,
    /// Independent constant Bar/Patch outline. None preserves historical fill-only appearance.
    pub face_edge_color: Option<[u8; 3]>,
    pub label: String,
    pub kind: PlotKind,
    pub color: [u8; 3],
    pub explicit_color: bool,
    /// None preserves stored historical RGB; never infer this from the color.
    pub auto_palette: Option<AutoPalette>,
    pub pattern: LinePattern,
    /// Explicit stroke width in typographic points; None preserves legacy defaults.
    pub line_width: Option<f64>,
    pub markers: bool,
    pub marker_indices: Option<std::sync::Arc<[usize]>>,
    pub marker_shape: Option<MarkerShape>,
    pub marker_size: Option<f64>,
    pub marker_filled: bool,
    pub visible: bool,
    pub bar_width: f64,
    pub bar_offset: f64,
    pub bar_layout: BarLayout,
    pub bar_relative_width: Option<f64>,
    pub bar_group_width: Option<f64>,
    pub bar_group_id: Option<crate::ObjectIdentity>,
    pub face_color_mode: FaceColorMode,
    /// Third coordinate of a 3-D line or scatter (`plot3`, `scatter3`): empty for
    /// a 2-D series, else one value per point. Shared, so figure snapshots
    /// never copy it.
    pub z: std::sync::Arc<[f64]>,
    /// Never a legend member (MATLAB `Annotation.LegendInformation.IconDisplayStyle`
    /// 'off'): chart helpers such as error-bar segments or a polar grid.
    pub legend_hidden: bool,
    /// Per-face fill colours of a Patch series (surf/mesh), one per face; None
    /// keeps the single series colour.
    pub face_colors: Option<std::sync::Arc<[[u8; 3]]>>,
    /// Per-face edge colours of a Patch series (EdgeColor 'flat'/'interp'), one
    /// per face; drawn instead of `face_edge_color` when present.
    pub face_edge_colors: Option<std::sync::Arc<[[u8; 3]]>>,
    /// Patch fill opacity in 0..=1 (FaceAlpha); 0 draws no fill (FaceColor
    /// 'none'). None is opaque.
    pub face_alpha: Option<f64>,
    /// True when Patch FaceColor was explicitly set to `'none'`.
    pub face_color_none: bool,
    /// Patch edge opacity in 0..=1 (EdgeAlpha). None is opaque.
    pub edge_alpha: Option<f64>,
    /// Display copy only (never saved): the per-face draw style of a merged,
    /// depth-sorted list of several surfaces' faces (see view3d).
    pub face_styles: Option<std::sync::Arc<FaceStyles>>,
    /// Per-point marker area in points^2 for Scatter (`SizeData` when non-scalar).
    pub marker_sizes: Option<std::sync::Arc<[f64]>>,
    /// Per-point colour data for Scatter (`CData` when non-scalar).
    pub scatter_cdata: Option<ScatterCData>,
    /// Scatter MarkerFaceColor policy; Default preserves legacy `marker_filled`.
    pub marker_face_color: MarkerColor,
    /// Scatter MarkerEdgeColor policy; Default is Flat.
    pub marker_edge_color: MarkerColor,
    /// Scatter MarkerFaceAlpha in 0..=1; None is 1.0 (opaque).
    pub marker_face_alpha: Option<f64>,
    /// Scatter MarkerEdgeAlpha in 0..=1; None is 1.0 (opaque).
    pub marker_edge_alpha: Option<f64>,
}
/// Display coordinates plus optional original point indices for decimated scatter series.
pub type IndexedDisplayPoints = (Vec<[f64; 2]>, Option<Vec<usize>>);

impl Series {
    pub fn new(points: Vec<[f64; 2]>, kind: PlotKind) -> Self {
        Self::with_points(points.into(), kind)
    }
    /// Real storage-bearing construction; normal Figure admission still validates
    /// kind, topology, style, identities and the complete resource ledger.
    pub fn with_points(points: SeriesPoints, kind: PlotKind) -> Self {
        Self {
            tag: String::new(),
            user_data: None,
            handle_visibility: "on".into(),
            lighting: Default::default(),
            quiver: None,
            identity: crate::ObjectIdentity::default(),
            baseline_identity: crate::ObjectIdentity::default(),
            bar_baseline_visible: kind == PlotKind::Bar,
            points,
            patch: None,
            indexed_patch: None,
            slice_contour_level: None,
            data_range: None,
            patch_cdata: None,
            patch_vertex_cdata: None,
            base_value: None,
            face_edge_color: None,
            label: String::new(),
            kind,
            color: COLORS[0],
            explicit_color: false,
            auto_palette: None,
            pattern: LinePattern::Solid,
            line_width: None,
            markers: kind == PlotKind::Stem,
            marker_indices: None,
            marker_shape: None,
            marker_size: None,
            marker_filled: false,
            visible: true,
            bar_width: 0.8,
            bar_offset: 0.,
            bar_layout: BarLayout::Grouped,
            bar_relative_width: None,
            bar_group_width: None,
            bar_group_id: None,
            face_color_mode: FaceColorMode::Color,
            z: std::sync::Arc::from([]),
            legend_hidden: false,
            face_colors: None,
            face_edge_colors: None,
            face_alpha: None,
            face_color_none: false,
            edge_alpha: None,
            face_styles: None,
            marker_sizes: None,
            scatter_cdata: None,
            marker_face_color: MarkerColor::Default,
            marker_edge_color: MarkerColor::Default,
            marker_face_alpha: None,
            marker_edge_alpha: None,
        }
    }
    /// True when this series carries z data (`plot3`, `scatter3`).
    pub fn is_3d(&self) -> bool {
        !self.z.is_empty()
    }
    /// Checked resource accounting. Full model validation additionally checks
    /// style, face geometry and identities before publication.
    pub fn geometry_cost(&self) -> Result<coordinates::GeometryCost> {
        match (&self.points, self.kind, self.patch) {
            (SeriesPoints::Dense(points), PlotKind::Patch, None)
                if self.slice_contour_level.is_some() =>
            {
                coordinates::GeometryCost::ordinary(points)
            }
            (SeriesPoints::Patch(points), PlotKind::Patch, Some(faces))
                if points.corners_per_face() == faces.vertices_per_face() =>
            {
                Ok(points.cost())
            }
            (SeriesPoints::Patch(_), _, _) => {
                Err("Stored Patch coordinates require matching Patch topology".into())
            }
            (SeriesPoints::Dense(points), PlotKind::Patch, Some(faces)) => {
                if let Some(mesh) = &self.indexed_patch {
                    let width = faces.vertices_per_face();
                    if width < 3
                        || !points.len().is_multiple_of(width)
                        || points.len() / width != mesh.faces.rows()
                        || width != mesh.faces.cols()
                    {
                        return Err("Patch needs complete faces with at least three corners".into());
                    }
                    mesh.geometry_cost()
                } else {
                    let expanded =
                        coordinates::GeometryCost::dense_faces(points, faces.vertices_per_face())?;
                    expanded.with_additional_storage(self.z.len() * 8)
                }
            }
            (_, PlotKind::Patch, None) | (_, _, Some(_)) => {
                Err("Patch geometry and series kind disagree".into())
            }
            (SeriesPoints::Dense(points), PlotKind::Bar, None) => {
                coordinates::GeometryCost::bars(points)
            }
            (SeriesPoints::Dense(points), _, None) => {
                let source_bytes = self.quiver.as_ref().map_or(0, |q| {
                    q.u.len() * (4 + 2 * usize::from(q.w.is_some())) * std::mem::size_of::<f64>()
                });
                coordinates::GeometryCost::ordinary(points)?.with_additional_storage(source_bytes)
            }
        }
    }
    pub fn stem_baseline(&self, axis: AxisTransform) -> f64 {
        self.base_value
            .unwrap_or(if axis.scale == AxisScale::Linear {
                0.
            } else if axis.negative {
                -1.
            } else {
                1.
            })
    }
    pub fn validate_base_value(&self) -> Result<()> {
        if self
            .base_value
            .is_some_and(|v| !v.is_finite() || self.kind != PlotKind::Stem)
        {
            return Err("BaseValue must be finite and belongs only to a stem series".into());
        }
        Ok(())
    }
    /// z data belongs to lines and scatters only, one value per point.
    pub fn validate_z(&self) -> Result<()> {
        if self.z.is_empty() {
            return Ok(());
        }
        if !matches!(
            self.kind,
            PlotKind::Line | PlotKind::Scatter | PlotKind::Patch
        ) {
            return Err("ZData belongs only to line, scatter and surface series".into());
        }
        if self.z.len() != self.points.len() {
            return Err("ZData must have one value per XData/YData point".into());
        }
        Ok(())
    }
    pub fn has_face_style(&self) -> bool {
        self.face_edge_color.is_some()
            || (self.kind == PlotKind::Patch
                && (self.pattern != LinePattern::None || self.line_width.is_some()))
    }
    pub fn face_edge_width(&self) -> f32 {
        self.stroke_width(2. / 3.)
    }
    pub fn validate_face_edge(&self) -> Result<()> {
        if self.face_edge_color.is_some() && !matches!(self.kind, PlotKind::Bar | PlotKind::Patch) {
            return Err("Independent face outlines belong only to Bar or Patch".into());
        }
        Ok(())
    }
    pub fn stroke_width(&self, legacy: f32) -> f32 {
        self.line_width
            .map_or(legacy, |points| (points * 4. / 3.) as f32)
    }
    pub fn line_spec(&mut self, spec: &str) -> Result<()> {
        if spec.is_empty() || spec.len() > 16 {
            return Err("Invalid line specification".into());
        }
        let (pattern, token) = if spec.contains("--") {
            (LinePattern::Dashed, "--")
        } else if spec.contains("-.") {
            (LinePattern::DashDot, "-.")
        } else if spec.contains(':') {
            (LinePattern::Dotted, ":")
        } else {
            (LinePattern::Solid, "-")
        };
        let has_line = spec.contains(token);
        self.pattern = pattern;
        let rest = spec.replacen(token, "", 1);
        let mut has_color = false;
        let mut has_marker = false;
        for c in rest.chars() {
            if "o.+x*sd^v<>".contains(c) {
                if has_marker {
                    return Err("Duplicate marker".into());
                }
                self.markers = true;
                has_marker = true;
                self.marker_filled = c == '.';
                self.marker_shape = if c == 'o' || c == '.' {
                    None
                } else {
                    Some(MarkerShape::parse(&c.to_string())?)
                };
                continue;
            }
            let color =
                match c {
                    'r' => [255, 0, 0],
                    'g' => [0, 255, 0],
                    'b' => [0, 0, 255],
                    'c' => [0, 255, 255],
                    'm' => [255, 0, 255],
                    'y' => [255, 255, 0],
                    'k' => [0, 0, 0],
                    'w' => [255, 255, 255],
                    _ => return Err(
                        "Supported line specs: colors rgbcmykw, lines - -- : -., markers o . + x * s d ^ v < >"
                            .into(),
                    ),
                };
            if has_color {
                return Err("Duplicate color".into());
            }
            self.color = color;
            self.explicit_color = true;
            has_color = true;
        }
        if has_marker && !has_line && self.kind == PlotKind::Line {
            self.pattern = LinePattern::None;
        }
        Ok(())
    }
    /// Bound UI geometry without duplicating the full-resolution data.
    pub fn display_points(&self, max_points: usize) -> Vec<[f64; 2]> {
        self.display_points_axes(max_points, [AxisTransform::default(); 2])
    }
    pub fn display_points_axes(
        &self,
        max_points: usize,
        axes: [AxisTransform; 2],
    ) -> Vec<[f64; 2]> {
        self.display_points_axes_checked(max_points, axes, &|| Ok(()))
            .expect("Infallible display checkpoint")
    }
    /// Same display geometry, with bounded cooperative cancellation during scans.
    pub fn display_points_axes_cancellable(
        &self,
        max_points: usize,
        axes: [AxisTransform; 2],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<[f64; 2]>> {
        self.display_points_axes_checked(max_points, axes, &|| display_check(cancel))
    }
    /// Same display geometry plus original point indices when a Scatter series is decimated.
    pub fn display_points_axes_indexed_cancellable(
        &self,
        max_points: usize,
        axes: [AxisTransform; 2],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<IndexedDisplayPoints> {
        self.display_points_axes_indexed_checked(max_points, axes, &|| display_check(cancel))
    }
    /// The samples that a view of the x range `[lo, hi]` (data units) needs,
    /// with one neighbour on each side so that lines reach its edges, and
    /// thinned only when they exceed `max_points` themselves. None when the
    /// series is drawn with all its samples anyway or lies in view completely.
    /// A scatter series also returns the original point indices.
    pub fn display_points_in_view(
        &self,
        max_points: usize,
        axes: [AxisTransform; 2],
        [lo, hi]: [f64; 2],
    ) -> Option<IndexedDisplayPoints> {
        if !self.visible || matches!(self.kind, PlotKind::Bar | PlotKind::Patch) || lo >= hi {
            return None;
        }
        let points = self.points.dense()?;
        if points.len() <= max_points {
            return None;
        }
        let inside = |p: &[f64; 2]| p[0] >= lo && p[0] <= hi;
        let joined = matches!(self.kind, PlotKind::Line | PlotKind::Stairs);
        // A line between two samples crosses the view when their x range does.
        let crosses = |i: usize| {
            joined
                && points.get(i..i + 2).is_some_and(|pair| {
                    pair[0][0].max(pair[1][0]) >= lo && pair[0][0].min(pair[1][0]) <= hi
                })
        };
        let (mut part, mut source) = (Vec::new(), Vec::new());
        let mut before = false;
        for (i, p) in points.iter().enumerate() {
            let after = crosses(i);
            if inside(p) || before || after {
                if joined && source.last().is_some_and(|&last| last + 1 != i) {
                    part.push([f64::NAN; 2]);
                    source.push(i - 1);
                }
                part.push(*p);
                source.push(i);
            }
            before = after;
        }
        if part.len() >= points.len() {
            return None;
        }
        let mut view = self.clone();
        view.points = part.into();
        let (output, kept) = view
            .display_points_axes_indexed_checked(max_points, axes, &|| Ok(()))
            .ok()?;
        let indices = (self.kind == PlotKind::Scatter).then(|| match kept {
            Some(kept) => kept.into_iter().map(|i| source[i]).collect(),
            None => source,
        });
        Some((output, indices))
    }
    /// Only complete, admitted face shapes enter the fixed-scratch traversal.
    /// Invalid public model combinations keep the preexisting scalar behavior.
    fn complete_patch_width(&self) -> Option<usize> {
        if self.kind != PlotKind::Patch {
            return None;
        }
        let faces = self.patch?;
        faces.face_count(self.points.len()).ok()?;
        let width = faces.vertices_per_face();
        if self
            .points
            .patch()
            .is_some_and(|stored| stored.corners_per_face() != width)
        {
            return None;
        }
        Some(width)
    }
    /// Evaluate each face once without retaining expanded coordinates. The caller
    /// established a complete shape; point order and cancellation indices match
    /// the scalar path, including a checkpoint inside a triangle when needed.
    fn visit_patch_points_checked(
        &self,
        width: usize,
        axes: [AxisTransform; 2],
        check: &impl Fn() -> Result<()>,
        mut visit: impl FnMut([f64; 2], bool),
    ) -> Result<()> {
        for face_index in 0..self.points.len() / width {
            let face = self
                .points
                .face(face_index, width)
                .expect("complete Patch face");
            let accepted = face
                .as_slice()
                .iter()
                .all(|p| axes[0].accepts(p[0]) && axes[1].accepts(p[1]));
            for (corner, &point) in face.as_slice().iter().enumerate() {
                if (face_index * width + corner).is_multiple_of(4096) {
                    check()?;
                }
                visit(point, accepted);
            }
        }
        Ok(())
    }
    fn display_points_axes_checked(
        &self,
        max_points: usize,
        axes: [AxisTransform; 2],
        check: &impl Fn() -> Result<()>,
    ) -> Result<Vec<[f64; 2]>> {
        self.display_points_axes_indexed_checked(max_points, axes, check)
            .map(|(points, _)| points)
    }
    fn display_points_axes_indexed_checked(
        &self,
        max_points: usize,
        axes: [AxisTransform; 2],
        check: &impl Fn() -> Result<()>,
    ) -> Result<IndexedDisplayPoints> {
        check()?;
        if !self.visible {
            return Ok((Vec::new(), None));
        }
        if self.kind == PlotKind::Patch {
            if let Some(width) = self.complete_patch_width() {
                let mut output = Vec::new();
                output
                    .try_reserve_exact(self.points.len())
                    .map_err(|_| "Cannot allocate Patch display geometry")?;
                self.visit_patch_points_checked(width, axes, check, |point, accepted| {
                    output.push(if accepted {
                        [axes[0].forward(point[0]), axes[1].forward(point[1])]
                    } else {
                        [f64::NAN; 2]
                    });
                })?;
                check()?;
                return Ok((output, None));
            }
            let output: Vec<_> = self
                .points
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    if i.is_multiple_of(4096) {
                        check()?;
                    }
                    Ok(if self.vertex_face_accepts(i, axes) {
                        [axes[0].forward(p[0]), axes[1].forward(p[1])]
                    } else {
                        [f64::NAN; 2]
                    })
                })
                .collect::<Result<_>>()?;
            check()?;
            return Ok((output, None));
        }
        let budget = match self.kind {
            PlotKind::Stairs => max_points.max(18).div_ceil(2),
            PlotKind::Stem => max_points.max(18) / 3,
            _ => max_points,
        };
        let (mut result, indices) = self.display_points_filtered(
            budget,
            |p| axes[0].accepts(p[0]) && axes[1].accepts(p[1]),
            check,
        )?;
        // Bars need their original edges transformed separately by the renderer.
        if self.kind != PlotKind::Bar {
            for (index, p) in result.iter_mut().enumerate() {
                if index.is_multiple_of(4096) {
                    check()?;
                }
                *p = [axes[0].forward(p[0]), axes[1].forward(p[1])];
            }
        }
        check()?;
        let output = match self.kind {
            PlotKind::Stairs => stair_geometry_checked(&result, check)?,
            PlotKind::Stem => {
                let mut output = Vec::with_capacity(result.len() * 3);
                for (index, p) in result.into_iter().enumerate() {
                    if index.is_multiple_of(4096) {
                        check()?;
                    }
                    output.extend(if p.iter().all(|v| v.is_finite()) {
                        [
                            [p[0], self.base_value.map_or(0., |v| axes[1].forward(v))],
                            p,
                            [f64::NAN; 2],
                        ]
                    } else {
                        [[f64::NAN; 2]; 3]
                    });
                }
                output
            }
            _ => result,
        };
        check()?;
        Ok((output, indices))
    }

    /// Original point indices retained when `display_points_axes` decimates
    /// this Scatter series.
    pub fn scatter_decimated_indices(
        &self,
        max_points: usize,
        axes: [AxisTransform; 2],
    ) -> Vec<usize> {
        let Some(points) = self.points.dense() else {
            return (0..self.points.len()).collect();
        };
        let max_points = max_points.max(6);
        if points.len() <= max_points {
            return (0..points.len()).collect();
        }
        scatter_decimate_indices(
            points,
            max_points,
            |p| axes[0].accepts(p[0]) && axes[1].accepts(p[1]),
            &|| Ok(()),
        )
        .expect("Infallible scatter index decimation")
    }

    fn display_points_filtered(
        &self,
        max_points: usize,
        valid: impl Fn(&[f64; 2]) -> bool,
        check: &impl Fn() -> Result<()>,
    ) -> Result<IndexedDisplayPoints> {
        let points = self
            .points
            .dense()
            .ok_or("Non-Patch series requires dense samples")?;
        let max_points = max_points.max(6);
        if points.len() <= max_points || self.kind == PlotKind::Bar {
            let mut output = Vec::with_capacity(points.len());
            for chunk in points.chunks(4096) {
                check()?;
                output.extend_from_slice(chunk);
            }
            check()?;
            return Ok((output, None));
        }
        if matches!(self.kind, PlotKind::Scatter | PlotKind::Stem) {
            let indexes = scatter_decimate_indices(points, max_points, valid, check)?;
            let decimated = indexes.iter().map(|&i| points[i]).collect();
            let kept_indices = (self.kind == PlotKind::Scatter).then_some(indexes);
            return Ok((decimated, kept_indices));
        }
        // Min/max decimation runs per maximal valid run, so a NaN gap only
        // separates runs and never wipes the samples around it (quiver
        // arrows, contour pieces and grids are many short NaN-separated runs).
        // Each run gets a budget share proportional to its length; runs of at
        // most 6 samples are kept whole, so heavily segmented geometry may
        // exceed `max_points` but never its own sample count.
        let mut runs = Vec::new();
        let mut start = None;
        for (i, p) in points.iter().enumerate() {
            if i.is_multiple_of(4096) {
                check()?;
            }
            match (valid(p), start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    runs.push(s..i);
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = start {
            runs.push(s..points.len());
        }
        let valid_total: usize = runs.iter().map(|r| r.len()).sum();
        let available = max_points.saturating_sub(runs.len().saturating_sub(1));
        let mut result = Vec::with_capacity(max_points);
        // Samples handled since the last cancellation checkpoint.
        let mut scanned = 0;
        for (index, run) in runs.into_iter().enumerate() {
            if index > 0 {
                result.push([f64::NAN, f64::NAN]);
            }
            let run = &points[run];
            // u128: `available * len` overflows usize on 32-bit (wasm) targets.
            let share =
                (available as u128 * run.len() as u128 / valid_total.max(1) as u128) as usize;
            if run.len() <= share.max(6) {
                result.extend_from_slice(run);
                scanned += run.len() + 1;
                if scanned >= 4096 {
                    check()?;
                    scanned = 0;
                }
                continue;
            }
            decimate_run(run, share.max(6), check, &mut scanned, &mut result)?;
        }
        check()?;
        Ok((result, None))
    }
}

fn scatter_decimate_indices(
    points: &[[f64; 2]],
    max_points: usize,
    valid: impl Fn(&[f64; 2]) -> bool,
    check: &impl Fn() -> Result<()>,
) -> Result<Vec<usize>> {
    let mut initial = 0;
    for (i, p) in points.iter().enumerate() {
        if i.is_multiple_of(4096) {
            check()?;
        }
        if valid(p) {
            initial = i;
            break;
        }
    }
    let mut extremes = [initial; 4];
    for (i, p) in points.iter().enumerate() {
        if i.is_multiple_of(4096) {
            check()?;
        }
        if valid(p) {
            for axis in 0..2 {
                if p[axis] < points[extremes[2 * axis]][axis] {
                    extremes[2 * axis] = i;
                }
                if p[axis] > points[extremes[2 * axis + 1]][axis] {
                    extremes[2 * axis + 1] = i;
                }
            }
        }
    }
    let mut indexes = vec![0, points.len() - 1];
    indexes.extend(extremes);
    if max_points > 6 {
        indexes.extend((0..points.len()).step_by(points.len().div_ceil(max_points - 6)));
    }
    indexes.sort_unstable();
    indexes.dedup();
    check()?;
    Ok(indexes)
}

/// Min/max decimation of one gap-free run into at most `max_points` samples:
/// each bucket keeps its first, last and x/y extreme samples in order.
fn decimate_run(
    run: &[[f64; 2]],
    max_points: usize,
    check: &impl Fn() -> Result<()>,
    scanned: &mut usize,
    result: &mut Vec<[f64; 2]>,
) -> Result<()> {
    let bucket_size = run.len().div_ceil(max_points / 6);
    for bucket in run.chunks(bucket_size) {
        *scanned += bucket.len();
        if *scanned >= 4096 {
            check()?;
            *scanned = 0;
        }
        let (mut min, mut max, mut xmin, mut xmax) = (0, 0, 0, 0);
        for i in 1..bucket.len() {
            if i.is_multiple_of(4096) {
                check()?;
            }
            if bucket[i][1] < bucket[min][1] {
                min = i;
            }
            if bucket[i][1] > bucket[max][1] {
                max = i;
            }
            if bucket[i][0] < bucket[xmin][0] {
                xmin = i;
            }
            if bucket[i][0] > bucket[xmax][0] {
                xmax = i;
            }
        }
        let mut indexes = [0, min, max, xmin, xmax, bucket.len() - 1];
        indexes.sort_unstable();
        let mut previous = None;
        for i in indexes {
            if previous != Some(i) {
                result.push(bucket[i]);
                previous = Some(i);
            }
        }
    }
    Ok(())
}

/// Horizontal hold followed by a vertical transition at the next x coordinate.
/// Original samples occupy the even indexes; invalid samples break both edges.
pub fn stair_geometry(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    stair_geometry_checked(points, &|| Ok(())).expect("Infallible stair checkpoint")
}
fn stair_geometry_checked(
    points: &[[f64; 2]],
    check: &impl Fn() -> Result<()>,
) -> Result<Vec<[f64; 2]>> {
    check()?;
    let mut result = Vec::with_capacity(points.len().saturating_mul(2).saturating_sub(1));
    for (index, &point) in points.iter().enumerate() {
        if index.is_multiple_of(4096) {
            check()?;
        }
        if index > 0 {
            let previous = points[index - 1];
            result.push(
                if previous.iter().chain(point.iter()).all(|v| v.is_finite()) {
                    [point[0], previous[1]]
                } else {
                    [f64::NAN; 2]
                },
            );
        }
        result.push(point);
    }
    check()?;
    Ok(result)
}

#[derive(Clone, Debug)]
pub struct Axes {
    pub palette_cycle: Option<PaletteCycle>,
    /// Fixed imported/public RGB values, independent of figure theme and color modes.
    pub colors: Option<AxesColors>,
    /// Process-local identity; cloned snapshots retain it, decoded objects do not.
    pub identity: crate::ObjectIdentity,
    pub series: Vec<Series>,
    pub title: String,
    pub xlabel: String,
    pub ylabel: String,
    pub hold: bool,
    pub legend: bool,
    pub legend_state: Option<LegendState>,
    /// Empty preserves historical Bar/Stem behavior; explicit objects are axes-owned.
    pub baselines: Vec<Baseline>,
    pub legend_location: LegendLocation,
    /// None retains historical geometry. Pixel-derived layout is never persisted.
    pub placement: Option<AxesPlacement>,
    /// Axes `Units` other than normalized, with the rectangle requested in
    /// them. None = normalized (exact-bits path). Not persisted in files.
    pub units: Option<AxesUnits>,
    pub xgrid: bool,
    pub ygrid: bool,
    pub xlim: Option<[f64; 2]>,
    pub ylim: Option<[f64; 2]>,
    pub xscale: AxisScale,
    pub yscale: AxisScale,
    /// Text objects, colorbar, colormap and the right y-axis (not serialized).
    pub extras: AxesExtras,
    /// Charts drawn on their own grid (pie, polarplot, heatmap) hide the
    /// Cartesian tick labels. Not persisted; false for every other plot.
    pub ticks_hidden: bool,
    /// Azimuth and elevation in degrees (MATLAB `View`); [0, 90] is the 2-D view.
    pub view: [f64; 2],
    pub zlim: Option<[f64; 2]>,
    pub zlabel: String,
    pub zgrid: bool,
    /// MATLAB `Box`: the full axes outline (2-D: all four edges; 3-D: the
    /// back-plane outline, BoxStyle 'back'). `box off` keeps the left and
    /// bottom axis lines (3-D: the three axis lines). True keeps the
    /// historical full frame (MATLAB `plot` sets Box on in a fresh axes).
    pub box_outline: bool,
    /// MATLAB `XMinorGrid`, `YMinorGrid`, `ZMinorGrid`: dotted lines at the
    /// minor tick positions (`minor_ticks`).
    pub minor_grid: [bool; 3],
    /// Set only on a projected 3-D display copy (`plot::view3d`): renderers
    /// then draw no 2-D frame, ticks, tick labels or grid. Not persisted.
    pub frame_hidden: bool,
}
impl Default for Axes {
    fn default() -> Self {
        Self {
            colors: None,
            palette_cycle: None,
            identity: crate::ObjectIdentity::default(),
            series: Vec::new(),
            title: String::new(),
            xlabel: String::new(),
            ylabel: String::new(),
            hold: false,
            legend: false,
            legend_state: None,
            baselines: Vec::new(),
            legend_location: LegendLocation::default(),
            placement: None,
            units: None,
            // New Cartesian axes start without grids; native legacy defaults are separate.
            xgrid: false,
            ygrid: false,
            xlim: None,
            ylim: None,
            xscale: AxisScale::Linear,
            yscale: AxisScale::Linear,
            extras: AxesExtras::default(),
            ticks_hidden: false,
            view: view3d::VIEW_2D,
            zlim: None,
            zlabel: String::new(),
            zgrid: false,
            box_outline: true,
            minor_grid: [false; 3],
            frame_hidden: false,
        }
    }
}
impl Axes {
    pub fn color_limits(&self) -> [f64; 2] {
        // One CLim path: explicit CLim, else the span of every colour-mapped
        // source (scatter and indexed patch CData and contourslice levels), else [0 1].
        if let Some(limits) = self.extras.clim {
            return limits;
        }
        let levels = self.series.iter().filter_map(|s| s.slice_contour_level);
        let mut range = self
            .extras
            .automatic_color_limits()
            .unwrap_or([f64::INFINITY, f64::NEG_INFINITY]);
        for mesh in self
            .series
            .iter()
            .filter_map(|s| s.indexed_patch.as_ref())
            .filter(|m| m.uses_colormap())
        {
            if let Some([lo, hi]) = mesh.color_range {
                range = [range[0].min(lo), range[1].max(hi)];
            }
        }
        let mut any = false;
        for level in levels {
            range = [range[0].min(level), range[1].max(level)];
            any = true;
        }
        if !any {
            return if range[0] < range[1] {
                range
            } else if range[0].is_finite() {
                [range[0] - 1., range[0] + 1.]
            } else {
                self.extras.color_limits()
            };
        }
        automatic_limits(range, AxisTransform::default())
    }

    pub fn geometry_ledger(&self) -> Result<coordinates::GeometryLedger> {
        geometry_ledger(self.series.iter())
    }

    /// Screen-like [left, top, right, bottom] fractions of a parent of `parent`
    /// pixels for a Position request in absolute units; None if normalized.
    pub fn unit_rectangle(&self, parent: [f64; 2]) -> Option<[f64; 4]> {
        let u = self.units.filter(|u| !u.outer)?;
        let [l, b, w, h] = u.units.rect_to_parent_normalized(u.rect, parent);
        Some([l, 1. - b - h, l + w, 1. - b])
    }

    /// Compares an editing snapshot without scanning or cloning shared samples.
    /// Equal coordinates in a newly allocated series are a different snapshot.
    pub fn same_snapshot(&self, other: &Self) -> bool {
        self.same_metadata(other)
            && self.series.iter().zip(&other.series).all(|(a, b)| {
                a.points.same_storage(&b.points) && std::sync::Arc::ptr_eq(&a.z, &b.z)
            })
    }
    /// Bounded comparison of axes/series styling, labels and layout requests.
    /// Sample identities and contents are deliberately excluded.
    pub fn same_metadata(&self, other: &Self) -> bool {
        self.palette_cycle == other.palette_cycle
            && self.colors == other.colors
            && self.title == other.title
            && self.xlabel == other.xlabel
            && self.ylabel == other.ylabel
            && self.hold == other.hold
            && self.legend == other.legend
            && self.same_legend_metadata(other)
            && self.same_baseline_metadata(other)
            && self.same_latent_baseline_metadata(other)
            && self.legend_location == other.legend_location
            && self.placement == other.placement
            && self.units == other.units
            && self.xgrid == other.xgrid
            && self.ygrid == other.ygrid
            && self.xlim == other.xlim
            && self.ylim == other.ylim
            && self.xscale == other.xscale
            && self.yscale == other.yscale
            && self.extras == other.extras
            && self.ticks_hidden == other.ticks_hidden
            && self.view == other.view
            && self.zlim == other.zlim
            && self.zlabel == other.zlabel
            // 2-D files do not store zgrid (it reopens as the x grid) and a 2-D view never draws it.
            && (self.zgrid == other.zgrid || !view3d::is_3d(self.view))
            && self.box_outline == other.box_outline
            && self.minor_grid == other.minor_grid
            && self.frame_hidden == other.frame_hidden
            && self.series.len() == other.series.len()
            && self.series.iter().zip(&other.series).all(|(a, b)| {
                a.label == b.label
                    && a.tag == b.tag
                    && a.handle_visibility == b.handle_visibility
                    && match (&a.quiver, &b.quiver) {
                        (None, None) => true, (Some(a), Some(b)) => a.same_metadata(b), _ => false,
                    }
                    && a.kind == b.kind
                    && a.patch == b.patch
                    && a.slice_contour_level == b.slice_contour_level
                    && a.data_range == b.data_range
                    && a.patch_cdata == b.patch_cdata
                    && a.patch_vertex_cdata == b.patch_vertex_cdata
                    && a.bar_baseline_visible == b.bar_baseline_visible
                    && a.base_value == b.base_value
                    && a.face_edge_color == b.face_edge_color
                    && a.color == b.color
                    && a.explicit_color == b.explicit_color
                    && a.auto_palette == b.auto_palette
                    && a.pattern == b.pattern
                    && a.line_width == b.line_width
                    && a.marker_shape == b.marker_shape
                    && a.marker_size == b.marker_size
                    && a.markers == b.markers
                    && a.marker_indices == b.marker_indices
                    && a.marker_filled == b.marker_filled
                    && a.visible == b.visible
                    && a.bar_width == b.bar_width
                    && a.bar_offset == b.bar_offset
                    && a.bar_layout == b.bar_layout
                    && a.face_color_mode == b.face_color_mode
                    && a.legend_hidden == b.legend_hidden
                    && a.z.is_empty() == b.z.is_empty()
                    && a.face_colors == b.face_colors
                    && a.face_edge_colors == b.face_edge_colors
                    && a.face_alpha == b.face_alpha
                    && a.face_color_none == b.face_color_none
                    && a.edge_alpha == b.edge_alpha
                    && a.face_styles == b.face_styles
                    && a.marker_sizes == b.marker_sizes
                    && a.scatter_cdata == b.scatter_cdata
                    && a.marker_face_color == b.marker_face_color
                    && a.marker_edge_color == b.marker_edge_color
                    && a.marker_face_alpha == b.marker_face_alpha
                    && a.marker_edge_alpha == b.marker_edge_alpha
            })
    }
    pub fn point_count(&self) -> usize {
        self.series.iter().map(|s| s.points.len()).sum()
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(cycle) = self.palette_cycle {
            cycle.validate()?;
        }
        if let Some(colors) = self.colors {
            colors.validate()?;
        }
        if let Some(placement) = self.placement {
            placement.validate()?;
        }
        self.geometry_ledger()?;
        self.extras.validate()?;
        self.validate_legend_state()?;
        self.validate_baselines()?;
        for (scale, limits) in [(self.xscale, self.xlim), (self.yscale, self.ylim)] {
            if let Some(limits) = limits {
                scale.validate_axis_limits(limits)?;
            }
        }
        for s in &self.series {
            validate_series_item(s)?;
        }
        view3d::validate_view(self.view)?;
        if let Some(limits) = self.zlim {
            validate_axis_limits(limits)?;
        }
        if self.yscale == AxisScale::Log && self.series.iter().any(|s| s.base_value.is_some()) {
            let axis = self.axis_transforms()[1];
            if self
                .series
                .iter()
                .any(|s| s.base_value.is_some_and(|v| !axis.accepts(v)))
            {
                return Err(
                    "A logarithmic stem BaseValue must be nonzero and match the axes sign".into(),
                );
            }
        }
        if [&self.title, &self.xlabel, &self.ylabel, &self.zlabel]
            .iter()
            .any(|s| s.len() > 4096)
        {
            return Err("Plot label exceeds 4096 bytes".into());
        }
        Ok(())
    }
    pub fn add(&mut self, series: Vec<Series>) -> Result<()> {
        self.add_with_baseline_rollback(series).map(|_| ())
    }
    pub(crate) fn add_with_baseline_rollback(
        &mut self,
        mut series: Vec<Series>,
    ) -> Result<Option<(usize, usize)>> {
        for s in &series {
            s.validate_auto_palette()?;
            s.validate_patch()?;
            s.validate_face_edge()?;
            s.validate_base_value()?;
            s.validate_z()?;
        }
        geometry_ledger(self.series.iter().chain(&series))?;
        if self
            .series
            .iter()
            .chain(&series)
            .any(|s| s.base_value.is_some())
        {
            let mut candidate = self.clone();
            candidate.series.extend(series.iter().cloned());
            candidate.validate()?;
        }
        let mut cycle = self.palette_cycle;
        if let Some(cycle) = cycle {
            cycle.validate()?;
        }
        // Automatic dataN labels count legend-eligible series only.
        let mut shown = self.series.iter().filter(|s| !s.legend_hidden).count();
        for (i, s) in series.iter_mut().enumerate() {
            let index = self.series.len() + i;
            let retained_palette = s.auto_palette.is_some();
            if let Some(cycle) = &mut cycle {
                cycle.admit(s);
            }
            if !s.explicit_color && !retained_palette {
                // Keep historical fallback bytes; effective modern RGB is resolved
                // from explicit provenance, not baked into the document on paint.
                s.color = COLORS[index % COLORS.len()];
            }
            if !s.legend_hidden {
                shown += 1;
                if s.label.is_empty() {
                    s.label = format!("data{shown}");
                }
            }
        }
        let baseline_join = self.prepare_bar_baseline_join(&mut series)?;
        if !self.baselines.is_empty() {
            let mut candidate = self.clone();
            candidate.series.extend(series.iter().cloned());
            if let Some((index, members)) = &baseline_join {
                candidate.baselines[*index]
                    .members
                    .extend(members.iter().cloned());
            }
            candidate.validate()?;
        }
        let baseline_rollback = baseline_join.map(|(index, members)| {
            let old_len = self.baselines[index].members.len();
            self.baselines[index].members.extend(members);
            (index, old_len)
        });
        if let Some(state) = &mut self.legend_state
            && state.auto_update
        {
            state.members.extend(
                series
                    .iter()
                    .filter(|s| !s.legend_hidden)
                    .map(|s| s.identity.clone()),
            );
        }
        self.palette_cycle = cycle;
        self.series.extend(series);
        Ok(baseline_rollback)
    }
    pub fn bounds(&self) -> ([f64; 2], [f64; 2]) {
        self.bounds_checked(&|| Ok(()))
            .expect("Infallible bounds checkpoint")
    }
    pub fn bounds_cancellable(
        &self,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<([f64; 2], [f64; 2])> {
        self.bounds_checked(&|| display_check(cancel))
    }
    fn bounds_checked(&self, check: &impl Fn() -> Result<()>) -> Result<([f64; 2], [f64; 2])> {
        check()?;
        let axes = self.axis_transforms_checked(check)?;
        self.bounds_with_axes_checked(axes, check)
    }
    /// One shared sign-inference pass followed by bounds; preparation uses both.
    pub fn display_axes_cancellable(
        &self,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<DisplayAxesBounds> {
        let check = || display_check(cancel);
        let axes = self.axis_transforms_checked(&check)?;
        let bounds = self.bounds_with_axes_checked(axes, &check)?;
        Ok((axes, bounds))
    }
    /// Compute `[base, top]` y coordinates for a Bar series point, accounting for stacked layout.
    pub fn bar_y_span(
        &self,
        series_index: usize,
        point_index: usize,
        y_axis: AxisTransform,
    ) -> Result<Option<[f64; 2]>> {
        let s = &self.series[series_index];
        let Some([x_val, y_val]) = s.points.get(point_index) else {
            return Ok(None);
        };
        if !y_val.is_finite() {
            return Ok(None);
        }
        let series_base = self.render_baseline(series_index, y_axis)?;
        if s.bar_layout != BarLayout::Stacked {
            return Ok(Some([series_base, y_val]));
        }
        let mut pos_sum = 0.;
        let mut neg_sum = 0.;
        for prev in self.series[..series_index].iter() {
            let same_group = match (&s.bar_group_id, &prev.bar_group_id) {
                (Some(a), Some(b)) => a.same_object(b),
                (None, None) => prev.baseline_identity.same_object(&s.baseline_identity),
                _ => false,
            };
            if !prev.visible
                || prev.kind != PlotKind::Bar
                || prev.bar_layout != BarLayout::Stacked
                || !same_group
            {
                continue;
            }
            let prev_y = prev
                .points
                .get(point_index)
                .filter(|p| (p[0] - x_val).abs() <= 1e-12)
                .map(|p| p[1])
                .or_else(|| {
                    prev.points
                        .iter()
                        .find(|p| (p[0] - x_val).abs() <= 1e-12)
                        .map(|p| p[1])
                });
            if let Some(py) = prev_y
                && py.is_finite()
            {
                if py >= 0. {
                    pos_sum += py;
                } else {
                    neg_sum += py;
                }
            }
        }
        let base = if y_val >= 0. {
            series_base + pos_sum
        } else {
            series_base + neg_sum
        };
        Ok(Some([base, base + y_val]))
    }

    /// Re-lay all Bar series sharing `bar_group_id` (or `baseline_identity` for legacy figures) with `series[index]`.
    pub fn relayout_bar_group(&mut self, index: usize) -> Result<()> {
        let target_group = self.series[index].bar_group_id.clone();
        let target_id = self.series[index].baseline_identity.clone();
        let layout = self.series[index].bar_layout;
        let members: Vec<usize> = self
            .series
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.kind == PlotKind::Bar
                    && match (&target_group, &s.bar_group_id) {
                        (Some(a), Some(b)) => a.same_object(b),
                        (None, None) => s.baseline_identity.same_object(&target_id),
                        _ => false,
                    }
            })
            .map(|(i, _)| i)
            .collect();
        let count = members.len();
        if count == 0 {
            return Ok(());
        }
        for (column, member_idx) in members.into_iter().enumerate() {
            let s = &mut self.series[member_idx];
            s.bar_layout = layout;
            let mut previous = None;
            let mut spacing = None::<f64>;
            for p in s.points.iter() {
                if let Some(x) = previous {
                    let delta = p[0] - x;
                    spacing = Some(spacing.map_or(delta, |old| old.min(delta)));
                }
                previous = Some(p[0]);
            }
            let spacing = spacing.unwrap_or(1.);
            let rel_w = s.bar_relative_width.unwrap_or(0.8);
            match layout {
                BarLayout::Stacked => {
                    s.bar_width = spacing * rel_w;
                    s.bar_offset = 0.;
                }
                BarLayout::Grouped => {
                    if count == 1 && s.bar_group_width.is_none() {
                        s.bar_width = spacing * rel_w;
                        s.bar_offset = 0.;
                    } else {
                        let group_w = s.bar_group_width.unwrap_or(0.8);
                        let pitch = spacing * group_w / count as f64;
                        s.bar_width =
                            if s.bar_relative_width.is_some() || s.bar_group_width.is_some() {
                                pitch * rel_w
                            } else {
                                pitch
                            };
                        s.bar_offset = (column as f64 - (count as f64 - 1.) / 2.) * pitch;
                    }
                }
            }
            if !s.bar_width.is_finite() || s.bar_width <= 0. || !s.bar_offset.is_finite() {
                return Err("Bar spacing cannot be represented".into());
            }
        }
        Ok(())
    }

    fn bounds_with_axes_checked(
        &self,
        axes: [AxisTransform; 2],
        check: &impl Fn() -> Result<()>,
    ) -> Result<([f64; 2], [f64; 2])> {
        let (x, y) = self.data_extent(axes, check)?;
        Ok((self.limits(0, x, axes[0]), self.limits(1, y, axes[1])))
    }
    /// Whether nothing the axes draws leaves the shown ranges `x` and `y`.
    /// Then points and lines on the frame can be drawn in full.
    fn data_fits(&self, axes: [AxisTransform; 2], x: [f64; 2], y: [f64; 2]) -> bool {
        let inside = |data: [f64; 2], shown: [f64; 2], axis: AxisTransform| {
            let [low, high] = shown.map(|v| axis.forward(v));
            let slack = (high - low) * 1e-9;
            data[0] > data[1]
                || (axis.forward(data[0]) >= low - slack && axis.forward(data[1]) <= high + slack)
        };
        self.data_extent(axes, &|| Ok(()))
            .is_ok_and(|(a, b)| inside(a, x, axes[0]) && inside(b, y, axes[1]))
    }
    /// The range of all that the axes draws, before limits are chosen.
    fn data_extent(
        &self,
        axes: [AxisTransform; 2],
        check: &impl Fn() -> Result<()>,
    ) -> Result<([f64; 2], [f64; 2])> {
        check()?;
        if self.baselines.len() > MAX_BASELINES {
            return Err("Baseline record bound exceeded".into());
        }
        let (mut x, mut y) = (
            [f64::INFINITY, f64::NEG_INFINITY],
            [f64::INFINITY, f64::NEG_INFINITY],
        );
        for (series_index, s) in self.series.iter().enumerate().filter(|(_, s)| s.visible) {
            if let Some([across, up]) = s.data_range {
                for v in across.into_iter().filter(|v| axes[0].accepts(*v)) {
                    x = [x[0].min(v), x[1].max(v)];
                }
                for v in up.into_iter().filter(|v| axes[1].accepts(*v)) {
                    y = [y[0].min(v), y[1].max(v)];
                }
            }
            let baseline = matches!(s.kind, PlotKind::Bar | PlotKind::Stem)
                .then(|| self.render_baseline(series_index, axes[1]))
                .transpose()?;
            if let Some(width) = s.complete_patch_width() {
                s.visit_patch_points_checked(width, axes, check, |[a, b], accepted| {
                    if accepted {
                        x[0] = x[0].min(a);
                        x[1] = x[1].max(a);
                        y[0] = y[0].min(b);
                        y[1] = y[1].max(b);
                    }
                })?;
                continue;
            }
            for (i, [a, b]) in s.points.iter().enumerate() {
                if i.is_multiple_of(4096) {
                    check()?;
                }
                if s.vertex_face_accepts(i, axes) {
                    let (lo, hi) = if s.kind == PlotKind::Bar {
                        (
                            a + s.bar_offset - s.bar_width / 2.,
                            a + s.bar_offset + s.bar_width / 2.,
                        )
                    } else {
                        (a, a)
                    };
                    x[0] = x[0].min(if axes[0].accepts(lo) { lo } else { a });
                    x[1] = x[1].max(if axes[0].accepts(hi) { hi } else { a });
                    if s.kind == PlotKind::Bar && s.bar_layout == BarLayout::Stacked {
                        if let Some([base_y, top_y]) = self.bar_y_span(series_index, i, axes[1])? {
                            if axes[1].accepts(base_y) {
                                y[0] = y[0].min(base_y);
                                y[1] = y[1].max(base_y);
                            }
                            if axes[1].accepts(top_y) {
                                y[0] = y[0].min(top_y);
                                y[1] = y[1].max(top_y);
                            }
                        }
                    } else {
                        y[0] = y[0].min(b);
                        y[1] = y[1].max(b);
                        if let Some(baseline) = baseline
                            && axes[1].accepts(baseline)
                        {
                            y[0] = y[0].min(baseline);
                            y[1] = y[1].max(baseline);
                        }
                    }
                }
            }
        }
        for image in self.extras.images.iter().filter(|i| i.visible) {
            let (ix, iy) = image.extent();
            x = [x[0].min(ix[0]), x[1].max(ix[1])];
            y = [y[0].min(iy[0]), y[1].max(iy[1])];
        }
        for volume in self.extras.volumes.iter().filter(|v| v.visible) {
            let (vx, vy, _) = volume.extent();
            x = [x[0].min(vx[0]), x[1].max(vx[1])];
            y = [y[0].min(vy[0]), y[1].max(vy[1])];
        }
        for line in self
            .extras
            .constant_lines
            .iter()
            .filter(|l| l.visible && l.pattern != LinePattern::None)
        {
            match line.axis {
                InterceptAxis::X if axes[0].accepts(line.value) => {
                    x[0] = x[0].min(line.value);
                    x[1] = x[1].max(line.value);
                }
                InterceptAxis::Y if axes[1].accepts(line.value) => {
                    y[0] = y[0].min(line.value);
                    y[1] = y[1].max(line.value);
                }
                _ => {}
            }
        }
        for rect in self.extras.rectangles.iter().filter(|r| r.visible) {
            let [rx, ry, rw, rh] = rect.position;
            if axes[0].accepts(rx) && axes[0].accepts(rx + rw) {
                x[0] = x[0].min(rx);
                x[1] = x[1].max(rx + rw);
            }
            if axes[1].accepts(ry) && axes[1].accepts(ry + rh) {
                y[0] = y[0].min(ry);
                y[1] = y[1].max(ry + rh);
            }
        }
        // Independent visible baseline records affect y bounds, never x extents.
        for baseline in &self.baselines {
            check()?;
            if baseline.style.visible && baseline.style.pattern != LinePattern::None {
                let value = baseline.value.resolve(axes[1])?;
                y[0] = y[0].min(value);
                y[1] = y[1].max(value);
            }
        }
        check()?;
        Ok((x, y))
    }
    /// Shown limits of `axis` (0 = X, 1 = Y, 2 = Z) for the range of its data.
    fn limits(&self, axis: usize, data: [f64; 2], transform: AxisTransform) -> [f64; 2] {
        let manual = [self.xlim, self.ylim, self.zlim][axis];
        if manual.is_some() {
            // Beside one fixed end the other is the end of the data.
            return resolve_limits(manual, data, transform);
        }
        let tight = automatic_limits(data, transform);
        if !data.iter().all(|v| v.is_finite()) {
            return tight;
        }
        match self.limit_method(axis) {
            LimitMethod::Tight => tight,
            LimitMethod::Padded => {
                let [low, high] = tight.map(|v| transform.forward(v));
                let margin = (high - low) * 0.07;
                let padded = [low - margin, high + margin].map(|v| transform.inverse(v));
                if padded.iter().all(|v| transform.accepts(*v)) {
                    padded
                } else {
                    tight
                }
            }
            LimitMethod::TickAligned => match &self.extras.rulers[axis].kind {
                RulerKind::Categorical { categories, .. } if !categories.is_empty() => [
                    tight[0].min(0.5),
                    tight[1].max(categories.len() as f64 + 0.5),
                ],
                RulerKind::Categorical { .. } => tight,
                kind @ (RulerKind::Datetime { .. } | RulerKind::Duration { .. }) => {
                    let format = self.extras.rulers[axis].tick_label_format.as_deref();
                    time_axes::tick_aligned_limits(tight, kind, format)
                }
                RulerKind::Numeric if data[0] == data[1] => {
                    let center = transform.forward(data[0]);
                    let around = |d: f64| [center - d, center + d].map(|v| transform.inverse(v));
                    if transform.scale == AxisScale::Log {
                        tick_aligned_limits(around(0.5), transform)
                    } else {
                        around((center.abs() * 1e-3).max(1.)).map(|v| v.clamp(-f64::MAX, f64::MAX))
                    }
                }
                RulerKind::Numeric => tick_aligned_limits(tight, transform),
            },
        }
    }
    /// The method the automatic limits of `axis` use. Images fill the axes
    /// exactly, and so do charts with their own grid and `axis image`.
    fn limit_method(&self, axis: usize) -> LimitMethod {
        let fills = self.ticks_hidden
            || self.frame_hidden
            || self.extras.images.iter().any(|i| i.visible)
            || self.extras.volumes.iter().any(|v| v.visible)
            || (self.extras.equal_aspect && (self.extras.tight_plot_box || self.is_3d()));
        match self.extras.limit_methods[axis] {
            LimitMethod::TickAligned if fills => LimitMethod::Tight,
            method => method,
        }
    }
    pub fn axis_transforms(&self) -> [AxisTransform; 2] {
        self.axis_transforms_checked(&|| Ok(()))
            .expect("Infallible axis checkpoint")
    }
    pub fn axis_transforms_cancellable(
        &self,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<[AxisTransform; 2]> {
        self.axis_transforms_checked(&|| display_check(cancel))
    }
    fn axis_transforms_checked(
        &self,
        check: &impl Fn() -> Result<()>,
    ) -> Result<[AxisTransform; 2]> {
        check()?;
        let mut axes = [
            AxisTransform {
                scale: self.xscale,
                negative: false,
            },
            AxisTransform {
                scale: self.yscale,
                negative: false,
            },
        ];
        for (axis, limits) in [self.xlim, self.ylim].into_iter().enumerate() {
            if axes[axis].scale != AxisScale::Log {
                continue;
            }
            if let Some(range) = limits
                && range.iter().all(|v| v.is_finite())
            {
                axes[axis].negative = range[1] < 0.;
                continue;
            }
            let mut negative = false;
            'series: for series in self.series.iter().filter(|s| s.visible) {
                check()?;
                for (index, point) in series.points.iter().enumerate() {
                    if index.is_multiple_of(4096) {
                        check()?;
                    }
                    if series.vertex_face_accepts(index, [AxisTransform::default(); 2]) {
                        if point[axis] > 0. {
                            negative = false;
                            break 'series;
                        }
                        negative |= point[axis] < 0.;
                    }
                }
            }
            axes[axis].negative = negative;
        }
        check()?;
        Ok(axes)
    }
}
/// Automatic limits from a data range: the shared x/y (and 3-D z) rule.
pub(crate) fn automatic_limits(mut range: [f64; 2], axis: AxisTransform) -> [f64; 2] {
    if axis.scale == AxisScale::Log {
        if !range.iter().all(|x| x.is_finite()) {
            return if axis.negative {
                [-10., -1.]
            } else {
                [1., 10.]
            };
        }
        if axis.forward(range[0]) == axis.forward(range[1]) {
            let center = axis.forward(range[0]);
            return [axis.inverse(center - 0.5), axis.inverse(center + 0.5)];
        }
        return range;
    }
    if !range.iter().all(|v| v.is_finite()) {
        return [0., 1.];
    }
    if range[0] == range[1] {
        let d = (range[0].abs() * 0.05).max(0.5);
        range = [(range[0] - d).max(-f64::MAX), (range[1] + d).min(f64::MAX)];
    }
    range
}
pub fn validate_line_width(width: f64) -> Result<()> {
    if !width.is_finite() || !(0.1..=50.).contains(&width) {
        return Err("Line width must be 0.1..50 points".into());
    }
    Ok(())
}
pub fn validate_limits(v: [f64; 2]) -> Result<()> {
    if !v.iter().all(|v| v.is_finite()) || v[0] >= v[1] {
        Err("Axis limits must be finite and increasing".into())
    } else {
        Ok(())
    }
}
pub fn validate_axis_limits(v: [f64; 2]) -> Result<()> {
    if v[0].is_nan()
        || v[1].is_nan()
        || v[0] == f64::INFINITY
        || v[1] == f64::NEG_INFINITY
        || v[0] >= v[1]
    {
        Err("Axis limits must be increasing (with -inf/inf allowed for auto ends)".into())
    } else {
        Ok(())
    }
}
pub(crate) fn resolve_limits(
    manual: Option<[f64; 2]>,
    data_range: [f64; 2],
    axis: AxisTransform,
) -> [f64; 2] {
    match manual {
        None => automatic_limits(data_range, axis),
        Some([lo, hi]) if lo.is_finite() && hi.is_finite() => [lo, hi],
        Some([lo, hi]) => {
            let auto = automatic_limits(data_range, axis);
            let r_lo = if lo.is_finite() { lo } else { auto[0] };
            let r_hi = if hi.is_finite() { hi } else { auto[1] };
            if r_lo < r_hi {
                [r_lo, r_hi]
            } else if lo.is_finite() {
                let d = (lo.abs() * 0.05).max(0.5);
                [lo, (lo + d).min(f64::MAX)]
            } else {
                let d = (hi.abs() * 0.05).max(0.5);
                [(hi - d).max(-f64::MAX), hi]
            }
        }
    }
}

pub(crate) fn manual_tick_step(ticks: &[f64]) -> f64 {
    let gap = ticks
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(f64::INFINITY, f64::min);
    if !gap.is_finite() || gap <= 0. {
        return 1.;
    }
    let mut decimals = (-gap.log10().floor()).clamp(0., 8.) as i32;
    while decimals < 8 {
        let factor = 10f64.powi(decimals);
        if ticks
            .iter()
            .all(|v| (v * factor - (v * factor).round()).abs() < 1e-8)
        {
            break;
        }
        decimals += 1;
    }
    10f64.powi(-decimals)
}

impl Axes {
    /// Shape of the plot box: set by `pbaspect` or `axis square`, or the shape
    /// of the limits after `axis image`.
    pub fn plot_box_aspect(&self) -> Option<[f64; 3]> {
        self.extras.effective_plot_box_aspect_ratio().or_else(|| {
            let linear = self.xscale == AxisScale::Linear && self.yscale == AxisScale::Linear;
            if !self.extras.tight_plot_box || !linear || self.is_3d() {
                return None;
            }
            let (x, y) = self.bounds();
            let (width, height) = (x[1] - x[0], y[1] - y[0]);
            let ratio = width / height;
            (ratio.is_finite() && ratio > 0.).then_some([width, height, 1.])
        })
    }
    /// Effective tick values and step for `axis` (0 = X, 1 = Y, 2 = Z).
    pub fn effective_ticks(&self, axis: usize) -> (Vec<f64>, f64) {
        if let Some(manual) = &self.extras.rulers[axis].ticks {
            let step = if manual.len() >= 2 {
                manual_tick_step(manual)
            } else {
                1.
            };
            return (manual.clone(), step);
        }
        if axis == 0
            && let Some(leaves) = &self.extras.leaf_ticks
        {
            return ((1..=leaves.len()).map(|i| i as f64).collect(), 1.);
        }
        let range = match axis {
            0 => self.bounds().0,
            1 => self.bounds().1,
            _ => self.zbounds(),
        };
        match &self.extras.rulers[axis].kind {
            RulerKind::Datetime { .. } => {
                let (ticks, step, _) = time_axes::datetime_ticks(range);
                return (ticks, step);
            }
            RulerKind::Duration { format, unit_ms } => {
                let fmt = self.extras.rulers[axis]
                    .tick_label_format
                    .as_deref()
                    .unwrap_or(if format.is_empty() {
                        crate::duration_array::DEFAULT_FORMAT
                    } else {
                        format
                    });
                return time_axes::duration_ticks(range, *unit_ms, fmt);
            }
            RulerKind::Categorical { categories, .. } => {
                return ((1..=categories.len()).map(|i| i as f64).collect(), 1.);
            }
            RulerKind::Numeric => {}
        }
        let transform = if axis < 2 {
            self.axis_transforms()[axis]
        } else {
            AxisTransform::default()
        };
        if transform.scale == AxisScale::Log {
            (
                transform
                    .ticks(range.map(|v| transform.forward(v)))
                    .into_iter()
                    .map(|v| transform.inverse(v))
                    .collect(),
                0.,
            )
        } else {
            svg::ticks(range)
        }
    }

    /// Effective tick labels for `axis` (0 = X, 1 = Y, 2 = Z) matching `effective_ticks`.
    pub fn effective_tick_labels(&self, axis: usize) -> Vec<String> {
        let (ticks, step) = self.effective_ticks(axis);
        let ruler = &self.extras.rulers[axis];
        if let Some(labels) = &ruler.tick_labels {
            return (0..ticks.len())
                .map(|i| labels.get(i).cloned().unwrap_or_default())
                .collect();
        }
        if axis == 0
            && let Some(leaves) = &self.extras.leaf_ticks
        {
            return ticks
                .iter()
                .map(|v| {
                    if *v >= 1. && v.fract() == 0. {
                        leaves.get(*v as usize - 1).cloned().unwrap_or_default()
                    } else {
                        String::new()
                    }
                })
                .collect();
        }
        let transform = if axis < 2 {
            self.axis_transforms()[axis]
        } else {
            AxisTransform::default()
        };
        ticks
            .into_iter()
            .map(|v| self.format_tick_label(axis, v, step, transform))
            .collect()
    }

    fn axis_range(&self, axis: usize) -> [f64; 2] {
        match axis {
            0 => self.bounds().0,
            1 => self.bounds().1,
            _ => self.zbounds(),
        }
    }
    /// The format the tick labels of a datetime `axis` have when none is set.
    pub fn date_tick_format(&self, axis: usize) -> String {
        match &self.extras.rulers[axis].kind {
            RulerKind::Datetime { format, .. } => {
                time_axes::date_tick_format(self.axis_range(axis), format).into()
            }
            _ => String::new(),
        }
    }

    /// Format one automatic tick value for `axis`, applying Exponent and TickLabelFormat.
    pub fn format_tick_label(
        &self,
        axis: usize,
        value: f64,
        step: f64,
        transform: AxisTransform,
    ) -> String {
        let ruler = &self.extras.rulers[axis];
        match &ruler.kind {
            RulerKind::Datetime { format, .. } => {
                let fmt = match &ruler.tick_label_format {
                    Some(explicit) => explicit.as_str(),
                    None => time_axes::date_tick_format(self.axis_range(axis), format),
                };
                return time_axes::format_datetime_tick(value, fmt);
            }
            RulerKind::Duration { format, unit_ms } => {
                let fmt = ruler
                    .tick_label_format
                    .as_deref()
                    .unwrap_or(if format.is_empty() {
                        crate::duration_array::DEFAULT_FORMAT
                    } else {
                        format
                    });
                return time_axes::format_duration_tick(value, *unit_ms, fmt);
            }
            RulerKind::Categorical { categories, .. } => {
                return if value >= 1. && value.fract() == 0. {
                    categories
                        .get(value as usize - 1)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    String::new()
                };
            }
            RulerKind::Numeric => {}
        }
        let scale_pow = if ruler.exponent != 0 {
            10f64.powi(ruler.exponent)
        } else {
            1.
        };
        let scaled = if ruler.exponent != 0 && scale_pow.is_finite() && scale_pow != 0. {
            value / scale_pow
        } else {
            value
        };
        let scaled_step = if ruler.exponent != 0 && scale_pow.is_finite() && scale_pow != 0. {
            step / scale_pow
        } else {
            step
        };
        if let Some(fmt) = &ruler.tick_label_format
            && let Ok(text) = crate::display_format::text_format::format_items(
                "TickLabelFormat",
                &fmt.replace("\\%", "%%"),
                &[crate::display_format::text_format::Item::Num(scaled)],
                &std::sync::atomic::AtomicBool::new(false),
            )
        {
            return text;
        }
        if transform.scale == AxisScale::Log {
            transform.label(transform.forward(scaled))
        } else {
            svg::tick_text(scaled, scaled_step)
        }
    }
}

pub fn series_from_matrices(x: Option<&Matrix>, y: &Matrix, kind: PlotKind) -> Result<Vec<Series>> {
    if kind == PlotKind::Patch {
        return Err("Patch needs explicit face geometry".into());
    }
    if y.len() > MAX_POINTS {
        return Err("Plot exceeds 1000000 points".into());
    }
    let vector = |m: &Matrix| m.rows() == 1 || m.cols() == 1;
    if matches!(kind, PlotKind::Stairs | PlotKind::Stem)
        && let Some(x) = x
        && ((!vector(y) && vector(x) && x.len() != y.rows())
            || (!vector(x) && (vector(y) || x.rows() != y.rows() || x.cols() != y.cols())))
    {
        return Err(
            "stairs/stem need matching vectors, matching matrices, or an X vector matching Y rows"
                .into(),
        );
    }
    let mut transpose = false;
    let mut transpose_x = false;
    let scalar_x_row_y =
        kind == PlotKind::Bar && x.is_some_and(|x| x.len() == 1) && y.rows() == 1 && y.cols() > 1;
    let scalar_pair = kind == PlotKind::Line
        && x.is_some_and(|x| {
            vector(x)
                && vector(y)
                && ((x.len() == 1 && y.len() > 1) || (y.len() == 1 && x.len() > 1))
        });
    let (count, len) = if scalar_x_row_y {
        (y.cols(), 1)
    } else if scalar_pair {
        (x.unwrap().len().max(y.len()), 1)
    } else if vector(y) {
        (1, y.len())
    } else {
        (y.cols(), y.rows())
    };
    let (count, len) = if let Some(x) = x {
        if scalar_x_row_y || scalar_pair {
            (count, len)
        } else if vector(x) {
            if x.len() == len {
                (count, len)
            } else if !vector(y) && x.len() == y.cols() {
                transpose = true;
                (y.rows(), y.cols())
            } else {
                return Err("Plot vector length does not match the matrix rows or columns".into());
            }
        } else if vector(y) && y.len() == x.rows() {
            (x.cols(), x.rows())
        } else if vector(y) && y.len() == x.cols() {
            transpose_x = true;
            (x.rows(), x.cols())
        } else if x.rows() == y.rows() && x.cols() == y.cols() {
            (count, len)
        } else {
            return Err("Plot matrices must have equal sizes".into());
        }
    } else {
        (count, len)
    };
    if count.saturating_mul(len) > MAX_POINTS
        || (kind == PlotKind::Bar && count.saturating_mul(len) > 10000)
    {
        return Err("Plot exceeds point or bar limit".into());
    }
    if count > MAX_PLOT_SERIES {
        return Err("Plot exceeds series storage budget".into());
    }
    if matches!(kind, PlotKind::Bar | PlotKind::Stem) && count > MAX_SERIES {
        return Err("Bar and stem plots support up to 64 chart series".into());
    }
    let bar_group_id = (kind == PlotKind::Bar).then(crate::ObjectIdentity::default);
    let build = |c| -> Result<Series> {
        let points: Vec<_> = (0..len)
            .map(|r| {
                let a = x.map_or(r as f64 + 1., |m| {
                    if scalar_pair {
                        if m.len() == 1 {
                            m.data()[0]
                        } else {
                            m.data()[c]
                        }
                    } else if vector(m) {
                        m.data()[r]
                    } else if transpose_x {
                        m.get(c, r)
                    } else {
                        m.get(r, c)
                    }
                });
                let b = if scalar_x_row_y {
                    y.get(0, c)
                } else if scalar_pair {
                    if y.len() == 1 {
                        y.data()[0]
                    } else {
                        y.data()[c]
                    }
                } else if vector(y) {
                    y.data()[r]
                } else if transpose {
                    y.get(c, r)
                } else {
                    y.get(r, c)
                };
                [a, b]
            })
            .collect();
        let mut s = Series::new(points, kind);
        s.bar_group_id = bar_group_id.clone();
        if kind == PlotKind::Bar {
            if s.points.iter().any(|p| !p[0].is_finite())
                || s.points
                    .iter()
                    .zip(s.points.iter().skip(1))
                    .any(|(a, b)| a[0] >= b[0])
            {
                return Err("Bar x coordinates must be finite and strictly increasing".into());
            }
            let spacing = s
                .points
                .iter()
                .zip(s.points.iter().skip(1))
                .map(|(a, b)| b[0] - a[0])
                .reduce(f64::min)
                .unwrap_or(1.);
            s.bar_width = spacing * 0.8 / count as f64;
            s.bar_offset = (c as f64 - (count as f64 - 1.) / 2.) * s.bar_width;
            if !s.bar_width.is_finite() || s.bar_width <= 0. {
                return Err("Bar spacing cannot be represented".into());
            }
        }
        Ok(s)
    };
    if count > 1 && count * len >= 100_000 {
        (0..count).into_par_iter().map(build).collect()
    } else {
        (0..count).map(build).collect()
    }
}

/// Default figure `[left bottom width height]` in pixels.
pub const DEFAULT_FIGURE_POSITION: [f64; 4] = [100.0, 100.0, 960.0, 560.0];

/// An enumerated graphics property value as MATLAB matches it: an exact
/// case-insensitive match wins, otherwise a prefix of exactly one choice.
/// Unknown, empty or ambiguous text gives None.
pub fn match_choice<'a>(text: &str, choices: &[&'a str]) -> Option<&'a str> {
    if text.is_empty() {
        return None;
    }
    if let Some(exact) = choices.iter().find(|c| c.eq_ignore_ascii_case(text)) {
        return Some(exact);
    }
    let mut hits = choices.iter().filter(|c| {
        c.len() > text.len() && c.as_bytes()[..text.len()].eq_ignore_ascii_case(text.as_bytes())
    });
    match (hits.next(), hits.next()) {
        (Some(one), None) => Some(one),
        _ => None,
    }
}

/// Coordinate units for `Figure.Position` / `OuterPosition` / `InnerPosition`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FigureUnits {
    #[default]
    Pixels,
    Normalized,
    Inches,
    Centimeters,
    Points,
    Characters,
}

impl FigureUnits {
    pub const SCREEN_SIZE: [f64; 2] = [1920.0, 1080.0];
    pub const DPI: f64 = 96.0;
    pub const CHAR_CELL_PX: [f64; 2] = [5.0, 13.0];

    pub fn parse(s: &str) -> Result<Self> {
        let choices = [
            "pixels",
            "normalized",
            "inches",
            "centimeters",
            "points",
            "characters",
        ];
        match match_choice(s, &choices).unwrap_or_default() {
            "pixels" => Ok(Self::Pixels),
            "normalized" => Ok(Self::Normalized),
            "inches" => Ok(Self::Inches),
            "centimeters" => Ok(Self::Centimeters),
            "points" => Ok(Self::Points),
            "characters" => Ok(Self::Characters),
            _ => Err(
                "Units supports 'pixels', 'normalized', 'inches', 'centimeters', 'points' or 'characters'"
                    .into(),
            ),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pixels => "pixels",
            Self::Normalized => "normalized",
            Self::Inches => "inches",
            Self::Centimeters => "centimeters",
            Self::Points => "points",
            Self::Characters => "characters",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Pixels
    }

    pub fn rect_from_pixels(self, px: [f64; 4]) -> [f64; 4] {
        match self {
            Self::Pixels => px,
            Self::Normalized => [
                px[0] / Self::SCREEN_SIZE[0],
                px[1] / Self::SCREEN_SIZE[1],
                px[2] / Self::SCREEN_SIZE[0],
                px[3] / Self::SCREEN_SIZE[1],
            ],
            Self::Inches => px.map(|v| v / Self::DPI),
            Self::Centimeters => px.map(|v| v * 2.54 / Self::DPI),
            Self::Points => px.map(|v| v * 72.0 / Self::DPI),
            Self::Characters => [
                px[0] / Self::CHAR_CELL_PX[0],
                px[1] / Self::CHAR_CELL_PX[1],
                px[2] / Self::CHAR_CELL_PX[0],
                px[3] / Self::CHAR_CELL_PX[1],
            ],
        }
    }

    /// Rectangle in these units, relative to a parent of `parent` pixels, as
    /// fractions of the parent. Normalized values are returned bit-exact.
    pub fn rect_to_parent_normalized(self, val: [f64; 4], parent: [f64; 2]) -> [f64; 4] {
        if self == Self::Normalized {
            return val;
        }
        let px = self.rect_to_pixels(val);
        [
            px[0] / parent[0],
            px[1] / parent[1],
            px[2] / parent[0],
            px[3] / parent[1],
        ]
    }

    /// Inverse of `rect_to_parent_normalized`.
    pub fn rect_from_parent_normalized(self, val: [f64; 4], parent: [f64; 2]) -> [f64; 4] {
        if self == Self::Normalized {
            return val;
        }
        self.rect_from_pixels([
            val[0] * parent[0],
            val[1] * parent[1],
            val[2] * parent[0],
            val[3] * parent[1],
        ])
    }

    pub fn rect_to_pixels(self, val: [f64; 4]) -> [f64; 4] {
        match self {
            Self::Pixels => val,
            Self::Normalized => [
                val[0] * Self::SCREEN_SIZE[0],
                val[1] * Self::SCREEN_SIZE[1],
                val[2] * Self::SCREEN_SIZE[0],
                val[3] * Self::SCREEN_SIZE[1],
            ],
            Self::Inches => val.map(|v| v * Self::DPI),
            Self::Centimeters => val.map(|v| v * Self::DPI / 2.54),
            Self::Points => val.map(|v| v * Self::DPI / 72.0),
            Self::Characters => [
                val[0] * Self::CHAR_CELL_PX[0],
                val[1] * Self::CHAR_CELL_PX[1],
                val[2] * Self::CHAR_CELL_PX[0],
                val[3] * Self::CHAR_CELL_PX[1],
            ],
        }
    }
}

/// Window presentation state for `Figure.WindowState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowState {
    #[default]
    Normal,
    Minimized,
    Maximized,
    Fullscreen,
}

impl WindowState {
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "normal" => Ok(Self::Normal),
            "minimized" => Ok(Self::Minimized),
            "maximized" => Ok(Self::Maximized),
            "fullscreen" => Ok(Self::Fullscreen),
            _ => Err(
                "WindowState supports 'normal', 'minimized', 'maximized' or 'fullscreen'".into(),
            ),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Minimized => "minimized",
            Self::Maximized => "maximized",
            Self::Fullscreen => "fullscreen",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Normal
    }
}

/// A figure owns an active axes and optional non-overlapping subplot axes.
/// Dereferencing addresses the active axes for existing numerical clients.
#[derive(Clone, Debug)]
pub struct Figure {
    /// Process-local identity; cloned snapshots retain it, decoded objects do not.
    pub identity: crate::ObjectIdentity,
    pub axes: Axes,
    pub layout: Option<Layout>,
    pub textboxes: Vec<TextBox>,
    pub annotations: Vec<Annotation>,
    pub name: String,
    /// None preserves legacy fixed Light/manual appearance.
    pub appearance: Option<FigureAppearance>,
    /// Optional legacy MATLAB print preference; MatRust exports retain resolved RGB.
    pub invert_hardcopy: Option<bool>,
    /// Manual canvas RGB. Use set_canvas_color to record explicit assignments.
    pub color: [u8; 3],
    /// Figure-level alphamap (independent of VolumeObject.Alphamap).
    pub alphamap: Option<std::sync::Arc<Vec<f64>>>,
    /// `sliceViewer` objects owned by this figure.
    pub slice_viewers: Vec<SliceViewerObject>,
    /// `orthosliceViewer` objects owned by this figure.
    pub orthoslice_viewers: Vec<OrthosliceViewerObject>,
    /// Window `[left bottom width height]` stored in pixels.
    pub position: [f64; 4],
    /// Active units for `Position`, `InnerPosition` and `OuterPosition`.
    pub units: FigureUnits,
    /// Whether the window title includes `"Figure n: "`.
    pub number_title: bool,
    /// Whether the figure window is visible on desktop.
    pub visible: bool,
    /// Whether the figure window is user-resizable.
    pub resize: bool,
    /// Window presentation state.
    pub window_state: WindowState,
    /// Figure NextPlot: what a high-level plot does to the figure first.
    pub next_plot: FigureNextPlot,
    /// Stored MATLAB print/paper properties (no effect on rendering).
    pub paper: FigurePaper,
}
/// MATLAB figure print/paper properties (stored and queried; no effect on render).
#[derive(Clone, Debug, PartialEq)]
pub struct FigurePaper {
    pub paper_type: String,
    pub paper_orientation: String,
    pub paper_units: String,
    pub paper_position: [f64; 4],
    pub paper_position_mode: String,
    pub paper_size: [f64; 2],
}
impl Default for FigurePaper {
    fn default() -> Self {
        Self {
            paper_type: "usletter".into(),
            paper_orientation: "portrait".into(),
            paper_units: "inches".into(),
            paper_position: [0.25, 2.5, 8.0, 6.0],
            paper_position_mode: "auto".into(),
            paper_size: [8.5, 11.0],
        }
    }
}
/// Figure `NextPlot`: `add` keeps the children, `replacechildren` clears them
/// (clf) and `replace` also resets the figure (clf reset) before each plot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FigureNextPlot {
    #[default]
    Add,
    Replace,
    ReplaceChildren,
}
impl FigureNextPlot {
    pub fn parse(s: &str) -> Result<Self> {
        match match_choice(s, &["add", "replace", "replacechildren"]) {
            Some("add") => Ok(Self::Add),
            Some("replace") => Ok(Self::Replace),
            Some("replacechildren") => Ok(Self::ReplaceChildren),
            _ => Err("Figure NextPlot supports add, replace or replacechildren".into()),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Replace => "replace",
            Self::ReplaceChildren => "replacechildren",
        }
    }
}
impl Default for Figure {
    fn default() -> Self {
        Self {
            identity: Default::default(),
            axes: Axes {
                palette_cycle: Some(PaletteCycle::new(PaletteVersion::MatRustModern1)),
                ..Axes::default()
            },
            layout: None,
            textboxes: Vec::new(),
            annotations: Vec::new(),
            name: String::new(),
            appearance: Some(FigureAppearance::default()),
            invert_hardcopy: None,
            color: [255; 3],
            alphamap: None,
            slice_viewers: Vec::new(),
            orthoslice_viewers: Vec::new(),
            position: DEFAULT_FIGURE_POSITION,
            units: FigureUnits::default(),
            number_title: true,
            visible: true,
            resize: true,
            window_state: WindowState::default(),
            next_plot: FigureNextPlot::default(),
            paper: FigurePaper::default(),
        }
    }
}
impl Figure {
    /// Figure alphamap, defaulting to a 64-element linear ramp [0, 1].
    pub fn effective_alphamap(&self) -> std::sync::Arc<Vec<f64>> {
        self.alphamap
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(default_volume_alphamap(64)))
    }
}
impl std::ops::Deref for Figure {
    type Target = Axes;
    fn deref(&self) -> &Axes {
        &self.axes
    }
}
impl std::ops::DerefMut for Figure {
    fn deref_mut(&mut self) -> &mut Axes {
        &mut self.axes
    }
}
impl Figure {
    /// New empty axes inherit saved document policy, never the current host theme.
    pub fn fresh_axes(&self) -> Axes {
        Axes {
            palette_cycle: self
                .appearance
                .and_then(|a| a.series_palette)
                .map(PaletteCycle::new),
            ..Axes::default()
        }
    }
    pub fn has_static_style_metadata(&self) -> bool {
        self.invert_hardcopy.is_some()
            || self
                .all_axes()
                .any(|(_, a)| a.colors.is_some_and(|c| c.legend.is_some()))
    }
    pub fn has_palette_metadata(&self) -> bool {
        self.appearance.is_some_and(|a| a.series_palette.is_some())
            || self.all_axes().any(|(_, a)| {
                a.palette_cycle.is_some() || a.series.iter().any(|s| s.auto_palette.is_some())
            })
    }
    pub fn geometry_ledger(&self) -> Result<coordinates::GeometryLedger> {
        geometry_ledger(self.all_axes().flat_map(|(_, axes)| axes.series.iter()))
    }

    pub fn new(x: &Matrix, y: &Matrix) -> Result<Self> {
        let mut result = Self::default();
        result.add(series_from_matrices(Some(x), y, PlotKind::Line)?)?;
        Ok(result)
    }
    pub fn point_count(&self) -> usize {
        self.all_axes().map(|(_, a)| a.point_count()).sum()
    }
    pub fn series_count(&self) -> usize {
        self.all_axes().map(|(_, a)| a.series.len()).sum()
    }
    pub fn same_snapshot(&self, other: &Self) -> bool {
        self.same_metadata(other)
            && self
                .all_axes()
                .zip(other.all_axes())
                .all(|((_, a), (_, b))| a.same_snapshot(b))
    }
    pub fn position_pixels(&self) -> [f64; 4] {
        self.position
    }

    pub fn position_in_units(&self) -> [f64; 4] {
        self.units.rect_from_pixels(self.position)
    }

    pub fn set_position_in_units(&mut self, pos: [f64; 4]) -> Result<()> {
        let px = self.units.rect_to_pixels(pos);
        if !px.iter().all(|v| v.is_finite()) || px[2] <= 0.0 || px[3] <= 0.0 {
            return Err("Figure Position must be [left bottom width height] with finite values and positive width and height".into());
        }
        let previous = std::mem::replace(&mut self.position, px);
        // Axes in absolute units keep their size and offset in the parent.
        if let Err(e) = self.refresh_unit_axes() {
            self.position = previous;
            return Err(e);
        }
        Ok(())
    }

    pub fn export_svg_size(&self) -> [f64; 2] {
        [
            self.position[2].clamp(64.0, 8192.0),
            self.position[3].clamp(64.0, 8192.0),
        ]
    }

    pub fn export_size_pixels(&self) -> [u32; 2] {
        let [w, h] = self.export_svg_size();
        [w.round() as u32, h.round() as u32]
    }

    pub(crate) fn same_metadata(&self, other: &Self) -> bool {
        self.name == other.name
            && self.color == other.color
            && self.appearance == other.appearance
            && self.invert_hardcopy == other.invert_hardcopy
            && self.position == other.position
            && self.units == other.units
            && self.number_title == other.number_title
            && self.visible == other.visible
            && self.resize == other.resize
            && self.window_state == other.window_state
            && self.textboxes == other.textboxes
            && self.annotations == other.annotations
            && self.layout.as_ref().map(|l| {
                (
                    l.active,
                    l.tiled,
                    &l.title,
                    l.title_style,
                    &l.subtitle,
                    &l.xlabel,
                    &l.ylabel,
                    l.label_styles,
                    &l.text_interpreters,
                    &l.text_lines,
                    l.tile_spacing,
                    l.padding,
                )
            }) == other.layout.as_ref().map(|l| {
                (
                    l.active,
                    l.tiled,
                    &l.title,
                    l.title_style,
                    &l.subtitle,
                    &l.xlabel,
                    &l.ylabel,
                    l.label_styles,
                    &l.text_interpreters,
                    &l.text_lines,
                    l.tile_spacing,
                    l.padding,
                )
            })
            && self.all_axes().count() == other.all_axes().count()
            && self
                .all_axes()
                .zip(other.all_axes())
                .all(|((p, a), (q, b))| p == q && a.same_metadata(b))
            && self.slice_viewers.len() == other.slice_viewers.len()
            && self
                .slice_viewers
                .iter()
                .zip(&other.slice_viewers)
                .all(|(a, b)| a.same_metadata(b))
            && self.orthoslice_viewers.len() == other.orthoslice_viewers.len()
            && self
                .orthoslice_viewers
                .iter()
                .zip(&other.orthoslice_viewers)
                .all(|(a, b)| a.same_metadata(b))
    }
    pub fn validate(&self) -> Result<()> {
        if self.name.len() > 4096 {
            return Err("Figure Name exceeds 4096 UTF-8 bytes".into());
        }
        if !self.position.iter().all(|v| v.is_finite())
            || self.position[2] <= 0.0
            || self.position[3] <= 0.0
        {
            return Err(
                "Figure Position must have finite values and positive width and height".into(),
            );
        }
        textbox::validate_textboxes(&self.textboxes)?;
        annotation::validate_annotations(&self.annotations)?;
        if let Some(layout) = &self.layout {
            layout.validate()?;
        }
        if self.empty_layout() && !self.axes.same_metadata(&self.fresh_axes()) {
            return Err("Empty tiled layout contains hidden axes data".into());
        }
        self.geometry_ledger()?;
        let mut identities = std::collections::HashSet::new();
        identities.insert(self.identity.recovery_key());
        for (_, axes) in self.all_axes() {
            if axes.baselines.len() > MAX_BASELINES {
                return Err("Axes exceeds 64 baseline objects".into());
            }
            for id in std::iter::once(&axes.identity)
                .chain(axes.series.iter().map(|s| &s.identity))
                .chain(axes.legend_state.iter().map(|s| &s.identity))
                .chain(axes.baselines.iter().map(|b| &b.identity))
            {
                if !identities.insert(id.recovery_key()) {
                    return Err("A graphics object identity appears twice in one figure".into());
                }
            }
        }
        for id in self
            .textboxes
            .iter()
            .map(|t| &t.identity)
            .chain(self.annotations.iter().map(|a| &a.identity))
        {
            if !identities.insert(id.recovery_key()) {
                return Err("A graphics object identity appears twice in one figure".into());
            }
        }
        for (_, axes) in self.all_axes() {
            axes.validate()?;
        }
        for sv in &self.slice_viewers {
            sv.validate()?;
        }
        for ov in &self.orthoslice_viewers {
            ov.validate()?;
        }
        if self
            .all_axes()
            .any(|(_, a)| a.placement.is_some() || a.legend_location.requires_extended_layout())
        {
            self.validate_layout_overlap()?;
        }
        Ok(())
    }
    fn validate_layout_overlap(&self) -> Result<()> {
        let geometry = self.resolved_axes_geometry()?;
        let explicitly_placed: Vec<bool> = self
            .all_axes()
            .map(|(_, a)| a.placement.is_some())
            .collect();
        for (i, (_, a)) in geometry.iter().enumerate() {
            for (j, (_, b)) in geometry[..i].iter().enumerate() {
                if explicitly_placed[i] || explicitly_placed[j] {
                    continue;
                }
                if a.data.overlaps(b.data)
                    || a.legend.is_some_and(|r| {
                        r.overlaps(b.data) || b.legend.is_some_and(|s| r.overlaps(s))
                    })
                    || b.legend.is_some_and(|r| r.overlaps(a.data))
                {
                    return Err(
                        "Resolved axes or outside legends overlap; edit the held layout boundaries"
                            .into(),
                    );
                }
            }
        }
        let canvas = LegendRect::new([0., 0., 1., 1.]);
        let original = self.normalized_axes_positions();
        let held: Vec<_> = self
            .all_axes()
            .zip(original)
            .map(|((_, a), (_, original))| {
                let request = a.placement.map_or(original, |p| {
                    if !p.imported_solved && p.constraint == PositionConstraint::OuterPosition {
                        p.requested_outer
                    } else {
                        p.requested_inner
                    }
                });
                LegendRect::from_normalized(request, canvas)
            })
            .collect();
        for (i, r) in held.iter().enumerate() {
            if held[..i].iter().enumerate().any(|(j, other)| {
                !explicitly_placed[i] && !explicitly_placed[j] && r.overlaps(*other)
            }) {
                return Err("Held axes layout allocations overlap".into());
            }
        }
        Ok(())
    }
    fn other_axes_fingerprint(&self) -> (usize, usize) {
        match &self.layout {
            None => (0, 0),
            Some(layout) => (
                layout.others.len(),
                layout.others.iter().map(|p| p.axes.series.len()).sum(),
            ),
        }
    }
    fn cached_append_totals(&self) -> Option<graphics_extras::AppendTotals> {
        let totals = self.axes.extras.append_cache.0?;
        let (other_axes_count, other_axes_series_len) = self.other_axes_fingerprint();
        if totals.figure_key == self.identity.recovery_key()
            && totals.axes_key == self.axes.identity.recovery_key()
            && totals.axes_series_len == self.axes.series.len()
            && totals.other_axes_count == other_axes_count
            && totals.other_axes_series_len == other_axes_series_len
            && totals.baselines_len == self.axes.baselines.len()
        {
            Some(totals)
        } else {
            None
        }
    }
    /// Populate the incremental append cache after a full `validate()` succeeds.
    pub fn refresh_append_cache(&mut self) {
        let Ok(axes_ledger) = self.axes.geometry_ledger() else {
            self.axes.extras.append_cache.0 = None;
            return;
        };
        let figure_ledger = if self.layout.is_none() {
            axes_ledger
        } else {
            match self.geometry_ledger() {
                Ok(ledger) => ledger,
                Err(_) => {
                    self.axes.extras.append_cache.0 = None;
                    return;
                }
            }
        };
        let (other_axes_count, other_axes_series_len) = self.other_axes_fingerprint();
        let shown_count = self.axes.series.iter().filter(|s| !s.legend_hidden).count();
        let has_base_value = self.axes.series.iter().any(|s| s.base_value.is_some());
        let has_extended_layout = self
            .all_axes()
            .any(|(_, a)| a.placement.is_some() || a.legend_location.requires_extended_layout());
        self.axes.extras.append_cache.0 = Some(graphics_extras::AppendTotals {
            figure_ledger,
            axes_ledger,
            shown_count,
            has_base_value,
            figure_key: self.identity.recovery_key(),
            axes_key: self.axes.identity.recovery_key(),
            axes_series_len: self.axes.series.len(),
            other_axes_count,
            other_axes_series_len,
            baselines_len: self.axes.baselines.len(),
            has_extended_layout,
        });
    }
    /// Append `series` using running totals when the figure was already validated.
    /// Returns `(used_cache, baseline_join_rollback)`.
    pub fn add_incremental(
        &mut self,
        mut series: Vec<Series>,
    ) -> Result<(bool, Option<(usize, usize)>)> {
        let Some(mut totals) = self.cached_append_totals() else {
            geometry_ledger(
                self.all_axes()
                    .flat_map(|(_, axes)| axes.series.iter())
                    .chain(&series),
            )?;
            for s in &series {
                s.validate_auto_palette()?;
                s.validate_patch()?;
                s.validate_face_edge()?;
                s.validate_base_value()?;
            }
            let rollback = self.axes.add_with_baseline_rollback(series)?;
            self.activate_tile();
            return Ok((false, rollback));
        };
        let mut new_figure_ledger = totals.figure_ledger;
        for s in &series {
            new_figure_ledger.add(s.geometry_cost()?)?;
        }
        for s in &series {
            s.validate_auto_palette()?;
            s.validate_patch()?;
            s.validate_face_edge()?;
            s.validate_base_value()?;
            s.validate_z()?;
        }
        let new_axes_ledger = if self.layout.is_none() {
            new_figure_ledger
        } else {
            let mut ledger = totals.axes_ledger;
            for s in &series {
                ledger.add(s.geometry_cost()?)?;
            }
            ledger
        };
        let mut cycle = self.axes.palette_cycle;
        if let Some(cycle) = cycle {
            cycle.validate()?;
        }
        let mut shown = totals.shown_count;
        let mut incoming_has_base_value = false;
        let mut incoming_has_bar = false;
        for (i, s) in series.iter_mut().enumerate() {
            if s.base_value.is_some() {
                incoming_has_base_value = true;
            }
            if s.kind == PlotKind::Bar {
                incoming_has_bar = true;
            } else if s.bar_baseline_visible {
                return Err("Implicit Bar visibility requires a Bar series".into());
            }
            let index = self.axes.series.len() + i;
            let retained_palette = s.auto_palette.is_some();
            if let Some(cycle) = &mut cycle {
                cycle.admit(s);
            }
            if !s.explicit_color && !retained_palette {
                s.color = COLORS[index % COLORS.len()];
            }
            if !s.legend_hidden {
                shown += 1;
                if s.label.is_empty() {
                    s.label = format!("data{shown}");
                }
            }
        }
        let baseline_join = if incoming_has_bar {
            self.axes.prepare_bar_baseline_join(&mut series)?
        } else {
            None
        };
        let baseline_rollback = baseline_join.map(|(index, members)| {
            let old_len = self.axes.baselines[index].members.len();
            self.axes.baselines[index].members.extend(members);
            (index, old_len)
        });
        if let Some(state) = &mut self.axes.legend_state
            && state.auto_update
        {
            state.members.extend(
                series
                    .iter()
                    .filter(|s| !s.legend_hidden)
                    .map(|s| s.identity.clone()),
            );
        }
        self.axes.palette_cycle = cycle;
        self.axes.series.extend(series);
        self.activate_tile();
        totals.figure_ledger = new_figure_ledger;
        totals.axes_ledger = new_axes_ledger;
        totals.shown_count = shown;
        totals.has_base_value |= incoming_has_base_value;
        totals.axes_series_len = self.axes.series.len();
        totals.baselines_len = self.axes.baselines.len();
        self.axes.extras.append_cache.0 = Some(totals);
        Ok((true, baseline_rollback))
    }
    /// Incremental validation for series appended starting at `first` when the
    /// figure was already validated and `add_incremental` hit the cache.
    pub fn validate_incremental_append(&self, first: usize) -> Result<()> {
        let Some(totals) = self.cached_append_totals() else {
            return self.validate();
        };
        let added = self
            .axes
            .series
            .get(first..)
            .ok_or("Invalid new series range")?;
        let mut added_has_bar = false;
        for s in added {
            if s.kind == PlotKind::Bar {
                added_has_bar = true;
            }
            validate_series_item(s)?;
        }
        for ruler in &self.axes.extras.rulers {
            ruler.validate()?;
        }
        if let Some(limits) = self.axes.extras.auto_clim
            && !(limits[0].is_finite() && limits[1].is_finite() && limits[0] < limits[1])
        {
            return Err("CLim must be two finite increasing values".into());
        }
        if let Some(yy) = &self.axes.extras.yy
            && yy.right.len() > MAX_PLOT_SERIES
        {
            return Err("Right y-axis exceeds series storage budget".into());
        }
        if self.axes.yscale == AxisScale::Log && totals.has_base_value {
            let axis = self.axes.axis_transforms()[1];
            if self
                .axes
                .series
                .iter()
                .any(|s| s.base_value.is_some_and(|v| !axis.accepts(v)))
            {
                return Err(
                    "A logarithmic stem BaseValue must be nonzero and match the axes sign".into(),
                );
            }
        }
        if !self.axes.baselines.is_empty() || added_has_bar {
            if self.axes.baselines.len() > MAX_BASELINES {
                return Err("Axes exceeds 64 baseline objects".into());
            }
            self.axes.validate_baselines()?;
        }
        if totals.has_extended_layout {
            self.validate_layout_overlap()?;
        }
        Ok(())
    }
    pub fn add(&mut self, series: Vec<Series>) -> Result<()> {
        geometry_ledger(
            self.all_axes()
                .flat_map(|(_, axes)| axes.series.iter())
                .chain(&series),
        )?;
        for s in &series {
            s.validate_auto_palette()?;
            s.validate_patch()?;
            s.validate_face_edge()?;
            s.validate_base_value()?;
        }
        self.axes.add(series)?;
        self.activate_tile();
        self.axes.extras.append_cache.0 = None;
        Ok(())
    }
}

fn validate_series_item(s: &Series) -> Result<()> {
    if let Some(q) = &s.quiver {
        q.validate()?;
    }
    s.validate_auto_palette()?;
    s.validate_patch()?;
    s.validate_face_edge()?;
    s.validate_base_value()?;
    if let Some(size) = s.marker_size {
        validate_marker_size(size)?;
    }
    if let Some(width) = s.line_width {
        validate_line_width(width)?;
    }
    s.validate_scatter()?;
    if !s.bar_width.is_finite() || s.bar_width <= 0. || !s.bar_offset.is_finite() {
        return Err("Invalid series geometry".into());
    }
    if s.kind == PlotKind::Bar
        && (s.points.len() > 10000
            || !s.bar_width.is_finite()
            || s.bar_width <= 0.
            || !s.bar_offset.is_finite())
    {
        return Err("Invalid bar geometry or more than 10000 bars per series".into());
    }
    if s.label.len() > 4096 {
        return Err("Series label exceeds 4096 bytes".into());
    }
    s.validate_z()?;
    Ok(())
}

fn geometry_ledger<'a>(
    series: impl IntoIterator<Item = &'a Series>,
) -> Result<coordinates::GeometryLedger> {
    let mut ledger = coordinates::GeometryLedger::default();
    for series in series {
        ledger.add(series.geometry_cost()?)?;
    }
    Ok(ledger)
}

fn display_check(cancel: &std::sync::atomic::AtomicBool) -> Result<()> {
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        Err("Figure display preparation cancelled".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod cancellable_display_tests {
    use super::*;
    use std::cell::Cell;
    fn checkpoint(counter: &Cell<usize>, stop: usize) -> Result<()> {
        let value = counter.get() + 1;
        counter.set(value);
        if value == stop {
            Err("deterministic display cancellation".into())
        } else {
            Ok(())
        }
    }
    #[test]
    fn long_geometry_and_bounds_stop_inside_scan_and_retry_preserves_aliases() {
        for kind in [
            PlotKind::Line,
            PlotKind::Bar,
            PlotKind::Scatter,
            PlotKind::Stem,
            PlotKind::Stairs,
        ] {
            let count = if kind == PlotKind::Bar { 10000 } else { 65537 };
            let series = Series::new(
                (0..count)
                    .map(|i| {
                        [
                            (i as f64 - count as f64) - 1.,
                            (i as f64 - count as f64) - 2.,
                        ]
                    })
                    .collect(),
                kind,
            );
            let shared = series.points.clone();
            let counter = Cell::new(0);
            assert!(
                series
                    .display_points_axes_checked(
                        128,
                        [AxisTransform::default(); 2],
                        &|| checkpoint(&counter, 3)
                    )
                    .is_err()
            );
            assert_eq!(counter.get(), 3);
            let output = series
                .display_points_axes_cancellable(
                    128,
                    [AxisTransform::default(); 2],
                    &std::sync::atomic::AtomicBool::new(false),
                )
                .unwrap();
            assert!(!output.is_empty());
            assert!(shared.same_storage(&series.points));
            let axes = Axes {
                series: vec![series],
                xscale: AxisScale::Log,
                yscale: AxisScale::Log,
                ..Default::default()
            };
            counter.set(0);
            assert!(axes.bounds_checked(&|| checkpoint(&counter, 4)).is_err());
            assert_eq!(counter.get(), 4);
            let transforms = axes
                .axis_transforms_cancellable(&std::sync::atomic::AtomicBool::new(false))
                .unwrap();
            assert!(transforms.iter().all(|axis| axis.negative));
            let (x, y) = axes
                .bounds_cancellable(&std::sync::atomic::AtomicBool::new(false))
                .unwrap();
            assert!(x[0] < x[1] && y[0] < y[1] && x[1] < 0. && y[1] < 0.);
        }
    }
    #[test]
    fn preparation_preserves_full_bars_and_log_sign_with_gaps() {
        let points = vec![[-3., -4.], [-2., -5.], [-1., -2.]];
        let bars = Series::new(points.clone(), PlotKind::Bar);
        let result = bars
            .display_points_axes_cancellable(
                1,
                [AxisTransform::default(); 2],
                &std::sync::atomic::AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!(result, points);
        let mut axes = Axes {
            series: vec![Series::new(
                vec![[-4., -5.], [f64::NAN, 2.], [2., 3.]],
                PlotKind::Line,
            )],
            xscale: AxisScale::Log,
            yscale: AxisScale::Log,
            ..Default::default()
        };
        assert!(axes.axis_transforms().iter().all(|axis| !axis.negative));
        axes.xlim = Some([-10., -1.]);
        axes.ylim = Some([-10., -1.]);
        let transforms = axes
            .axis_transforms_cancellable(&std::sync::atomic::AtomicBool::new(false))
            .unwrap();
        assert!(transforms.iter().all(|axis| axis.negative));
        let points = axes.series[0]
            .display_points_axes_cancellable(
                100,
                transforms,
                &std::sync::atomic::AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!(points[0][0], -4_f64.log10());
        assert!(points[1].iter().all(|v| v.is_nan()));
        assert!(points[2].iter().all(|v| v.is_nan()));
    }
}

#[cfg(test)]
#[path = "plot/face_once_tests.rs"]
mod face_once_tests;

#[cfg(test)]
mod appearance_tests;
