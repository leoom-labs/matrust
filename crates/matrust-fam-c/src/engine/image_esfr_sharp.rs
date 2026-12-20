//! measureSharpness and measureChromaticAberration on the slanted edges of an
//! esfrChart or on rectangles of an image. Behaviour: the public MathWorks
//! reference pages only; no vendor code is used.
//!
//! Numerical method: the edge spatial frequency response (e-SFR) of
//! ISO 12233:2017, Annex D, written from its open description (P. D. Burns,
//! "Slanted-edge MTF for digital camera and scanner analysis", Proc. IS&T PICS
//! 2000; Burns and Williams, "Camera resolution and distortion: advanced edge
//! fitting", Electronic Imaging 2018). The same steps are implemented
//! independently in NumPy in tool/refs/image/image_esfr_sharp.py:
//! 1. luminance Y = 0.213 R + 0.715 G + 0.072 B;
//! 2. per scan line (the pixels across the edge): first difference, Hamming
//!    window, centroid; two passes, the second window centred on the first fit;
//! 3. least-squares line through the centroids of the luminance (or intensity)
//!    plane = edge position per line, shared by all channels;
//! 4. a whole number of edge phase cycles; every pixel is shifted along the scan
//!    direction by the fitted edge position of its line and averaged into bins a
//!    quarter pixel wide (4x oversampled edge profile);
//! 5. three-point derivative, Hamming window centred on the line spread
//!    function, DFT modulus normalised to the zero-frequency value;
//! 6. division by the response of the three-point derivative, sin(w)/w, and
//!    frequencies scaled by 1/cos(edge angle) (sampling normal to the edge).
//!
//! Chromatic aberration: the R, G, B and Y edge profiles of step 4, normalised
//! with the mean of the first and last 5 % of the samples; the aberration is the
//! area between the largest and the smallest of the normalised R, G, B profiles
//! in pixels along the scan direction.
//!
//! All working arrays are bounded by the image; loops poll the cancel flag.
use super::image_basic as basic;
use super::image_color::{arity, bounded, nums, pairs, text};
use super::image_esfr::Chart;
use super::{Engine, Execution, Value};
use crate::table_array::{TableArray, TableParts};
use crate::{
    Array, CellArray, CharacterRow, LogicalMatrix, Matrix, Result, StringArray, TypedArray,
};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use std::sync::Arc;

const SHARPNESS: &str = "measureSharpness";
/// ISO 12233 luminance weights (the documented Y).
const WEIGHTS: [f64; 3] = [0.213, 0.715, 0.072];
/// Profile samples per pixel.
const BINS: usize = 4;
/// Smallest ROI side in pixels.
const MIN_SIDE: usize = 5;
/// Most rectangles of the (image, roiPositions) form.
const MAX_ROIS: usize = 4096;
const LOW_SLOPE: f64 = 3.5;
const HIGH_SLOPE: f64 = 15.;
const LOW_CONTRAST: f64 = 20.;
const SLOPE_COMMENT: &str = "Slope angle is outside the range of 3.5 to 15 degrees.";
const CONTRAST_COMMENT: &str = "Contrast within the ROI is less than 20%.";
const NO_EDGE_COMMENT: &str = "No edge was found in the ROI.";

pub fn handles(name: &str) -> bool {
    matches!(name, "measureSharpness" | "measureChromaticAberration")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let sharp = name == SHARPNESS;
    if count > if sharp { 2 } else { 1 } {
        return Err(format!("{name}: too many output arguments"));
    }
    arity(name, a, 1, usize::MAX)?;
    let request = Request::parse(e, name, a)?;
    request.preflight(e, name, sharp, count > 1)?;
    if sharp {
        sharpness(e, name, &request, count > 1)
    } else {
        chromatic(e, name, &request)
    }
}

// ----- arguments -----

/// Read-only view of the image elements (the image is never copied).
enum Pixels<'a> {
    Double(&'a [f64]),
    Typed(&'a TypedArray),
}
impl Pixels<'_> {
    #[inline]
    fn get(&self, i: usize) -> f64 {
        match self {
            Self::Double(d) => d[i],
            Self::Typed(t) => t.real(i),
        }
    }
}

enum Source<'a> {
    Chart(Arc<Chart>),
    Image {
        px: Pixels<'a>,
        rows: usize,
        colour: bool,
    },
}

/// One rectangle to measure.
struct Region {
    /// Reported ROI number (chart edge index or row of roiPositions).
    index: usize,
    /// Zero-based x, y, width, height in pixels.
    rect: [usize; 4],
    vertical: Option<bool>,
    /// roiPositions row as given (image form).
    position: [f64; 4],
}

struct Request<'a> {
    source: Source<'a>,
    /// (rows, columns) of the image.
    size: (usize, usize),
    regions: Vec<Region>,
    percents: Vec<usize>,
}

fn numeric(v: &Value) -> bool {
    matches!(
        v,
        Value::Matrix(_) | Value::Container(Array::Numeric(_) | Array::Typed(_))
    )
}

impl<'a> Request<'a> {
    fn parse(e: &Engine, name: &str, a: &'a [Value]) -> Result<Self> {
        let sharp = name == SHARPNESS;
        let chart = super::image_esfr::esfr_value(e, &a[0]);
        let options = if chart.is_some() {
            &a[1..]
        } else {
            a.get(2..).unwrap_or(&[])
        };
        let mut indices = None;
        let mut orientation = None;
        let mut percents = vec![50];
        for (key, v) in pairs(e, name, options)? {
            match key.as_str() {
                "percentresponse" if sharp => percents = percent_list(name, v)?,
                "roiindex" | "roiorientation" if chart.is_none() => {
                    return Err(format!(
                        "{name}: ROIIndex and ROIOrientation can be specified only with an esfrChart object"
                    ));
                }
                "roiindex" => indices = Some(index_list(name, v)?),
                "roiorientation" => {
                    orientation = match text(e, name, v)
                        .map_err(|_| orientation_error(name))?
                        .as_str()
                    {
                        "both" => None,
                        "vertical" => Some(true),
                        "horizontal" => Some(false),
                        _ => return Err(orientation_error(name)),
                    };
                }
                _ => return Err(format!("{name}: unsupported option '{key}'")),
            }
        }
        if let Some(chart) = chart {
            let size = chart.size();
            let mut regions = Vec::new();
            for (i, roi) in chart.edge_rois().iter().enumerate() {
                let vertical = Chart::edge_is_vertical(i);
                let wanted = indices.as_ref().is_none_or(|list| list.contains(&(i + 1)))
                    && orientation.is_none_or(|o| o == vertical);
                // An edge the chart style excludes has no ROI and no row.
                let Some(rect) = roi.filter(|_| wanted) else {
                    continue;
                };
                if rect[2] < MIN_SIDE || rect[3] < MIN_SIDE {
                    return Err(format!(
                        "{name}: slanted-edge ROI {} is smaller than {MIN_SIDE}-by-{MIN_SIDE} pixels; use a larger chart image",
                        i + 1
                    ));
                }
                regions.push(Region {
                    index: i + 1,
                    rect,
                    vertical: Some(vertical),
                    position: [f64::NAN; 4],
                });
            }
            return Ok(Self {
                source: Source::Chart(chart),
                size,
                regions,
                percents,
            });
        }
        if a.len() < 2 {
            return Err(format!(
                "{name}: expected an esfrChart object, or an image and an n-by-4 matrix of ROI positions"
            ));
        }
        let d = a[0].dims();
        let px = match &a[0] {
            Value::Matrix(m) | Value::Container(Array::Numeric(m)) => {
                Some(Pixels::Double(m.data()))
            }
            Value::Container(Array::Typed(t)) => Some(Pixels::Typed(t)),
            _ => None,
        };
        let colour = d.len() == 3 && d[2] == 3;
        let shape_ok = (d.len() == 2 || colour) && d[0] >= MIN_SIDE && d[1] >= MIN_SIDE;
        let Some(px) = px.filter(|_| shape_ok && (sharp || colour)) else {
            return Err(if sharp {
                format!(
                    "{name}: the image must be a real numeric m-by-n-by-3 RGB or m-by-n grayscale array of at least {MIN_SIDE}-by-{MIN_SIDE} pixels"
                )
            } else {
                format!(
                    "{name}: the image must be a real numeric m-by-n-by-3 RGB array of at least {MIN_SIDE}-by-{MIN_SIDE} pixels"
                )
            });
        };
        let (rows, cols) = (d[0], d[1]);
        let rd = a[1].dims();
        if !numeric(&a[1]) || rd.len() != 2 || rd[1] != 4 {
            return Err(format!(
                "{name}: roiPositions must be an n-by-4 numeric matrix of [X Y Width Height] rows"
            ));
        }
        let n = rd[0];
        if n > MAX_ROIS {
            return Err(format!("{name}: at most {MAX_ROIS} ROIs are supported"));
        }
        let p = nums(name, &a[1])?;
        let mut regions = Vec::with_capacity(n);
        for i in 0..n {
            let position = [p[i], p[i + n], p[i + 2 * n], p[i + 3 * n]];
            let [x, y, w, h] = position;
            if !position.iter().all(|v| v.is_finite()) || w <= 0. || h <= 0. {
                return Err(format!(
                    "{name}: row {} of roiPositions must be finite with positive Width and Height",
                    i + 1
                ));
            }
            // The rectangle covers the pixels whose centres lie inside it, as
            // imcrop reads [X Y Width Height] (Width + 1 columns for whole numbers).
            let span = |start: f64, extent: f64, limit: usize| -> Option<(usize, usize)> {
                let first = (start + 0.5).floor().max(1.);
                let last = (start + extent + 0.5).floor().min(limit as f64);
                (last - first + 1. >= MIN_SIDE as f64)
                    .then(|| (first as usize - 1, (last - first) as usize + 1))
            };
            let (Some((x0, width)), Some((y0, height))) = (span(x, w, cols), span(y, h, rows))
            else {
                return Err(format!(
                    "{name}: row {} of roiPositions covers fewer than {MIN_SIDE}-by-{MIN_SIDE} pixels of the image",
                    i + 1
                ));
            };
            regions.push(Region {
                index: i + 1,
                rect: [x0, y0, width, height],
                // Documented: a wide rectangle holds a horizontal edge, a tall one
                // a vertical edge; a square is decided from its pixels.
                vertical: (w != h).then_some(h > w),
                position,
            });
        }
        Ok(Self {
            source: Source::Image { px, rows, colour },
            size: (rows, cols),
            regions,
            percents,
        })
    }
}

fn orientation_error(name: &str) -> String {
    format!("{name}: ROIOrientation must be 'both', 'vertical' or 'horizontal'")
}
/// Whole numbers of a non-empty numeric vector inside [lo, hi].
fn whole_numbers(v: &Value, lo: f64, hi: f64) -> Option<Vec<usize>> {
    let d = v.dims();
    if !numeric(v) || d.len() != 2 || (d[0] != 1 && d[1] != 1) {
        return None;
    }
    let values = basic::numbers(v)?;
    (!values.is_empty()
        && values
            .iter()
            .all(|&x| x.fract() == 0. && (lo..=hi).contains(&x)))
    .then(|| values.iter().map(|&x| x as usize).collect())
}
fn index_list(name: &str, v: &Value) -> Result<Vec<usize>> {
    whole_numbers(v, 1., 60.)
        .ok_or_else(|| format!("{name}: ROIIndex must be a vector of integers between 1 and 60"))
}
fn percent_list(name: &str, v: &Value) -> Result<Vec<usize>> {
    let list = whole_numbers(v, 1., 100.).ok_or_else(|| {
        format!("{name}: PercentResponse must be an integer or a vector of integers in the range [1, 100]")
    })?;
    if (1..list.len()).any(|i| list[..i].contains(&list[i])) {
        return Err(format!("{name}: PercentResponse values must be unique"));
    }
    Ok(list)
}

// ----- pixels -----

/// The channels of one ROI as scan lines (row-major, `lines` by `npix`): R, G,
/// B, Y for colour or the intensity alone. A scan line crosses the edge.
struct Block {
    planes: Vec<Vec<f64>>,
    lines: usize,
    npix: usize,
    vertical: bool,
}
impl Block {
    /// Luminance, or the intensity of a grayscale image: the plane the edge is
    /// fitted on.
    fn fitted(&self) -> &[f64] {
        &self.planes[self.planes.len() - 1]
    }
}

impl Request<'_> {
    /// Bound the whole call before allocating pixel planes or planning an FFT.
    /// Counts are in f64-sized units; a complex FFT element takes two units.
    fn preflight(&self, e: &Engine, name: &str, sharp: bool, aggregate: bool) -> Result<()> {
        let channels = match &self.source {
            Source::Image { colour: false, .. } => 1usize,
            _ => 4,
        };
        let mut retained = 0usize;
        let mut peak_work = 0usize;
        let mut cached_plans = 0usize;
        let mut fft_lengths = Vec::new();
        for region in &self.regions {
            let [_, _, w, h] = region.rect;
            // Orientation follows the original rectangle even when clipping
            // reverses its aspect ratio. A square is decided from its pixels,
            // so allow either direction without reading/allocating the planes.
            let (npix, lines) = match region.vertical {
                Some(true) => (w, h),
                Some(false) => (h, w),
                None => (w.max(h), w.max(h)),
            };
            let samples = npix.saturating_mul(BINS);
            let pixels = w.saturating_mul(h);
            // Pixel planes plus luminance/transposition; the three vectors in
            // edge_fit; profile totals, hit counts (rounded up) and profile.
            let mut work = pixels
                .saturating_mul(if channels == 1 { 3 } else { 6 })
                .saturating_add(lines.saturating_mul(3))
                .saturating_add(samples.saturating_mul(if sharp { 4 } else { 3 }));
            let row = if sharp {
                // Curves/MTFs and their table copies; two further copies cover
                // the temporary means and aggregate tables when requested.
                let values = npix
                    .saturating_add(1)
                    .saturating_mul(channels + 1)
                    .saturating_add(self.percents.len().saturating_mul(2 * channels));
                let padded = samples.checked_next_power_of_two().unwrap_or(usize::MAX);
                // RustFFT 6.4.1 conservative envelope: mixed-radix twiddles and
                // subplans, Rader/Bluestein convolution (<4*len), SIMD padding,
                // and recipe/plan metadata. Reserve 32 complex elements per
                // padded sample for plans and 8 for execution/construction
                // scratch. Include every distinct length retained by the
                // call's planner, even if earlier ROI pixel planes are gone.
                // An undecided orientation can use either clipped side; count
                // both lengths so different square ROIs cannot hide new plans.
                let other = if region.vertical.is_none() {
                    w.min(h)
                } else {
                    npix
                };
                for length in [samples, other.saturating_mul(BINS)] {
                    if !fft_lengths.contains(&length) {
                        fft_lengths.push(length);
                        let padded = length.checked_next_power_of_two().unwrap_or(usize::MAX);
                        cached_plans = cached_plans
                            .saturating_add(padded.saturating_mul(64))
                            .saturating_add(512);
                    }
                }
                // The four real units per sample above cover profile + LSF +
                // complex input buffer; scratch is additional to those arrays.
                work = work.saturating_add(padded.saturating_mul(16));
                values.saturating_mul(if aggregate { 4 } else { 2 })
            } else {
                // Raw/normalised profiles, four channels each, and table copies.
                samples.saturating_mul(16)
            };
            // Table scalars, ROI positions, comments and container metadata.
            retained = retained.saturating_add(row).saturating_add(256);
            peak_work = peak_work.max(work);
        }
        let working = retained
            .saturating_add(peak_work)
            .saturating_add(cached_plans);
        let budget = super::limits::memory_bytes(&e.limits);
        if working.checked_mul(8).is_none_or(|bytes| bytes > budget) {
            return Err(format!(
                "{name}: workspace exceeds the {budget} byte memory budget"
            ));
        }
        e.preflight_elements(working)
    }

    fn block(&self, e: &Engine, name: &str, region: &Region) -> Result<Block> {
        let [x, y, w, h] = region.rect;
        // Working planes: the channels, the luminance and one scan-line copy.
        let working = match &self.source {
            Source::Image { colour: false, .. } => 3,
            _ => 6,
        };
        bounded(e, name, w * h, working)?;
        e.preflight_elements(working * w * h)?;
        // Column-major planes of the rectangle.
        let mut planes: Vec<Vec<f64>> = match &self.source {
            Source::Chart(chart) => chart.roi_pixels(e, &region.rect)?.into(),
            Source::Image { px, rows, colour } => {
                let plane = rows * self.size.1;
                let mut out = Vec::with_capacity(3);
                for channel in 0..if *colour { 3 } else { 1 } {
                    let mut values = Vec::with_capacity(w * h);
                    for col in x..x + w {
                        basic::poll_column(e, col, h)?;
                        let base = channel * plane + col * rows + y;
                        values.extend((base..base + h).map(|i| px.get(i)));
                    }
                    out.push(values);
                }
                out
            }
        };
        if planes.len() == 3 {
            let luminance = (0..w * h)
                .map(|i| {
                    WEIGHTS[0] * planes[0][i]
                        + WEIGHTS[1] * planes[1][i]
                        + WEIGHTS[2] * planes[2][i]
                })
                .collect();
            planes.push(luminance);
        }
        let vertical = match region.vertical {
            Some(v) => v,
            // Square rectangle: the edge is across the direction that changes most.
            None => {
                let p = &planes[planes.len() - 1];
                let (mut across, mut down) = (0., 0.);
                for col in 0..w {
                    basic::poll_column(e, col, h)?;
                    for row in 0..h {
                        let v = p[col * h + row];
                        if col + 1 < w {
                            across += (p[(col + 1) * h + row] - v).abs();
                        }
                        if row + 1 < h {
                            down += (p[col * h + row + 1] - v).abs();
                        }
                    }
                }
                across >= down
            }
        };
        if vertical {
            // Scan lines are the rows.
            for plane in &mut planes {
                e.check_cancel()?;
                let mut lines = Vec::with_capacity(w * h);
                for row in 0..h {
                    lines.extend((0..w).map(|col| plane[col * h + row]));
                }
                *plane = lines;
            }
        }
        // Horizontal edge: the scan lines are the columns, as stored.
        let (lines, npix) = if vertical { (h, w) } else { (w, h) };
        Ok(Block {
            planes,
            lines,
            npix,
            vertical,
        })
    }
    /// One-based (x, y) of the centre of the pixels a region covers.
    fn centre(region: &Region) -> [f64; 2] {
        let [x, y, w, h] = region.rect;
        [
            (x + 1) as f64 + (w - 1) as f64 / 2.,
            (y + 1) as f64 + (h - 1) as f64 / 2.,
        ]
    }
}

// ----- slanted-edge analysis -----

/// Hamming window `width` samples wide centred on `centre`; its end value
/// beyond the half width.
#[inline]
fn hamming(width: f64, centre: f64, x: f64) -> f64 {
    let t = (x - centre) / width;
    if t.abs() <= 0.5 {
        0.54 + 0.46 * (2. * std::f64::consts::PI * t).cos()
    } else {
        0.08
    }
}

/// Edge position per scan line as (slope, offset): offset + slope * line, in
/// pixels with pixel j at j. None when the lines have no common edge.
fn edge_fit(e: &Engine, a: &[f64], lines: usize, npix: usize) -> Result<Option<(f64, f64)>> {
    let mut centre = vec![(npix - 1) as f64 / 2.; lines];
    let mut position = vec![f64::NAN; lines];
    let mut weight = vec![0.; lines];
    let mut fit = None;
    for _pass in 0..2 {
        let mut total = 0.;
        for (i, row) in a.chunks_exact(npix).enumerate() {
            basic::poll_column(e, i, npix)?;
            let (mut sum, mut moment) = (0., 0.);
            for (j, pair) in row.windows(2).enumerate() {
                // The difference of pixels j and j + 1 sits at j + 0.5.
                let x = j as f64 + 0.5;
                let wd = hamming(npix as f64, centre[i], x) * (pair[1] - pair[0]);
                sum += wd;
                moment += wd * x;
            }
            weight[i] = sum;
            position[i] = moment / sum;
            total += sum;
        }
        // A NaN or zero total has no polarity.
        if total == 0. || total.is_nan() {
            return Ok(None);
        }
        let polarity = total.signum();
        let used = |i: usize| {
            weight[i] * polarity > 0. && position[i] >= 0. && position[i] <= (npix - 1) as f64
        };
        let (mut n, mut mean_line, mut mean_position) = (0., 0., 0.);
        for i in (0..lines).filter(|&i| used(i)) {
            n += 1.;
            mean_line += i as f64;
            mean_position += position[i];
        }
        if n < 2. {
            return Ok(None);
        }
        mean_line /= n;
        mean_position /= n;
        let (mut sxx, mut sxy) = (0., 0.);
        for i in (0..lines).filter(|&i| used(i)) {
            let d = i as f64 - mean_line;
            sxx += d * d;
            sxy += d * (position[i] - mean_position);
        }
        let slope = sxy / sxx;
        let offset = mean_position - slope * mean_line;
        if !(slope.is_finite() && offset.is_finite()) {
            return Ok(None);
        }
        fit = Some((slope, offset));
        for (i, c) in centre.iter_mut().enumerate() {
            *c = offset + slope * i as f64;
        }
    }
    Ok(fit)
}

/// Central block of lines covering a whole number of edge phase cycles:
/// (first line, count).
fn used_lines(lines: usize, slope: f64) -> (usize, usize) {
    let cycles = (lines as f64 * slope.abs()).floor();
    let count = if cycles >= 1. {
        // Saturating conversion; a steep fit keeps every line.
        ((cycles / slope.abs() + 0.5).floor() as usize).clamp(1, lines)
    } else {
        lines
    };
    ((lines - count) / 2, count)
}

/// Oversampled profile along the scan direction (BINS samples per pixel) and
/// the edge position in profile samples. All NaN when no pixel lands in it.
fn edge_profile(
    e: &Engine,
    a: &[f64],
    lines: usize,
    npix: usize,
    (slope, offset): (f64, f64),
) -> Result<(Vec<f64>, f64)> {
    let (start, count) = used_lines(lines, slope);
    let mid = start as f64 + (count - 1) as f64 / 2.;
    let nn = BINS * npix;
    let mut total = vec![0.; nn];
    let mut hits = vec![0u32; nn];
    for i in start..start + count {
        basic::poll_column(e, i, npix)?;
        let shift = slope * (i as f64 - mid);
        for (j, &value) in a[i * npix..(i + 1) * npix].iter().enumerate() {
            let bin = (BINS as f64 * (j as f64 - shift) + 0.5).floor();
            if bin >= 0. && bin < nn as f64 {
                total[bin as usize] += value;
                hits[bin as usize] += 1;
            }
        }
    }
    let centre = BINS as f64 * (offset + slope * mid);
    let Some(first) = hits.iter().position(|&h| h > 0) else {
        return Ok((vec![f64::NAN; nn], centre));
    };
    let mut profile = vec![0.; nn];
    // Empty bins: linear between the filled neighbours, constant at the ends.
    let mut left = first;
    let mut k = 0;
    while k < nn {
        if hits[k] > 0 {
            profile[k] = total[k] / f64::from(hits[k]);
            left = k;
            k += 1;
            continue;
        }
        let right = (k..nn).find(|&r| hits[r] > 0);
        let end = right.unwrap_or(nn);
        let y0 = total[left] / f64::from(hits[left]);
        for (m, value) in profile.iter_mut().enumerate().take(end).skip(k) {
            *value = match right {
                Some(r) if m > left => {
                    let y1 = total[r] / f64::from(hits[r]);
                    (y1 - y0) / (r - left) as f64 * (m - left) as f64 + y0
                }
                // Before the first filled bin.
                Some(r) => total[r] / f64::from(hits[r]),
                None => y0,
            };
        }
        k = end;
    }
    Ok((profile, centre))
}

/// Frequencies in cycles per pixel and the SFR of one edge profile (npix + 1
/// samples from zero to the sampling frequency).
fn response(
    planner: &mut FftPlanner<f64>,
    profile: &[f64],
    centre: f64,
    slope: f64,
) -> (Vec<f64>, Vec<f64>) {
    let nn = profile.len();
    let npix = nn / BINS;
    let mut lsf = vec![0.; nn];
    for (value, around) in lsf[1..nn - 1].iter_mut().zip(profile.windows(3)) {
        *value = (around[2] - around[0]) / 2.;
    }
    lsf[0] = lsf[1];
    lsf[nn - 1] = lsf[nn - 2];
    // This channel's own edge (colour planes can be shifted): centroid of the
    // line spread function under a window on the fitted edge.
    let (mut sum, mut moment) = (0., 0.);
    for (k, &v) in lsf.iter().enumerate() {
        let wv = hamming(nn as f64, centre, k as f64) * v;
        sum += wv;
        moment += wv * k as f64;
    }
    let own = Some(moment / sum)
        .filter(|c| c.is_finite() && *c >= 0. && *c <= (nn - 1) as f64)
        .unwrap_or(centre);
    let mut buffer: Vec<Complex<f64>> = lsf
        .iter()
        .enumerate()
        .map(|(k, &v)| Complex::new(hamming(nn as f64, own, k as f64) * v, 0.))
        .collect();
    planner.plan_fft_forward(nn).process(&mut buffer);
    let scale = (1. + slope * slope).sqrt();
    let f = (0..=npix).map(|k| k as f64 / npix as f64 * scale).collect();
    let dc = buffer[0].norm();
    if !dc.is_finite() || dc == 0. {
        return (f, vec![f64::NAN; npix + 1]);
    }
    let sfr = (0..=npix)
        .map(|k| {
            let value = buffer[k].norm() / dc;
            if k == 0 {
                return value;
            }
            // Response of the three-point derivative relative to an ideal one.
            let omega = 2. * std::f64::consts::PI * k as f64 / nn as f64;
            value * (omega / omega.sin()).min(10.)
        })
        .collect();
    (f, sfr)
}

/// Frequency at which the SFR falls to `percent` of its initial value or, with
/// `peak`, of its largest value (searched from that maximum on).
fn mtf(f: &[f64], sfr: &[f64], percent: usize, peak: bool) -> f64 {
    if sfr.iter().any(|v| !v.is_finite()) {
        return f64::NAN;
    }
    let mut start = 0;
    if peak {
        for (k, &v) in sfr.iter().enumerate() {
            if v > sfr[start] {
                start = k;
            }
        }
    }
    let target = sfr[start] * percent as f64 / 100.;
    let Some(k) = (start..sfr.len()).find(|&k| sfr[k] <= target) else {
        return f64::NAN;
    };
    if k == start {
        return f[k];
    }
    f[k - 1] + (sfr[k - 1] - target) / (sfr[k - 1] - sfr[k]) * (f[k] - f[k - 1])
}

/// Means of the first and last 5 % of the profile samples.
fn tails(profile: &[f64]) -> (f64, f64) {
    let n = ((profile.len() + 10) / 20).max(1);
    let mean = |s: &[f64]| s.iter().sum::<f64>() / s.len() as f64;
    (mean(&profile[..n]), mean(&profile[profile.len() - n..]))
}

// ----- tables -----

fn matrix(rows: usize, cols: usize, data: Vec<f64>) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_vec(rows, cols, data)?))
}
fn cell(e: &Engine, slots: Vec<Arc<Array>>) -> Result<Array> {
    Ok(Array::Cell(CellArray::from_shared(
        slots.len(),
        1,
        slots,
        &e.cancel,
    )?))
}
fn table(names: Vec<String>, columns: Vec<Array>, height: usize) -> Result<Array> {
    Ok(Array::Table(TableArray::new(TableParts::new(
        names, columns, height,
    ))?))
}
/// Rows as the columns of a row-count-by-N matrix.
fn by_rows<const N: usize>(rows: &[[f64; N]]) -> Vec<f64> {
    (0..N)
        .flat_map(|k| rows.iter().map(move |r| r[k]))
        .collect()
}
/// Table of one column per channel after an optional leading column.
fn channel_table(
    lead: Option<(&str, &[f64])>,
    prefix: &str,
    channels: &[Vec<f64>],
) -> Result<Array> {
    let suffixes: &[&str] = if channels.len() == 1 {
        &["I"]
    } else {
        &["R", "G", "B", "Y"]
    };
    let height = channels[0].len();
    let mut names = Vec::with_capacity(channels.len() + 1);
    let mut columns = Vec::with_capacity(channels.len() + 1);
    if let Some((name, values)) = lead {
        names.push(name.to_owned());
        columns.push(matrix(height, 1, values.to_vec())?);
    }
    for (suffix, values) in suffixes.iter().zip(channels) {
        names.push(format!("{prefix}_{suffix}"));
        columns.push(matrix(height, 1, values.clone())?);
    }
    table(names, columns, height)
}

// ----- measureSharpness -----

struct Sharp {
    index: usize,
    vertical: bool,
    angle: f64,
    comment: Option<String>,
    f: Vec<f64>,
    /// One SFR per channel.
    sfr: Vec<Vec<f64>>,
    /// Per PercentResponse value: every channel from the initial value, then
    /// every channel from the peak.
    mtf: Vec<Vec<f64>>,
    position: [f64; 4],
}

fn measure_edge(
    e: &Engine,
    planner: &mut FftPlanner<f64>,
    block: &Block,
    region: &Region,
    percents: &[usize],
) -> Result<Sharp> {
    let channels = block.planes.len();
    let (lines, npix) = (block.lines, block.npix);
    let mut result = Sharp {
        index: region.index,
        vertical: block.vertical,
        angle: f64::NAN,
        comment: Some(NO_EDGE_COMMENT.into()),
        f: (0..=npix).map(|k| k as f64 / npix as f64).collect(),
        sfr: vec![vec![f64::NAN; npix + 1]; channels],
        mtf: vec![vec![f64::NAN; 2 * channels]; percents.len()],
        position: region.position,
    };
    let Some(fit) = edge_fit(e, block.fitted(), lines, npix)? else {
        return Ok(result);
    };
    let mut contrast = 0.;
    for (channel, plane) in block.planes.iter().enumerate() {
        e.check_cancel()?;
        let (profile, centre) = edge_profile(e, plane, lines, npix, fit)?;
        if channel == 0 {
            // Documented: the contrast of the red channel (or the intensity).
            let (front, tail) = tails(&profile);
            if front + tail > 0. {
                contrast = 100. * (tail - front).abs() / (tail + front);
            }
        }
        let (f, sfr) = response(planner, &profile, centre, fit.0);
        result.f = f;
        result.sfr[channel] = sfr;
    }
    for (values, &percent) in result.mtf.iter_mut().zip(percents) {
        for (channel, sfr) in result.sfr.iter().enumerate() {
            values[channel] = mtf(&result.f, sfr, percent, false);
            values[channels + channel] = mtf(&result.f, sfr, percent, true);
        }
    }
    result.angle = fit.0.abs().atan().to_degrees();
    let slope_ok = (LOW_SLOPE..=HIGH_SLOPE).contains(&result.angle);
    // A NaN contrast (NaN pixels) is unreliable as well.
    let contrast_ok = contrast >= LOW_CONTRAST;
    result.comment = match (slope_ok, contrast_ok) {
        (true, true) => None,
        (false, true) => Some(SLOPE_COMMENT.into()),
        (true, false) => Some(CONTRAST_COMMENT.into()),
        (false, false) => Some(format!("{SLOPE_COMMENT} {CONTRAST_COMMENT}")),
    };
    Ok(result)
}

/// Linear interpolation of (x, y) at `at`, clamped to the end values; x rises.
fn interpolate(x: &[f64], y: &[f64], at: f64) -> f64 {
    let last = x.len() - 1;
    if at <= x[0] {
        return y[0];
    }
    if at >= x[last] {
        return y[last];
    }
    let j = x.partition_point(|&v| v <= at) - 1;
    (y[j + 1] - y[j]) / (x[j + 1] - x[j]) * (at - x[j]) + y[j]
}
/// Mean of the values that are not NaN (NaN when there is none).
fn nan_mean(values: impl Iterator<Item = f64>) -> f64 {
    let (mut sum, mut n) = (0., 0.);
    for v in values.filter(|v| !v.is_nan()) {
        sum += v;
        n += 1.;
    }
    if n > 0. { sum / n } else { f64::NAN }
}
/// Mean SFR of one orientation: on the common frequency vector when every ROI
/// has the same one, else on the coarsest grid up to the lowest top frequency.
fn average(e: &Engine, group: &[&Sharp]) -> Result<(Vec<f64>, Vec<Vec<f64>>)> {
    let channels = group[0].sfr.len();
    let same = group.iter().all(|g| g.f == group[0].f);
    let f: Vec<f64> = if same {
        group[0].f.clone()
    } else {
        let n = group.iter().map(|g| g.f.len()).min().unwrap_or(1) - 1;
        let top = group
            .iter()
            .map(|g| g.f[g.f.len() - 1])
            .fold(f64::INFINITY, f64::min);
        (0..=n).map(|k| k as f64 / n as f64 * top).collect()
    };
    let mut mean = Vec::with_capacity(channels);
    for channel in 0..channels {
        let mut column = Vec::with_capacity(f.len());
        for (k, &at) in f.iter().enumerate() {
            basic::poll(e, k)?;
            column.push(nan_mean(group.iter().map(|g| {
                if same {
                    g.sfr[channel][k]
                } else {
                    interpolate(&g.f, &g.sfr[channel], at)
                }
            })));
        }
        mean.push(column);
    }
    Ok((f, mean))
}

fn sharpness(e: &Engine, name: &str, request: &Request, aggregate: bool) -> Result<Vec<Value>> {
    let mut planner = FftPlanner::new();
    let mut rows = Vec::with_capacity(request.regions.len());
    let mut stored = 0usize;
    for region in &request.regions {
        e.check_cancel()?;
        let block = request.block(e, name, region)?;
        // Every curve is kept for the tables: bound what the call retains.
        stored = stored.saturating_add((block.npix + 1) * (block.planes.len() + 1) * 2);
        bounded(e, name, stored, 1)?;
        rows.push(measure_edge(
            e,
            &mut planner,
            &block,
            region,
            &request.percents,
        )?);
    }
    let n = rows.len();
    let image_form = matches!(request.source, Source::Image { .. });
    let channels = match &request.source {
        Source::Image { colour: false, .. } => 1,
        _ => 4,
    };
    let mtf_names: Vec<String> = request
        .percents
        .iter()
        .flat_map(|p| [format!("MTF{p}"), format!("MTF{p}P")])
        .collect();
    let mut names: Vec<String> = ["ROI", "slopeAngle", "confidenceFlag", "SFR", "comment"]
        .map(String::from)
        .to_vec();
    names.extend(mtf_names.iter().cloned());
    let mut curves = Vec::with_capacity(n);
    let mut comments = Vec::with_capacity(n);
    for row in &rows {
        e.check_cancel()?;
        curves.push(Arc::new(channel_table(
            Some(("F", &row.f)),
            "SFR",
            &row.sfr,
        )?));
        comments.push(Arc::new(match &row.comment {
            Some(text) => Array::Character(CharacterRow::from_text(text, &e.cancel)?),
            None => matrix(0, 0, Vec::new())?,
        }));
    }
    let mut columns = vec![
        matrix(n, 1, rows.iter().map(|r| r.index as f64).collect())?,
        matrix(n, 1, rows.iter().map(|r| r.angle).collect())?,
        Array::Logical(LogicalMatrix::from_column_vec(
            n,
            1,
            rows.iter().map(|r| u8::from(r.comment.is_none())).collect(),
            &e.cancel,
        )?),
        cell(e, curves)?,
        cell(e, comments)?,
    ];
    for p in 0..request.percents.len() {
        for part in 0..2 {
            let mut data = Vec::with_capacity(n * channels);
            for channel in 0..channels {
                data.extend(rows.iter().map(|r| r.mtf[p][part * channels + channel]));
            }
            columns.push(matrix(n, channels, data)?);
        }
    }
    if image_form {
        names.push("ROIPositions".into());
        let positions: Vec<[f64; 4]> = rows.iter().map(|r| r.position).collect();
        columns.push(matrix(n, 4, by_rows(&positions))?);
    }
    let mut out = vec![Value::Container(table(names, columns, n)?)];
    if !aggregate {
        return Ok(out);
    }
    let mut labels = Vec::new();
    let mut curves = Vec::new();
    let mut means: Vec<Vec<f64>> = Vec::new();
    for (label, vertical) in [("vertical", true), ("horizontal", false)] {
        let group: Vec<&Sharp> = rows.iter().filter(|r| r.vertical == vertical).collect();
        if group.is_empty() {
            continue;
        }
        let (f, mean) = average(e, &group)?;
        labels.push(Some(Arc::<str>::from(label)));
        curves.push(Arc::new(channel_table(Some(("F", &f)), "SFR", &mean)?));
        means.push(
            (0..2 * request.percents.len() * channels)
                .map(|k| {
                    let (p, slot) = (k / (2 * channels), k % (2 * channels));
                    nan_mean(group.iter().map(|g| g.mtf[p][slot]))
                })
                .collect(),
        );
    }
    let groups = labels.len();
    let mut names = vec!["Orientation".to_owned(), "SFR".to_owned()];
    names.extend(mtf_names);
    let mut columns = vec![
        Array::Str(StringArray::new(groups, 1, labels)?),
        cell(e, curves)?,
    ];
    for part in 0..2 * request.percents.len() {
        let mut data = Vec::with_capacity(groups * channels);
        for channel in 0..channels {
            data.extend(means.iter().map(|m| m[part * channels + channel]));
        }
        columns.push(matrix(groups, channels, data)?);
    }
    out.push(Value::Container(table(names, columns, groups)?));
    Ok(out)
}

// ----- measureChromaticAberration -----

fn chromatic(e: &Engine, name: &str, request: &Request) -> Result<Vec<Value>> {
    let n = request.regions.len();
    let image_centre = [
        (request.size.1 + 1) as f64 / 2.,
        (request.size.0 + 1) as f64 / 2.,
    ];
    let mut numbers = Vec::with_capacity(n);
    let mut profiles = Vec::with_capacity(n);
    let mut normalized = Vec::with_capacity(n);
    let mut stored = 0usize;
    for region in &request.regions {
        e.check_cancel()?;
        let block = request.block(e, name, region)?;
        let samples = BINS * block.npix;
        stored = stored.saturating_add(samples * 16);
        bounded(e, name, stored, 1)?;
        let fit = edge_fit(e, block.fitted(), block.lines, block.npix)?;
        let mut raw = Vec::with_capacity(4);
        let mut unit = Vec::with_capacity(4);
        for plane in &block.planes {
            e.check_cancel()?;
            let profile = match fit {
                Some(fit) => edge_profile(e, plane, block.lines, block.npix, fit)?.0,
                // No edge: nothing to align the scan lines on.
                None => vec![f64::NAN; samples],
            };
            // Documented: normalised with 5 % of the front and tail of the data.
            let (front, tail) = tails(&profile);
            unit.push(
                profile
                    .iter()
                    .map(|v| (v - front) / (tail - front))
                    .collect::<Vec<f64>>(),
            );
            raw.push(profile);
        }
        // Area between the largest and smallest normalised R, G, B profile, in
        // pixels along the scan direction.
        let area = (0..samples)
            .map(|k| {
                let (r, g, b) = (unit[0][k], unit[1][k], unit[2][k]);
                // max/min would skip a NaN; keep it.
                if r.is_nan() || g.is_nan() || b.is_nan() {
                    f64::NAN
                } else {
                    r.max(g).max(b) - r.min(g).min(b)
                }
            })
            .sum::<f64>()
            / BINS as f64;
        let centre = Request::centre(region);
        let distance = (centre[0] - image_centre[0]).hypot(centre[1] - image_centre[1]);
        numbers.push([region.index as f64, area, 100. * area / distance]);
        profiles.push(Arc::new(channel_table(None, "edgeProfile", &raw)?));
        normalized.push(Arc::new(channel_table(
            None,
            "normalizedEdgeProfile",
            &unit,
        )?));
    }
    let mut names: Vec<String> = [
        "ROI",
        "aberration",
        "percentAberration",
        "edgeProfile",
        "normalizedEdgeProfile",
    ]
    .map(String::from)
    .to_vec();
    let mut columns = vec![
        matrix(n, 1, numbers.iter().map(|r| r[0]).collect())?,
        matrix(n, 1, numbers.iter().map(|r| r[1]).collect())?,
        matrix(n, 1, numbers.iter().map(|r| r[2]).collect())?,
        cell(e, profiles)?,
        cell(e, normalized)?,
    ];
    if matches!(request.source, Source::Image { .. }) {
        names.push("ROIPositions".into());
        let positions: Vec<[f64; 4]> = request.regions.iter().map(|r| r.position).collect();
        columns.push(matrix(n, 4, by_rows(&positions))?);
    }
    Ok(vec![Value::Container(table(names, columns, n)?)])
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_esfr_sharp` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_esfr_sharp, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_esfr_sharp::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_esfr_sharp::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
