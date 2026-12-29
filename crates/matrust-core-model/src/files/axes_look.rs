//! Parts of an axes that native figure files left out before: images, regions
//! (`images.roi`), the right y-axis, axis directions, aspect ratios, units and
//! the tags of the series. Small values travel in the JSON record, samples in
//! the binary payload behind the volumes.
//!
//! Not stored: values that belong to the engine (`UserData`, callbacks,
//! listeners) and lighting properties, which no renderer uses.
use super::{VolumeDataClass, limit_serde, take_native_f64, write_native_f64};
use crate::plot::{
    Axes, FigureUnits, ImageMapping, ImageObject, LabelStyle, LegacyKind, LegacyRoi, RoiObject,
    RoiShape, YyAxis,
};
use crate::{ObjectIdentity, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read as _, Write as _};
use std::sync::Arc;

/// Packed pixels one figure file may hold beside its other samples.
pub(super) const NATIVE_IMAGE_LIMIT: usize = 64_000_000;
/// One full-size truecolor image, or several smaller ones.
const NATIVE_SAMPLE_LIMIT: usize = 3 * crate::plot::MAX_IMAGE_PIXELS;

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Look {
    /// X, Y, Z direction 'reverse'.
    #[serde(skip_serializing_if = "is_default")]
    reversed: [bool; 3],
    #[serde(skip_serializing_if = "is_default")]
    perspective: bool,
    #[serde(skip_serializing_if = "is_default")]
    data_aspect: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "is_default")]
    data_aspect_manual: bool,
    #[serde(skip_serializing_if = "is_default")]
    box_aspect: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "is_default")]
    box_aspect_manual: bool,
    /// Points.
    #[serde(skip_serializing_if = "is_default")]
    font_size: Option<f64>,
    /// Title, x, y and z label.
    #[serde(skip_serializing_if = "is_default")]
    label_fonts: [Option<String>; 4],
    /// Charts on their own grid (pie, polar, heatmap) hide the numbers.
    #[serde(skip_serializing_if = "is_default")]
    ticks_hidden: bool,
    #[serde(skip_serializing_if = "is_default")]
    leaf_labels: Option<Vec<String>>,
    #[serde(skip_serializing_if = "is_default")]
    indexed_clim: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "is_default")]
    replace_children: bool,
    #[serde(skip_serializing_if = "is_default")]
    units: Option<Units>,
    #[serde(skip_serializing_if = "is_default")]
    right_axis: Option<RightAxis>,
    /// One entry per series, or none at all.
    #[serde(skip_serializing_if = "is_default")]
    series: Vec<SeriesLook>,
    #[serde(skip_serializing_if = "is_default")]
    images: Vec<Image>,
    #[serde(skip_serializing_if = "is_default")]
    regions: Vec<Region>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Units {
    units: FigureUnits,
    rect: [f64; 4],
    #[serde(default, skip_serializing_if = "is_default")]
    outer: bool,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RightAxis {
    active: bool,
    /// Series drawn on the right side.
    members: Vec<usize>,
    colors: [[f64; 3]; 2],
    explicit: [bool; 2],
    #[serde(default, with = "limit_serde")]
    limits: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "is_default")]
    limit_method: crate::plot::LimitMethod,
    #[serde(default, skip_serializing_if = "is_default")]
    label: String,
    #[serde(default, skip_serializing_if = "LabelStyle::is_default")]
    label_style: LabelStyle,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SeriesLook {
    #[serde(skip_serializing_if = "is_default")]
    tag: String,
    /// Empty stands for 'on'.
    #[serde(skip_serializing_if = "is_default")]
    handle_visibility: String,
    #[serde(skip_serializing_if = "is_default")]
    marker_indices: Option<Vec<usize>>,
}

/// Type that holds every sample of an image exactly.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Sample {
    U8,
    U16,
    I16,
    F32,
    F64,
}
impl Sample {
    fn bytes(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::F32 => 4,
            Self::F64 => 8,
        }
    }
    /// `value` after a trip through this type.
    fn rounded(self, value: f64) -> f64 {
        match self {
            Self::U8 => f64::from(value as u8),
            Self::U16 => f64::from(value as u16),
            Self::I16 => f64::from(value as i16),
            Self::F32 => f64::from(value as f32),
            Self::F64 => value,
        }
    }
    fn smallest(data: &[f64]) -> Self {
        [Self::U8, Self::U16, Self::I16, Self::F32]
            .into_iter()
            .find(|s| data.iter().all(|&v| s.rounded(v).to_bits() == v.to_bits()))
            .unwrap_or(Self::F64)
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Mapping {
    Direct { zero_based: bool },
    Scaled,
    TrueColor { full_scale: f64 },
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    rows: usize,
    cols: usize,
    data_class: VolumeDataClass,
    mapping: Mapping,
    #[serde(default, skip_serializing_if = "is_default")]
    direct_zero_based: bool,
    x: [f64; 2],
    y: [f64; 2],
    visible: bool,
    sample: Sample,
    /// Length of the zlib-packed samples in the payload.
    packed: usize,
}
impl Image {
    fn encode(image: &ImageObject, payload: &mut Vec<u8>) -> Result<Self> {
        let sample = Sample::smallest(&image.data);
        let start = payload.len();
        let mut packer =
            flate2::write::ZlibEncoder::new(&mut *payload, flate2::Compression::fast());
        let mut raw = Vec::with_capacity(8192 * sample.bytes());
        for values in image.data.chunks(8192) {
            raw.clear();
            for &v in values {
                match sample {
                    Sample::U8 => raw.push(v as u8),
                    Sample::U16 => raw.extend_from_slice(&(v as u16).to_le_bytes()),
                    Sample::I16 => raw.extend_from_slice(&(v as i16).to_le_bytes()),
                    Sample::F32 => raw.extend_from_slice(&(v as f32).to_le_bytes()),
                    Sample::F64 => raw.extend_from_slice(&v.to_le_bytes()),
                }
            }
            packer.write_all(&raw).map_err(|e| e.to_string())?;
        }
        packer.finish().map_err(|e| e.to_string())?;
        Ok(Self {
            rows: image.rows,
            cols: image.cols,
            data_class: VolumeDataClass::from_image_class(image.data_class),
            mapping: match image.mapping {
                ImageMapping::Direct { zero_based } => Mapping::Direct { zero_based },
                ImageMapping::Scaled => Mapping::Scaled,
                ImageMapping::TrueColor { full_scale } => Mapping::TrueColor { full_scale },
            },
            direct_zero_based: image.direct_zero_based,
            x: image.x,
            y: image.y,
            visible: image.visible,
            sample,
            packed: payload.len() - start,
        })
    }
    fn samples(&self) -> Option<usize> {
        let planes = if matches!(self.mapping, Mapping::TrueColor { .. }) {
            3
        } else {
            1
        };
        self.rows.checked_mul(self.cols)?.checked_mul(planes)
    }
    fn decode(self, payload: &mut &[u8]) -> Result<ImageObject> {
        let count = self.samples().ok_or("Image size overflow")?;
        let (packed, rest) = payload.split_at(self.packed);
        *payload = rest;
        let size = count
            .checked_mul(self.sample.bytes())
            .ok_or("Image size overflow")?;
        let mut raw = Vec::with_capacity(size);
        flate2::read::ZlibDecoder::new(packed)
            .take(size as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| "Damaged native image samples")?;
        if raw.len() != size {
            return Err("Native image samples do not match the image size".into());
        }
        let data: Arc<[f64]> = match self.sample {
            Sample::U8 => raw.iter().map(|&b| f64::from(b)).collect(),
            Sample::U16 => {
                let pairs = raw.as_chunks::<2>().0;
                pairs
                    .iter()
                    .map(|&b| f64::from(u16::from_le_bytes(b)))
                    .collect()
            }
            Sample::I16 => {
                let pairs = raw.as_chunks::<2>().0;
                pairs
                    .iter()
                    .map(|&b| f64::from(i16::from_le_bytes(b)))
                    .collect()
            }
            Sample::F32 => {
                let words = raw.as_chunks::<4>().0;
                words
                    .iter()
                    .map(|&b| f64::from(f32::from_le_bytes(b)))
                    .collect()
            }
            Sample::F64 => {
                let words = raw.as_chunks::<8>().0;
                words.iter().map(|&b| f64::from_le_bytes(b)).collect()
            }
        };
        let mapping = match self.mapping {
            Mapping::Direct { zero_based } => ImageMapping::Direct { zero_based },
            Mapping::Scaled => ImageMapping::Scaled,
            Mapping::TrueColor { full_scale } => {
                if !(full_scale.is_finite() && full_scale > 0.) {
                    return Err("Invalid native truecolor scale".into());
                }
                ImageMapping::TrueColor { full_scale }
            }
        };
        let mut image = ImageObject::new(self.rows, self.cols, data, mapping);
        image.data_class = self.data_class.to_image_class();
        image.direct_zero_based = self.direct_zero_based;
        image.x = self.x;
        image.y = self.y;
        image.visible = self.visible;
        Ok(image)
    }
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Region {
    shape: RoiShape,
    /// Values of `Position`, then waypoint flags, in the payload.
    values: usize,
    #[serde(default, skip_serializing_if = "is_default")]
    waypoints: usize,
    #[serde(default, skip_serializing_if = "is_default")]
    center: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "is_default")]
    radius: Option<f64>,
    #[serde(default, skip_serializing_if = "is_default")]
    semi_axes: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "is_default")]
    rotation: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    rotation3: [f64; 3],
    closed: bool,
    color: [f64; 3],
    face_alpha: f64,
    line_width: f64,
    marker_size: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    stripe_color: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "is_default")]
    selected_color: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "is_default")]
    selected: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    label: String,
    label_visible: String,
    label_text_color: [f64; 3],
    label_alpha: f64,
    visible: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    tag: String,
    handle_visibility: String,
    #[serde(default, skip_serializing_if = "is_default")]
    legacy: Option<Legacy>,
}

/// `imrect`, `imellipse`, ... without their callbacks.
#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    class: String,
    resizable: bool,
    fixed_aspect_ratio: bool,
    label_formatter: String,
    label_visible: bool,
    /// The text object of an `imdistline` in the same axes.
    label_text: Option<usize>,
}

impl Region {
    fn encode(roi: &RoiObject, axes: &Axes, payload: &mut Vec<u8>) -> Self {
        write_native_f64(payload, roi.position.iter());
        payload.extend_from_slice(&roi.waypoints);
        Self {
            shape: roi.shape,
            values: roi.position.len(),
            waypoints: roi.waypoints.len(),
            center: roi.center,
            radius: roi.radius,
            semi_axes: roi.semi_axes,
            rotation: roi.rotation,
            rotation3: roi.rotation3,
            closed: roi.closed,
            color: roi.color,
            face_alpha: roi.face_alpha,
            line_width: roi.line_width,
            marker_size: roi.marker_size,
            stripe_color: roi.stripe_color,
            selected_color: roi.selected_color,
            selected: roi.selected,
            label: roi.label.clone(),
            label_visible: roi.label_visible.clone(),
            label_text_color: roi.label_text_color,
            label_alpha: roi.label_alpha,
            visible: roi.visible,
            tag: roi.tag.clone(),
            handle_visibility: roi.handle_visibility.clone(),
            legacy: roi.legacy.as_ref().map(|legacy| Legacy {
                class: legacy.kind.class_name().into(),
                resizable: legacy.resizable,
                fixed_aspect_ratio: legacy.fixed_aspect_ratio,
                label_formatter: legacy.label_formatter.clone(),
                label_visible: legacy.label_visible,
                label_text: legacy.label_handle.as_ref().and_then(|id| {
                    let texts = &axes.extras.texts;
                    texts.iter().position(|text| text.identity.same_object(id))
                }),
            }),
        }
    }
    fn decode(self, axes: &Axes, payload: &mut &[u8]) -> Result<RoiObject> {
        let mut roi = RoiObject::new(self.shape);
        roi.position = take_native_f64(payload, self.values).collect();
        let (waypoints, rest) = payload.split_at(self.waypoints);
        roi.waypoints = waypoints.to_vec();
        *payload = rest;
        roi.center = self.center;
        roi.radius = self.radius;
        roi.semi_axes = self.semi_axes;
        roi.rotation = self.rotation;
        roi.rotation3 = self.rotation3;
        roi.closed = self.closed;
        roi.color = self.color;
        roi.face_alpha = self.face_alpha;
        roi.line_width = self.line_width;
        roi.marker_size = self.marker_size;
        roi.stripe_color = self.stripe_color;
        roi.selected_color = self.selected_color;
        roi.selected = self.selected;
        roi.label = self.label;
        roi.label_visible = self.label_visible;
        roi.label_text_color = self.label_text_color;
        roi.label_alpha = self.label_alpha;
        roi.visible = self.visible;
        roi.tag = self.tag;
        roi.handle_visibility = self.handle_visibility;
        roi.legacy = self
            .legacy
            .map(|stored| -> Result<LegacyRoi> {
                let kind = LegacyKind::from_name(&stored.class)
                    .filter(|kind| kind.shape() == self.shape)
                    .ok_or("Invalid native region class")?;
                let mut legacy = LegacyRoi::new(kind);
                legacy.resizable = stored.resizable;
                legacy.fixed_aspect_ratio = stored.fixed_aspect_ratio;
                legacy.label_formatter = stored.label_formatter;
                legacy.label_visible = stored.label_visible;
                legacy.label_handle = stored
                    .label_text
                    .map(|index| {
                        let text = axes.extras.texts.get(index);
                        text.map(|text| text.identity.clone())
                            .ok_or("Invalid native region label")
                    })
                    .transpose()?;
                Ok(legacy)
            })
            .transpose()?;
        Ok(roi)
    }
}

/// Payload lengths of one axes record.
#[derive(Clone, Copy, Default)]
pub(super) struct Extent {
    /// Packed pixels, counted against [`NATIVE_IMAGE_LIMIT`].
    pub images: usize,
    /// Unpacked image samples, counted against [`NATIVE_SAMPLE_LIMIT`].
    pub samples: usize,
    pub regions: usize,
}
impl Extent {
    /// Bytes in the payload.
    pub fn total(self) -> usize {
        self.images + self.regions
    }
    /// Also used on the sum over all axes of a figure.
    pub fn check(self) -> Result<()> {
        if self.images > NATIVE_IMAGE_LIMIT || self.samples > NATIVE_SAMPLE_LIMIT {
            return Err(format!(
                "The images of this figure are too large for one file \
                 (limit {} MB packed, {} million samples)",
                NATIVE_IMAGE_LIMIT / 1_000_000,
                NATIVE_SAMPLE_LIMIT / 1_000_000
            ));
        }
        Ok(())
    }
}

impl Look {
    pub fn is_default(&self) -> bool {
        is_default(self)
    }

    /// The record and its payload. `skip` names the image of a slice viewer,
    /// which is rebuilt from the volume.
    pub fn capture(axes: &Axes, skip: impl Fn(&ObjectIdentity) -> bool) -> Result<(Self, Vec<u8>)> {
        let extras = &axes.extras;
        let mut payload = Vec::new();
        let images = extras
            .images
            .iter()
            .filter(|image| !skip(&image.identity))
            .map(|image| Image::encode(image, &mut payload))
            .collect::<Result<Vec<_>>>()?;
        let regions = extras
            .rois
            .iter()
            .map(|roi| Region::encode(roi, axes, &mut payload))
            .collect();
        let series: Vec<_> = axes
            .series
            .iter()
            .map(|s| SeriesLook {
                tag: s.tag.clone(),
                handle_visibility: if s.handle_visibility == "on" {
                    String::new()
                } else {
                    s.handle_visibility.clone()
                },
                marker_indices: s.marker_indices.as_ref().map(|list| list.to_vec()),
            })
            .collect();
        let look = Self {
            reversed: [extras.x_reversed, extras.y_reversed, extras.z_reversed],
            perspective: extras.perspective,
            data_aspect: extras.data_aspect_ratio,
            data_aspect_manual: extras.data_aspect_ratio_manual,
            box_aspect: extras.plot_box_aspect_ratio,
            box_aspect_manual: extras.plot_box_aspect_ratio_manual,
            font_size: extras.font_size,
            label_fonts: extras.label_font_names.clone(),
            ticks_hidden: axes.ticks_hidden,
            leaf_labels: extras.leaf_ticks.as_ref().map(|labels| labels.to_vec()),
            indexed_clim: extras.indexed_clim,
            replace_children: extras.replace_children,
            units: axes.units.map(|u| Units {
                units: u.units,
                rect: u.rect,
                outer: u.outer,
            }),
            right_axis: extras.yy.as_ref().map(|yy| RightAxis {
                active: yy.active_right,
                members: (0..axes.series.len())
                    .filter(|&i| yy.is_right(&axes.series[i].identity))
                    .collect(),
                colors: [yy.left_color, yy.right_color],
                explicit: [yy.left_explicit, yy.right_explicit],
                limits: yy.right_ylim,
                limit_method: yy.right_limit_method,
                label: yy.right_label.clone(),
                label_style: yy.right_label_style,
            }),
            series: if series.iter().all(is_default) {
                Vec::new()
            } else {
                series
            },
            images,
            regions,
        };
        look.extent()?;
        Ok((look, payload))
    }

    /// Checks every count before anything is allocated.
    pub fn extent(&self) -> Result<Extent> {
        use crate::plot::{MAX_IMAGE_PIXELS, MAX_IMAGES, MAX_ROI_POINTS, MAX_ROIS};
        if self.images.len() > MAX_IMAGES || self.regions.len() > MAX_ROIS {
            return Err("Native image or region count exceeds the axes limit".into());
        }
        let mut pixels = 0usize;
        let mut extent = Extent::default();
        for image in &self.images {
            pixels = image
                .rows
                .checked_mul(image.cols)
                .and_then(|n| pixels.checked_add(n))
                .filter(|&n| n <= MAX_IMAGE_PIXELS)
                .ok_or("Native image pixels exceed the axes limit")?;
            extent.samples += image.samples().ok_or("Native image size overflow")?;
            extent.images = extent
                .images
                .checked_add(image.packed)
                .ok_or("Native image extent overflow")?;
        }
        for region in &self.regions {
            if region.values > MAX_ROI_POINTS * 6 || region.waypoints > MAX_ROI_POINTS {
                return Err("Native region exceeds its point limit".into());
            }
            extent.regions += region.values * 8 + region.waypoints;
        }
        extent.check()?;
        Ok(extent)
    }

    pub fn restore(self, axes: &mut Axes, mut payload: &[u8]) -> Result<()> {
        for image in self.images {
            axes.extras.images.push(image.decode(&mut payload)?);
        }
        for region in self.regions {
            let roi = region.decode(axes, &mut payload)?;
            axes.extras.rois.push(roi);
        }
        if !self.series.is_empty() && self.series.len() != axes.series.len() {
            return Err("Native series properties do not match the series".into());
        }
        for (series, look) in axes.series.iter_mut().zip(self.series) {
            series.tag = look.tag;
            if !look.handle_visibility.is_empty() {
                series.handle_visibility = look.handle_visibility;
            }
            if let Some(list) = look.marker_indices {
                // An index past the last sample marks nothing.
                if list.iter().any(|&i| i == 0 || i > crate::plot::MAX_POINTS) {
                    return Err("Invalid native marker index".into());
                }
                series.marker_indices = Some(list.into());
            }
        }
        if let Some(ratio) = self
            .data_aspect
            .iter()
            .chain(&self.box_aspect)
            .find(|r| !r.iter().all(|v| v.is_finite() && *v > 0.))
        {
            return Err(format!("Invalid native aspect ratio {ratio:?}"));
        }
        if self.font_size.is_some_and(|v| !(v.is_finite() && v > 0.)) {
            return Err("Invalid native axes font size".into());
        }
        axes.ticks_hidden = self.ticks_hidden;
        axes.units = self.units.map(|u| crate::plot::AxesUnits {
            units: u.units,
            rect: u.rect,
            outer: u.outer,
        });
        let right = self
            .right_axis
            .map(|stored| -> Result<YyAxis> {
                let mut yy = YyAxis::new(&stored.colors);
                yy.active_right = stored.active;
                yy.right = stored
                    .members
                    .iter()
                    .map(|&i| {
                        let series = axes
                            .series
                            .get(i)
                            .ok_or("Invalid native right-axis series")?;
                        Ok(series.identity.clone())
                    })
                    .collect::<Result<_>>()?;
                [yy.left_explicit, yy.right_explicit] = stored.explicit;
                yy.right_ylim = stored.limits;
                yy.right_limit_method = stored.limit_method;
                yy.right_label = stored.label;
                yy.right_label_style = stored.label_style;
                Ok(yy)
            })
            .transpose()?;
        let extras = &mut axes.extras;
        [extras.x_reversed, extras.y_reversed, extras.z_reversed] = self.reversed;
        extras.perspective = self.perspective;
        extras.data_aspect_ratio = self.data_aspect;
        extras.data_aspect_ratio_manual = self.data_aspect_manual;
        extras.plot_box_aspect_ratio = self.box_aspect;
        extras.plot_box_aspect_ratio_manual = self.box_aspect_manual;
        extras.font_size = self.font_size;
        extras.label_font_names = self.label_fonts;
        extras.leaf_ticks = self.leaf_labels.map(Arc::new);
        extras.indexed_clim = self.indexed_clim;
        extras.replace_children = self.replace_children;
        extras.yy = right;
        Ok(())
    }
}
