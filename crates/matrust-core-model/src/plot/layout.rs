use super::{Axes, Figure};
use crate::Result;
use serde::{Deserialize, Serialize};

/// Grid rectangle, with rows numbered from the top. Fractions are normalized
/// so equivalent spans from different grids identify the same axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    pub top: u8,
    pub bottom: u8,
    pub rows: u8,
    pub left: u8,
    pub right: u8,
    pub columns: u8,
    /// Exact IEEE bits of normalized MATLAB [left, bottom, width, height].
    /// Custom positions describe the plot box; grid positions describe panels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<[u64; 4]>,
    /// Distinguishes coincident axes internally; never changes their geometry.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub instance: u8,
}
fn is_zero(value: &u8) -> bool {
    *value == 0
}
impl PartialOrd for Position {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Position {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let raw = |p: &Self| {
            (
                p.top, p.bottom, p.rows, p.left, p.right, p.columns, p.custom, p.instance,
            )
        };
        let valid_denominator = |p: &Self| p.rows != 0 && p.columns != 0;
        if !valid_denominator(self) || !valid_denominator(other) {
            return valid_denominator(self)
                .cmp(&valid_denominator(other))
                .then_with(|| raw(self).cmp(&raw(other)));
        }
        if self.custom.is_some() || other.custom.is_some() {
            let a = self.rectangle();
            let b = other.rectangle();
            return [1, 0, 3, 2]
                .into_iter()
                .map(|i| a[i].total_cmp(&b[i]))
                .find(|c| !c.is_eq())
                .unwrap_or_else(|| raw(self).cmp(&raw(other)));
        }
        let fraction = |a: u8, b: u8, c: u8, d: u8| {
            (u16::from(a) * u16::from(d)).cmp(&(u16::from(c) * u16::from(b)))
        };
        fraction(self.top, self.rows, other.top, other.rows)
            .then_with(|| fraction(self.left, self.columns, other.left, other.columns))
            .then_with(|| fraction(self.bottom, self.rows, other.bottom, other.rows))
            .then_with(|| fraction(self.right, self.columns, other.right, other.columns))
            .then_with(|| raw(self).cmp(&raw(other)))
    }
}
impl Default for Position {
    fn default() -> Self {
        Self {
            top: 0,
            bottom: 1,
            rows: 1,
            left: 0,
            right: 1,
            columns: 1,
            custom: None,
            instance: 0,
        }
    }
}
impl Position {
    pub fn from_normalized(values: [f64; 4]) -> Result<Self> {
        let result = Self {
            custom: Some(values.map(|v| if v == 0. { 0 } else { v.to_bits() })),
            ..Self::default()
        };
        result.validate()?;
        Ok(result)
    }
    pub fn normalized_plot_box(self) -> Option<[f64; 4]> {
        self.custom.map(|v| v.map(f64::from_bits))
    }
    pub fn from_grid(rows: usize, columns: usize, indices: &[usize]) -> Result<Self> {
        if !(1..=16).contains(&rows)
            || !(1..=16).contains(&columns)
            || indices.is_empty()
            || indices.len() > 256
            || indices.iter().any(|&p| p == 0 || p > rows * columns)
        {
            return Err(
                "subplot requires 1..16 rows/columns and valid one-based grid positions".into(),
            );
        }
        let top = indices.iter().map(|p| (p - 1) / columns).min().unwrap();
        let bottom = indices.iter().map(|p| (p - 1) / columns + 1).max().unwrap();
        let left = indices.iter().map(|p| (p - 1) % columns).min().unwrap();
        let right = indices.iter().map(|p| (p - 1) % columns + 1).max().unwrap();
        let mut p = Self {
            top: top as u8,
            bottom: bottom as u8,
            rows: rows as u8,
            left: left as u8,
            right: right as u8,
            columns: columns as u8,
            custom: None,
            instance: 0,
        };
        p.normalize();
        Ok(p)
    }
    fn normalize(&mut self) {
        fn gcd(mut a: u8, mut b: u8) -> u8 {
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        }
        let r = gcd(gcd(self.top, self.bottom), self.rows);
        let c = gcd(gcd(self.left, self.right), self.columns);
        self.top /= r;
        self.bottom /= r;
        self.rows /= r;
        self.left /= c;
        self.right /= c;
        self.columns /= c;
    }
    pub fn validate(&self) -> Result<()> {
        if self.instance >= 16 {
            return Err("Invalid axes position discriminator".into());
        }
        if let Some([left, bottom, width, height]) = self.normalized_plot_box() {
            let grid = Self {
                custom: None,
                instance: 0,
                ..*self
            };
            if grid != Self::default()
                || ![left, bottom, width, height].iter().all(|x| x.is_finite())
                || width < 1. / 256.
                || height < 1. / 256.
                || self
                    .custom
                    .unwrap()
                    .iter()
                    .any(|&v| v == (-0.0_f64).to_bits())
            {
                return Err(
                    "Custom axes position must have finite coordinates and width/height at least 1/256"
                        .into(),
                );
            }
            return Ok(());
        }
        if self.rows == 0
            || self.rows > 16
            || self.columns == 0
            || self.columns > 16
            || self.top >= self.bottom
            || self.bottom > self.rows
            || self.left >= self.right
            || self.right > self.columns
        {
            return Err("Invalid subplot position".into());
        }
        let mut normalized = *self;
        normalized.normalize();
        if normalized != *self {
            return Err("Subplot position is not normalized".into());
        }
        Ok(())
    }
    /// Left, top, right, bottom in normalized figure coordinates.
    pub fn rectangle(self) -> [f64; 4] {
        if let Some([l, b, w, h]) = self.normalized_plot_box() {
            return [l, 1. - b - h, l + w, 1. - b];
        }
        [
            self.left as f64 / self.columns as f64,
            self.top as f64 / self.rows as f64,
            self.right as f64 / self.columns as f64,
            self.bottom as f64 / self.rows as f64,
        ]
    }
    pub fn overlaps(self, other: Self) -> bool {
        let [l, t, r, b] = self.rectangle();
        let [ol, ot, or, ob] = other.rectangle();
        l < or && ol < r && t < ob && ot < b
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TileSpacing {
    #[default]
    Loose,
    Compact,
    Tight,
    None,
}
impl TileSpacing {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loose => "loose",
            Self::Compact => "compact",
            Self::Tight => "tight",
            Self::None => "none",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "loose" => Ok(Self::Loose),
            "compact" => Ok(Self::Compact),
            "tight" => Ok(Self::Tight),
            "none" => Ok(Self::None),
            _ => Err("TileSpacing must be loose, compact, tight or none".into()),
        }
    }
    pub fn svg_margins(self) -> [f64; 4] {
        match self {
            Self::Loose => [70., 60., 40., 70.],
            Self::Compact => [36., 32., 20., 36.],
            Self::Tight => [16., 14., 8., 16.],
            Self::None => [0., 0., 0., 0.],
        }
    }
    pub fn desktop_inset(self) -> f32 {
        match self {
            Self::Loose => 4.,
            Self::Compact => 2.,
            Self::Tight => 1.,
            Self::None => 0.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TilePadding {
    #[default]
    Loose,
    Compact,
    Tight,
}
impl TilePadding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loose => "loose",
            Self::Compact => "compact",
            Self::Tight => "tight",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "loose" => Ok(Self::Loose),
            "compact" => Ok(Self::Compact),
            "tight" => Ok(Self::Tight),
            _ => Err("Padding must be loose, compact or tight".into()),
        }
    }
    pub fn svg_margins(self) -> [f64; 4] {
        match self {
            Self::Loose => [70., 60., 40., 70.],
            Self::Compact => [44., 38., 24., 44.],
            Self::Tight => [24., 20., 12., 24.],
        }
    }
    pub fn desktop_inset(self) -> f32 {
        match self {
            Self::Loose => 4.,
            Self::Compact => 2.,
            Self::Tight => 0.,
        }
    }
}

#[derive(Clone, Debug)]
pub struct AxisLink {
    pub axes: Vec<crate::ObjectIdentity>,
    pub x: bool,
    pub y: bool,
}
impl AxisLink {
    pub fn same_link(&self, other: &Self) -> bool {
        self.x == other.x
            && self.y == other.y
            && self.axes.len() == other.axes.len()
            && self
                .axes
                .iter()
                .zip(&other.axes)
                .all(|(a, b)| a.same_object(b))
    }
}

#[derive(Clone, Debug)]
pub struct Panel {
    pub position: Position,
    pub axes: Axes,
}
#[derive(Clone, Debug)]
pub struct Layout {
    pub active: Position,
    pub others: Vec<Panel>,
    pub tiled: Option<super::TileGrid>,
    pub title: String,
    pub title_style: super::LabelStyle,
    pub subtitle: super::Subtitle,
    pub xlabel: String,
    pub ylabel: String,
    pub label_styles: [super::LabelStyle; 2],
    pub text_interpreters: [super::text_markup::Interpreter; 3],
    pub text_lines: [Option<super::text_markup::TextSource>; 3],
    pub text_colors: [Option<[f64; 3]>; 3],
    pub text_font_names: [Option<String>; 3],
    pub tile_spacing: TileSpacing,
    pub padding: TilePadding,
    pub identity: crate::ObjectIdentity,
    pub title_identity: crate::ObjectIdentity,
    pub subtitle_identity: crate::ObjectIdentity,
    pub xlabel_identity: crate::ObjectIdentity,
    pub ylabel_identity: crate::ObjectIdentity,
    pub linked_axes: Vec<AxisLink>,
}
impl Layout {
    pub fn plain(active: Position) -> Self {
        Self {
            active,
            others: Vec::new(),
            tiled: None,
            title: String::new(),
            title_style: Default::default(),
            subtitle: Default::default(),
            xlabel: String::new(),
            ylabel: String::new(),
            label_styles: Default::default(),
            text_interpreters: Default::default(),
            text_lines: Default::default(),
            text_colors: [None; 3],
            text_font_names: Default::default(),
            tile_spacing: TileSpacing::default(),
            padding: TilePadding::default(),
            identity: crate::ObjectIdentity::default(),
            title_identity: crate::ObjectIdentity::default(),
            subtitle_identity: crate::ObjectIdentity::default(),
            xlabel_identity: crate::ObjectIdentity::default(),
            ylabel_identity: crate::ObjectIdentity::default(),
            linked_axes: Vec::new(),
        }
    }
    /// Margins `[left, top, right, bottom]` in tile-local SVG units when
    /// `TileSpacing` or `Padding` differs from the `loose` default.
    pub fn tiled_svg_margins(&self, position: Position) -> Option<[f64; 4]> {
        let grid = self.tiled?;
        if position.custom.is_some()
            || (self.tile_spacing == TileSpacing::Loose && self.padding == TilePadding::Loose)
        {
            return None;
        }
        let outer = self.padding.svg_margins();
        let inner = self.tile_spacing.svg_margins();
        Some([
            if position.left == 0 {
                outer[0]
            } else {
                inner[0]
            },
            if position.top == 0 {
                outer[1]
            } else {
                inner[1]
            },
            if usize::from(position.right) == grid.columns {
                outer[2]
            } else {
                inner[2]
            },
            if usize::from(position.bottom) == grid.rows {
                outer[3]
            } else {
                inner[3]
            },
        ])
    }
    /// Per-edge desktop insets `[left, top, right, bottom]` in points for a tiled cell.
    pub fn tiled_desktop_insets(&self, position: Position) -> [f32; 4] {
        let Some(grid) = self.tiled else {
            return [4.; 4];
        };
        if position.custom.is_some() {
            return [4.; 4];
        }
        let outer = self.padding.desktop_inset();
        let inner = self.tile_spacing.desktop_inset();
        [
            if position.left == 0 { outer } else { inner },
            if position.top == 0 { outer } else { inner },
            if usize::from(position.right) == grid.columns {
                outer
            } else {
                inner
            },
            if usize::from(position.bottom) == grid.rows {
                outer
            } else {
                inner
            },
        ]
    }
    pub fn validate(&self) -> Result<()> {
        self.title_style.validate()?;
        for style in self.label_styles {
            style.validate()?;
        }
        self.subtitle.validate()?;
        for rgb in self.text_colors.into_iter().flatten() {
            super::AxesColors::validate_rgb(rgb)?;
        }
        if self.title.len() > 4096 || self.xlabel.len() > 4096 || self.ylabel.len() > 4096 {
            return Err("Shared figure label exceeds 4096 bytes".into());
        }
        if let Some(grid) = self.tiled {
            grid.validate()?;
            if grid.pending_first && !self.others.is_empty() {
                return Err("Empty tiled layout contains inactive axes".into());
            }
            for position in
                std::iter::once(self.active).chain(self.others.iter().map(|p| p.position))
            {
                grid.cell(position)?;
            }
        }
        if self.others.len() >= 16 {
            return Err("At most 16 subplot axes per figure".into());
        }
        self.active.validate()?;
        for (i, p) in self.others.iter().enumerate() {
            p.position.validate()?;
            if p.position == self.active
                || self.others[..i].iter().any(|q| q.position == p.position)
            {
                return Err("Duplicate axes selection key".into());
            }
        }
        Ok(())
    }
}
impl Figure {
    /// Canonical vector-layout boxes, useful for bounded property previews and
    /// export preflight. Does not inspect samples or mutate requested state.
    pub fn resolved_axes_positions(&self) -> Result<Vec<(Position, [f64; 4])>> {
        let canvas = super::LegendRect::new([0., 0., 1., 1.]);
        Ok(self
            .resolved_axes_geometry()?
            .into_iter()
            .map(|(p, g)| (p, g.data.normalized(canvas)))
            .collect())
    }
    /// Canonical geometry in normalized top-down canvas coordinates. Placement
    /// is metadata-only; `best` remains an inside paint-time decision.
    pub fn resolved_axes_geometry(&self) -> Result<Vec<(Position, super::LegendGeometry)>> {
        let scale = self.all_axes().fold(1_f64, |s, (p, _)| {
            let [l, t, r, b] = p.rectangle();
            s.min(r - l).min(b - t)
        });
        // Same canvas as `initial_axes_placement`: the figure's pixel size,
        // less the 36 px band of a shared layout title (960 x 560 default).
        let [cw, height] = self.axes_parent_pixels();
        let height = (height
            - if self.layout.as_ref().is_some_and(|l| !l.title.is_empty()) {
                36.
            } else {
                0.
            })
        .max(1.);
        let canvas = super::LegendRect::new([0., 0., cw, height]);
        self.all_axes()
            .map(|(p, axes)| {
                let [l, t, r, b] = p.rectangle();
                if p.custom.is_some() {
                    let geometry = axes.export_legend_geometry(
                        cw,
                        height,
                        Some([cw * l, height * t, cw * r, height * b]),
                        Some(canvas),
                    )?;
                    let convert = |r: super::LegendRect| {
                        super::LegendRect::from_normalized(
                            r.normalized(canvas),
                            super::LegendRect::new([0., 0., 1., 1.]),
                        )
                    };
                    Ok((
                        p,
                        super::LegendGeometry {
                            data: convert(geometry.data),
                            legend: geometry.legend.map(convert),
                            outer: convert(geometry.outer),
                        },
                    ))
                } else {
                    let width = cw * (r - l) / scale;
                    let h = height * (b - t) / scale;
                    let geometry = axes.export_legend_geometry(width, h, None, None)?;
                    let convert = |rect: super::LegendRect| {
                        let [x, y, w, height] =
                            rect.normalized(super::LegendRect::new([0., 0., width, h]));
                        super::LegendRect::from_normalized(
                            [
                                l + x * (r - l),
                                1. - b + y * (b - t),
                                w * (r - l),
                                height * (b - t),
                            ],
                            super::LegendRect::new([0., 0., 1., 1.]),
                        )
                    };
                    Ok((
                        p,
                        super::LegendGeometry {
                            data: convert(geometry.data),
                            legend: geometry.legend.map(convert),
                            outer: convert(geometry.outer),
                        },
                    ))
                }
            })
            .collect()
    }

    /// Initialize only the active custom axes. Every candidate allocation is
    /// computed from the original requests, so legend addition order cannot
    /// move a neighbor or progressively reduce its available rectangle.
    pub fn prepare_legend_layout(&mut self) -> Result<()> {
        if !self.axes.legend_location.is_outside()
            || self.axes.placement.is_some()
            || self.active_position().custom.is_none()
        {
            return Ok(());
        }
        self.axes.placement = Some(self.initial_axes_placement()?);
        Ok(())
    }
    pub fn initial_axes_placement(&self) -> Result<super::AxesPlacement> {
        if let Some(placement) = self.axes.placement {
            return Ok(placement);
        }
        if self.empty_layout() {
            return Err("Create an axes before changing its placement".into());
        }
        // The allocation canvas is the figure's pixel size (axes_parent_pixels
        // is [position[2], position[3]]); a shared layout title keeps its
        // 36 px band off the plot area. The default figure is 960 x 560, so
        // default-sized figures keep the previous fixed-canvas geometry.
        let [width, height] = self.axes_parent_pixels();
        let height = (height
            - if self.layout.as_ref().is_some_and(|l| !l.title.is_empty()) {
                36.
            } else {
                0.
            })
        .max(1.);
        let canvas = super::LegendRect::new([0., 0., width, height]);
        let original = self.normalized_axes_positions();
        let panels: Vec<_> = self.all_axes().collect();
        let requests: Vec<_> = panels
            .iter()
            .map(|(position, axes)| {
                axes.placement.map_or_else(
                    || original.iter().find(|(p, _)| p == position).unwrap().1,
                    |p| p.requested_inner,
                )
            })
            .collect();
        let boxes: Vec<_> = requests
            .iter()
            .map(|&p| super::LegendRect::from_normalized(p, canvas))
            .collect();
        let margins = [70., 60., 40., 70.];
        let overlaps = boxes
            .iter()
            .enumerate()
            .any(|(i, a)| boxes[..i].iter().any(|b| a.overlaps(*b)));
        let outer = if overlaps {
            super::outer_allocations(&boxes[..1], canvas, margins)?
        } else {
            super::outer_allocations(&boxes, canvas, margins)?
        };
        // all_axes() always starts with the active axes.
        let placement = super::AxesPlacement {
            requested_inner: requests[0],
            requested_outer: outer[0].normalized(canvas),
            constraint: super::PositionConstraint::OuterPosition,
            imported_solved: false,
        };
        placement.validate()?;
        Ok(placement)
    }

    /// Explicit metadata edit. No derived box is used as a selection key.
    pub fn set_axes_placement(&mut self, mut placement: super::AxesPlacement) -> Result<()> {
        placement.imported_solved = false;
        placement.validate()?;
        let mut candidate = self.clone();
        let current = candidate.normalized_axes_positions()[0].1;
        if placement.requested_inner != current || candidate.active_position().custom.is_none() {
            candidate.reposition_axes_geometry(placement.requested_inner)?;
        }
        candidate.axes.placement = Some(placement);
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }

    /// Parent size in pixels for axes `Units` conversion. Axes are always
    /// figure children here (uipanel parents are not modelled).
    pub fn axes_parent_pixels(&self) -> [f64; 2] {
        [self.position[2], self.position[3]]
    }
    /// Normalized rectangle of the active axes' absolute-units request for the
    /// current parent size.
    pub fn apply_axes_units(&mut self) -> Result<()> {
        let Some(units) = self.axes.units else {
            return Ok(());
        };
        let values = units
            .units
            .rect_to_parent_normalized(units.rect, self.axes_parent_pixels());
        let mut placement = self.initial_axes_placement()?;
        if units.outer {
            placement.requested_outer = values;
            placement.constraint = super::PositionConstraint::OuterPosition;
        } else {
            placement.requested_inner = values;
            placement.constraint = super::PositionConstraint::InnerPosition;
        }
        self.set_axes_placement(placement)?;
        self.axes.units = Some(units);
        Ok(())
    }
    /// After a parent resize, axes in absolute units keep their size and offset;
    /// normalized axes scale. All validation precedes mutation.
    pub fn refresh_unit_axes(&mut self) -> Result<()> {
        if !self.all_axes().any(|(_, a)| a.units.is_some()) {
            return Ok(());
        }
        let mut candidate = self.clone();
        let original = candidate.axes.identity.clone();
        let targets: Vec<_> = candidate
            .all_axes()
            .filter(|(_, a)| a.units.is_some())
            .map(|(_, a)| a.identity.clone())
            .collect();
        for id in &targets {
            candidate.activate_axes_identity(id)?;
            candidate.apply_axes_units()?;
        }
        candidate.activate_axes_identity(&original)?;
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }
    fn activate_axes_identity(&mut self, id: &crate::ObjectIdentity) -> Result<()> {
        if self.axes.identity.same_object(id) {
            return Ok(());
        }
        let layout = self.layout.as_mut().ok_or("Axes is no longer live")?;
        let index = layout
            .others
            .iter()
            .position(|p| p.axes.identity.same_object(id))
            .ok_or("Axes is no longer live")?;
        std::mem::swap(&mut self.axes, &mut layout.others[index].axes);
        std::mem::swap(&mut layout.active, &mut layout.others[index].position);
        layout.others.sort_by_key(|p| p.position);
        Ok(())
    }

    /// Data boxes in [left, bottom, width, height] coordinates, relative to the
    /// canvas below a shared title. Matches the default vector-export geometry.
    /// This inspects bounded axes metadata, never sample values.
    pub fn normalized_axes_positions(&self) -> Vec<(Position, [f64; 4])> {
        let scale = self.all_axes().fold(1_f64, |s, (p, _)| {
            let [l, t, r, b] = p.rectangle();
            s.min(r - l).min(b - t)
        });
        let height = if self.layout.as_ref().is_some_and(|l| !l.title.is_empty()) {
            524.
        } else {
            560.
        };
        self.all_axes()
            .map(|(p, _)| {
                let values = p.normalized_plot_box().unwrap_or_else(|| {
                    let [l, t, r, b] = p.rectangle();
                    [
                        l + 70. * scale / 960.,
                        1. - b + 70. * scale / height,
                        r - l - 110. * scale / 960.,
                        b - t - 130. * scale / height,
                    ]
                });
                (p, values)
            })
            .collect()
    }
    /// Move/resize the active axes without replacing any other axes. Grid
    /// positions become equivalent custom data boxes and detach from tile flow.
    /// All validation precedes mutation; sample buffers remain shared.
    pub fn reposition_axes(&mut self, values: [f64; 4]) -> Result<()> {
        let mut candidate = self.clone();
        candidate.reposition_axes_geometry(values)?;
        let parent = candidate.axes_parent_pixels();
        if let Some(units) = &mut candidate.axes.units {
            units.rect = units.units.rect_from_parent_normalized(values, parent);
            units.outer = false;
        }
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }
    // Compose paired inner/outer edits without validating a transient half of
    // the transaction. Public callers validate the complete candidate before
    // committing it; sample storage remains shared throughout.
    fn reposition_axes_geometry(&mut self, values: [f64; 4]) -> Result<()> {
        if self.empty_layout() {
            return Err("Create an axes before editing its position".into());
        }
        let mut active = Position::from_normalized(values)?;
        let positions = self.normalized_axes_positions();
        let mut layout = self.layout.clone().unwrap_or_else(|| Layout::plain(active));
        layout.tiled = None;
        for panel in &mut layout.others {
            let (_, values) = positions
                .iter()
                .find(|(p, _)| *p == panel.position)
                .unwrap();
            let instance = panel.position.instance;
            panel.position = Position {
                instance,
                ..Position::from_normalized(*values)?
            };
        }
        // Keep every selection key unique even when Position values coincide.
        // At most 16 axes exist, so one of these bounded discriminators is free.
        active.instance = (0..16)
            .find(|&instance| {
                !layout
                    .others
                    .iter()
                    .any(|p| p.position == Position { instance, ..active })
            })
            .ok_or("No free axes position key")?;
        layout.active = active;
        layout.others.sort_by_key(|p| p.position);
        layout.validate()?;
        self.layout = Some(layout);
        if let Some(placement) = &mut self.axes.placement {
            placement.requested_inner = values;
            placement.constraint = super::PositionConstraint::InnerPosition;
            placement.imported_solved = false;
        }
        Ok(())
    }
    pub fn active_position(&self) -> Position {
        self.layout
            .as_ref()
            .map_or(Position::default(), |l| l.active)
    }
    /// Active axes first, followed by the stored inactive axes; no sample copies.
    pub fn all_axes(&self) -> impl Iterator<Item = (Position, &Axes)> {
        std::iter::once((self.active_position(), &self.axes))
            .take(usize::from(!self.empty_layout()))
            .chain(
                self.layout
                    .iter()
                    .flat_map(|l| l.others.iter())
                    .map(|p| (p.position, &p.axes)),
            )
    }
    /// Axes positions in 'Children' / findobj order: newest first (Figure
    /// Properties page, "front-to-back order"). Desktop apps address axes
    /// in generated scripts by this index.
    pub fn axes_children_order(&self) -> Vec<Position> {
        let mut axes: Vec<_> = self
            .all_axes()
            .map(|(p, a)| (a.identity.creation_order(), p))
            .collect();
        axes.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
        axes.into_iter().map(|(_, p)| p).collect()
    }
    pub fn all_axes_mut(&mut self) -> impl Iterator<Item = &mut Axes> {
        let count = usize::from(!self.empty_layout());
        std::iter::once(&mut self.axes).take(count).chain(
            self.layout
                .iter_mut()
                .flat_map(|l| l.others.iter_mut())
                .map(|p| &mut p.axes),
        )
    }
    pub fn move_axes_to_subplot(&mut self, source: Position, slot: Position) -> Result<()> {
        if !self.all_axes().any(|(position, _)| position == source) {
            return Err("Subplot axes is no longer live".into());
        }
        if self.active_position() != source {
            self.select_subplot(source, false)?;
        }
        if source != slot {
            let layout = self.layout.get_or_insert_with(|| Layout::plain(slot));
            layout.active = slot;
            layout.tiled = None;
            layout.others.retain(|panel| !panel.position.overlaps(slot));
            self.axes.placement = None;
            self.prune_linked_axes();
        }
        Ok(())
    }

    pub fn select_subplot(&mut self, position: Position, replace: bool) -> Result<()> {
        position.validate()?;
        self.validate()?;
        let empty = self.empty_layout();
        let palette_cycle = self
            .appearance
            .and_then(|a| a.series_palette)
            .map(super::PaletteCycle::new);
        let fresh_axes = || Axes {
            palette_cycle,
            ..Axes::default()
        };
        if let Some(layout) = &mut self.layout {
            if !empty
                && (layout.active == position
                    || (position.instance == 0
                        && (Position {
                            instance: 0,
                            ..layout.active
                        }) == position))
            {
                if replace {
                    self.axes = fresh_axes();
                    self.prune_linked_axes();
                }
                return Ok(());
            }
            if let Some(index) = layout
                .others
                .iter()
                .position(|p| p.position == position)
                .or_else(|| {
                    (position.instance == 0)
                        .then(|| {
                            layout.others.iter().position(|p| {
                                (Position {
                                    instance: 0,
                                    ..p.position
                                }) == position
                            })
                        })
                        .flatten()
                })
            {
                // Existing axes need only an ownership swap. Preserve sample buffers,
                // label allocations, layout metadata and the inactive vector capacity.
                std::mem::swap(&mut self.axes, &mut layout.others[index].axes);
                std::mem::swap(&mut layout.active, &mut layout.others[index].position);
                if replace {
                    self.axes = fresh_axes();
                }
                layout.others.sort_by_key(|p| p.position);
                if replace {
                    self.prune_linked_axes();
                }
                return Ok(());
            }
            let retained = layout
                .others
                .iter()
                .filter(|p| !p.position.overlaps(position))
                .count()
                + usize::from(!empty && !layout.active.overlaps(position));
            if retained >= 16 {
                return Err("At most 16 subplot axes per figure".into());
            }
        }
        let previous = std::mem::replace(&mut self.axes, fresh_axes());
        let mut next_layout = self
            .layout
            .as_ref()
            .map(|l| Layout {
                active: position,
                others: Vec::new(),
                tiled: None,
                ..l.clone()
            })
            .unwrap_or_else(|| Layout::plain(position));
        let mut panels = if let Some(mut layout) = self.layout.take() {
            if !empty {
                layout.others.push(Panel {
                    position: layout.active,
                    axes: previous,
                });
            }
            layout.others
        } else {
            if position == Position::default() && !replace {
                self.axes = previous;
            }
            Vec::new()
        };
        if !replace && let Some(index) = panels.iter().position(|p| p.position == position) {
            self.axes = panels.remove(index).axes;
        }
        panels.retain(|p| !p.position.overlaps(position));
        panels.sort_by_key(|p| p.position);
        next_layout.others = panels;
        self.layout = Some(next_layout);
        self.prune_linked_axes();
        Ok(())
    }

    pub fn prune_linked_axes(&mut self) {
        let live: Vec<crate::ObjectIdentity> =
            self.all_axes().map(|(_, a)| a.identity.clone()).collect();
        if let Some(layout) = &mut self.layout {
            for link in &mut layout.linked_axes {
                link.axes
                    .retain(|id| live.iter().any(|live_id| live_id.same_object(id)));
            }
            layout
                .linked_axes
                .retain(|link| link.axes.len() >= 2 && (link.x || link.y));
        }
    }

    pub fn set_linked_axes(&mut self, axes_ids: &[crate::ObjectIdentity], x: bool, y: bool) {
        self.prune_linked_axes();
        let mut limits: Option<([f64; 2], [f64; 2])> = None;
        for (_, axes) in self
            .all_axes()
            .filter(|(_, a)| axes_ids.iter().any(|id| id.same_object(&a.identity)))
        {
            let (xb, yb) = axes.bounds();
            let (xb, yb) = (axes.xlim.unwrap_or(xb), axes.ylim.unwrap_or(yb));
            limits = Some(match limits {
                None => (xb, yb),
                Some((a, b)) => (
                    [a[0].min(xb[0]), a[1].max(xb[1])],
                    [b[0].min(yb[0]), b[1].max(yb[1])],
                ),
            });
        }
        let Some(layout) = &mut self.layout else {
            return;
        };
        // Remove only the dimensions being relinked; 'off' removes both.
        let (remove_x, remove_y) = if !x && !y { (true, true) } else { (x, y) };
        let mut remaining = Vec::new();
        for link in layout.linked_axes.drain(..) {
            for (dimension, remove) in [(true, remove_x), (false, remove_y)] {
                if (dimension && !link.x) || (!dimension && !link.y) {
                    continue;
                }
                let mut ids = link.axes.clone();
                if remove {
                    ids.retain(|id| !axes_ids.iter().any(|target| target.same_object(id)));
                }
                if ids.len() >= 2 {
                    remaining.push(AxisLink {
                        axes: ids,
                        x: dimension,
                        y: !dimension,
                    });
                }
            }
        }
        layout.linked_axes = remaining;
        if (!x && !y) || axes_ids.len() < 2 {
            return;
        }
        let mut unique = Vec::with_capacity(axes_ids.len());
        for id in axes_ids {
            if !unique
                .iter()
                .any(|u: &crate::ObjectIdentity| u.same_object(id))
            {
                unique.push(id.clone());
            }
        }
        if unique.len() >= 2 {
            layout.linked_axes.push(AxisLink {
                axes: unique.clone(),
                x,
                y,
            });
            if let Some((xb, yb)) = limits {
                let apply = |a: &mut Axes| {
                    if unique.iter().any(|id| id.same_object(&a.identity)) {
                        if x {
                            a.xlim = Some(xb);
                        }
                        if y {
                            a.ylim = Some(yb);
                        }
                    }
                };
                apply(&mut self.axes);
                if let Some(layout) = &mut self.layout {
                    for panel in &mut layout.others {
                        apply(&mut panel.axes);
                    }
                }
            }
        }
    }

    /// The "Reset view" button of a figure window: the axes `id` and every axes
    /// linked with it in x or y show all their data again, in both directions.
    pub fn reset_view(&mut self, id: &crate::ObjectIdentity) {
        let mut group = vec![id.clone()];
        for link in self.layout.iter().flat_map(|l| &l.linked_axes) {
            if link.axes.iter().any(|a| a.same_object(id)) {
                for axes in &link.axes {
                    if !group.iter().any(|g| g.same_object(axes)) {
                        group.push(axes.clone());
                    }
                }
            }
        }
        for axes in &group {
            self.reset_axes_view(axes, true, true);
        }
    }

    /// "Reset view" of one axes: automatic limits again. The axes linked with it
    /// follow, and the whole group shares the range that holds all its data.
    pub fn reset_axes_view(&mut self, id: &crate::ObjectIdentity, x: bool, y: bool) {
        self.prune_linked_axes();
        for (axis, wanted) in [x, y].into_iter().enumerate() {
            if !wanted {
                continue;
            }
            let mut group = vec![id.clone()];
            for link in self.layout.iter().flat_map(|l| &l.linked_axes) {
                if [link.x, link.y][axis] && link.axes.iter().any(|a| a.same_object(id)) {
                    group.extend(link.axes.iter().cloned());
                }
            }
            let linked = group.len() > 1;
            let mut range: Option<[f64; 2]> = None;
            let members = |axes: &Axes| group.iter().any(|g| g.same_object(&axes.identity));
            for axes in self.all_axes_mut().filter(|a| members(a)) {
                *[&mut axes.xlim, &mut axes.ylim][axis] = None;
                // An axes without data has no range of its own.
                if linked && !(axes.series.is_empty() && axes.extras.images.is_empty()) {
                    let (x, y) = axes.bounds();
                    let own = [x, y][axis];
                    range = Some(range.map_or(own, |r| [r[0].min(own[0]), r[1].max(own[1])]));
                }
            }
            if range.is_some() {
                for axes in self.all_axes_mut().filter(|a| members(a)) {
                    *[&mut axes.xlim, &mut axes.ylim][axis] = range;
                }
            }
        }
        if x && y {
            for axes in self.all_axes_mut().filter(|a| a.identity.same_object(id)) {
                axes.zlim = None;
            }
        }
    }

    pub fn sync_linked_axes(
        &mut self,
        source_id: &crate::ObjectIdentity,
        sync_x: bool,
        sync_y: bool,
    ) {
        if !sync_x && !sync_y {
            return;
        }
        let Some(layout) = &self.layout else {
            return;
        };
        let mut target_x_ids: Vec<crate::ObjectIdentity> = Vec::new();
        let mut target_y_ids: Vec<crate::ObjectIdentity> = Vec::new();
        for link in &layout.linked_axes {
            if link.axes.iter().any(|id| id.same_object(source_id)) {
                for id in &link.axes {
                    if !id.same_object(source_id) {
                        if sync_x && link.x {
                            target_x_ids.push(id.clone());
                        }
                        if sync_y && link.y {
                            target_y_ids.push(id.clone());
                        }
                    }
                }
            }
        }
        if target_x_ids.is_empty() && target_y_ids.is_empty() {
            return;
        }
        let Some((_, source)) = self
            .all_axes()
            .find(|(_, a)| a.identity.same_object(source_id))
        else {
            return;
        };
        let (xb, yb) = source.bounds();
        let new_xlim = if sync_x {
            Some(source.xlim.unwrap_or(xb))
        } else {
            None
        };
        let new_ylim = if sync_y {
            Some(source.ylim.unwrap_or(yb))
        } else {
            None
        };
        let apply = |axes: &mut Axes| {
            if let Some(xl) = new_xlim
                && target_x_ids.iter().any(|id| id.same_object(&axes.identity))
                // A logarithmic axis keeps its limits when it cannot show these.
                && axes.xscale.validate_axis_limits(xl).is_ok()
            {
                axes.xlim = Some(xl);
            }
            if let Some(yl) = new_ylim
                && target_y_ids.iter().any(|id| id.same_object(&axes.identity))
                && axes.yscale.validate_axis_limits(yl).is_ok()
            {
                axes.ylim = Some(yl);
            }
        };
        apply(&mut self.axes);
        if let Some(layout) = &mut self.layout {
            for panel in &mut layout.others {
                apply(&mut panel.axes);
            }
        }
    }
}
