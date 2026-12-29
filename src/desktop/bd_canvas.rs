//! Block Diagram canvas (stage 3 b1/b2): geometry, hit-testing and painting of
//! one system of an engine diagram (`matrust::blocksim::Diagram`). Blocks sit
//! at their `position` ([left top right bottom] in model pixels); the camera
//! maps model pixels to screen points: `screen = origin + offset + zoom * model`.
use super::tokens;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use matrust::blocksim::diagram::{Line, PortKind, PortRef};
use matrust::blocksim::{BlockRec, Diagram, library};

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap, VecDeque};

pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 8.;
/// Margin kept around the blocks by fit-to-view, in screen points.
const FIT_MARGIN: f32 = 32.;
/// Smallest block side drawn, in model pixels (degenerate positions).
const MIN_SIDE: f64 = 8.;
/// Horizontal spacing between layers in automatic left-to-right layout.
const AUTO_COL_STEP: f32 = 128.;
/// Vertical spacing between rows in automatic left-to-right layout.
const AUTO_ROW_STEP: f32 = 80.;
/// Minimum displayed size for auto-laid-out blocks that had no explicit position.
const AUTO_MIN_W: f32 = 64.;
const AUTO_MIN_H: f32 = 40.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub zoom: f32,
    pub offset: Vec2,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            zoom: 1.,
            offset: Vec2::ZERO,
        }
    }
}

impl Camera {
    pub fn to_screen(self, origin: Pos2, p: [f64; 2]) -> Pos2 {
        origin + self.offset + Vec2::new(p[0] as f32, p[1] as f32) * self.zoom
    }
    pub fn to_model(self, origin: Pos2, p: Pos2) -> [f64; 2] {
        let v = (p - origin - self.offset) / self.zoom;
        [v.x as f64, v.y as f64]
    }
    /// Zooms by `factor` keeping the model point under `pointer` fixed.
    pub fn zoom_at(&mut self, origin: Pos2, pointer: Pos2, factor: f32) {
        if !factor.is_finite() || factor <= 0. {
            return;
        }
        let floor = self.zoom.min(MIN_ZOOM);
        let zoom = (self.zoom * factor).clamp(floor, MAX_ZOOM);
        let under = pointer - origin - self.offset;
        self.offset = pointer - origin - under * (zoom / self.zoom);
        self.zoom = zoom;
    }
    /// Shows `bounds` (model pixels) centred in `view` (screen points).
    pub fn fit(&mut self, view: Rect, bounds: Option<Rect>) {
        let Some(bounds) = bounds else {
            *self = Self::default();
            return;
        };
        let room = (view.size() - Vec2::splat(2. * FIT_MARGIN)).max(Vec2::splat(1.));
        let size = bounds.size().max(Vec2::splat(1.));
        let needed = (room.x / size.x).min(room.y / size.y);
        // The floor is the zoom that still fits this extent. A diagram wider
        // than the view at MIN_ZOOM stays fully on screen.
        let floor = needed.clamp(f32::MIN_POSITIVE, MIN_ZOOM);
        self.zoom = needed.clamp(floor, 1.5);
        self.offset = view.size() / 2. - bounds.center().to_vec2() * self.zoom;
    }
}

/// The parent string of the children of the system at `path` (subsystem
/// names from the root, unescaped): "" at the root, "Sub/Inner" below.
pub fn parent_of(path: &[String]) -> String {
    path.iter()
        .map(|n| matrust::blocksim::diagram::escape_name(n))
        .collect::<Vec<_>>()
        .join("/")
}

/// Blocks shown in the system whose children have `parent` as parent.
pub fn system_blocks(d: &Diagram, parent: &str) -> Vec<usize> {
    (0..d.blocks.len())
        .filter(|&i| d.blocks[i].parent == parent)
        .collect()
}

/// Whether block `i` is a subsystem that can be opened (it has a system of
/// its own; masked library subsystems do not).
pub fn opens(d: &Diagram, i: usize) -> bool {
    d.blocks[i].block_type == "SubSystem" && d.subsystem_at(&d.inner_path(i)).is_some()
}

/// Whether `b` is a user-masked `SubSystem` (`Mask == 'on'` with empty library `mask_type`).
pub fn is_user_masked(b: &BlockRec) -> bool {
    b.block_type == "SubSystem"
        && b.mask_type.is_empty()
        && b.param("Mask")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
}

/// Whether `b` is a Variant Subsystem (`SubSystem` with `Variant == 'on'`).
pub fn is_variant_subsystem(b: &BlockRec) -> bool {
    b.block_type == "SubSystem"
        && b.mask_type.is_empty()
        && b.param("Variant")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
}

/// One choice inside a Variant Subsystem, with its condition and active state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantChoice {
    pub block: usize,
    pub name: String,
    pub control: String,
    pub active: bool,
}

fn array_to_scalar(a: &matrust::Array) -> Option<f64> {
    match a {
        matrust::Array::Numeric(m) if m.data().len() == 1 => Some(m.data()[0]),
        matrust::Array::Logical(m) if m.data().len() == 1 => {
            Some(if m.data()[0] != 0 { 1.0 } else { 0.0 })
        }
        matrust::Array::Typed(m) if m.len() == 1 => Some(m.real(0)),
        _ => None,
    }
}

fn eval_variant_expr(
    expr: &matrust::syntax::Expr,
    d: &Diagram,
    base_vars: &BTreeMap<String, matrust::Array>,
) -> Option<f64> {
    use matrust::syntax::{Expr, Token};
    match expr {
        Expr::Number(n) => Some(*n),
        Expr::Name(name) => match name.as_str() {
            "true" => Some(1.0),
            "false" => Some(0.0),
            "pi" => Some(std::f64::consts::PI),
            "inf" | "Inf" => Some(f64::INFINITY),
            "nan" | "NaN" => Some(f64::NAN),
            _ => d
                .workspace
                .get(name)
                .or_else(|| base_vars.get(name))
                .and_then(array_to_scalar),
        },
        Expr::Unary(neg, inner) => {
            let v = eval_variant_expr(inner, d, base_vars)?;
            Some(if *neg { -v } else { v })
        }
        Expr::Not(inner) => {
            let v = eval_variant_expr(inner, d, base_vars)?;
            Some(if v == 0.0 { 1.0 } else { 0.0 })
        }
        Expr::Matrix(rows) if rows.len() == 1 && rows[0].len() == 1 => {
            eval_variant_expr(&rows[0][0], d, base_vars)
        }
        Expr::Binary(op, lhs, rhs) => {
            if matches!(op, Token::ShortAnd) {
                let a = eval_variant_expr(lhs, d, base_vars)?;
                return if a == 0.0 {
                    Some(0.0)
                } else {
                    let b = eval_variant_expr(rhs, d, base_vars)?;
                    Some(if b != 0.0 { 1.0 } else { 0.0 })
                };
            }
            if matches!(op, Token::ShortOr) {
                let a = eval_variant_expr(lhs, d, base_vars)?;
                return if a != 0.0 {
                    Some(1.0)
                } else {
                    let b = eval_variant_expr(rhs, d, base_vars)?;
                    Some(if b != 0.0 { 1.0 } else { 0.0 })
                };
            }
            let a = eval_variant_expr(lhs, d, base_vars)?;
            let b = eval_variant_expr(rhs, d, base_vars)?;
            let out = match op {
                Token::Equal => f64::from(u8::from(a == b)),
                Token::NotEqual => f64::from(u8::from(a != b)),
                Token::Less => f64::from(u8::from(a < b)),
                Token::LessEqual => f64::from(u8::from(a <= b)),
                Token::Greater => f64::from(u8::from(a > b)),
                Token::GreaterEqual => f64::from(u8::from(a >= b)),
                Token::And => f64::from(u8::from(a != 0.0 && b != 0.0)),
                Token::Or => f64::from(u8::from(a != 0.0 || b != 0.0)),
                Token::Plus => a + b,
                Token::Minus => a - b,
                Token::Star | Token::DotStar => a * b,
                Token::Slash | Token::DotSlash => a / b,
                Token::Power | Token::DotPower => a.powf(b),
                _ => return None,
            };
            Some(out)
        }
        _ => None,
    }
}

/// Lists the choices of Variant Subsystem `vs_idx` with their conditions and
/// marks which choice is currently active based on `VariantControlMode`,
/// `LabelModeActiveChoice`, `d.workspace` and `base_vars`.
pub fn variant_choices(
    d: &Diagram,
    vs_idx: usize,
    base_vars: &BTreeMap<String, matrust::Array>,
) -> Vec<VariantChoice> {
    let Some(vs) = d.blocks.get(vs_idx) else {
        return Vec::new();
    };
    if !is_variant_subsystem(vs) {
        return Vec::new();
    }
    let scope = d.inner_path(vs_idx);
    let mut choices: Vec<VariantChoice> = Vec::new();
    for (i, b) in d.blocks.iter().enumerate() {
        if b.parent != scope {
            continue;
        }
        if matches!(
            b.block_type.as_str(),
            "Inport" | "Outport" | "EnablePort" | "TriggerPort" | "ActionPort"
        ) {
            continue;
        }
        let control = b
            .attr_index("VariantControl")
            .map(|k| b.attrs[k].1.clone())
            .unwrap_or_default();
        choices.push(VariantChoice {
            block: i,
            name: b.name.clone(),
            control,
            active: false,
        });
    }
    if choices.is_empty() {
        return choices;
    }
    let mode = vs
        .param("VariantControlMode")
        .unwrap_or("expression")
        .trim()
        .to_ascii_lowercase();
    if mode == "label" {
        let target = vs.param("LabelModeActiveChoice").unwrap_or("").trim();
        if !target.is_empty() {
            for c in &mut choices {
                let candidate = if c.control.trim().is_empty() {
                    c.name.trim()
                } else {
                    c.control.trim()
                };
                if !candidate.eq_ignore_ascii_case("(default)") && candidate == target {
                    c.active = true;
                }
            }
        }
    } else {
        let mut any_active = false;
        let mut defaults = Vec::new();
        for (idx, c) in choices.iter_mut().enumerate() {
            let ctrl = c.control.trim();
            if ctrl.eq_ignore_ascii_case("(default)") {
                defaults.push(idx);
            } else if !ctrl.is_empty()
                && let Ok(parsed) = matrust::syntax::parse_expression(ctrl)
                && let Some(v) = eval_variant_expr(&parsed, d, base_vars)
                && v.is_finite()
                && v != 0.0
            {
                c.active = true;
                any_active = true;
            }
        }
        if !any_active {
            for idx in defaults {
                choices[idx].active = true;
            }
        }
    }
    choices
}

/// Returns the active choice name of Variant Subsystem `vs_idx` if uniquely resolved.
pub fn active_variant_name(
    d: &Diagram,
    vs_idx: usize,
    base_vars: &BTreeMap<String, matrust::Array>,
) -> Option<String> {
    let choices = variant_choices(d, vs_idx, base_vars);
    let mut active = choices.into_iter().filter(|c| c.active);
    let first = active.next()?;
    if active.next().is_some() {
        return None;
    }
    Some(first.name)
}

/// When viewing the interior of a Variant Subsystem (`parent`), returns the block
/// indices of inactive variant choices so they can be drawn dimmed.
pub fn inactive_variant_blocks(
    d: &Diagram,
    parent: &str,
    base_vars: &BTreeMap<String, matrust::Array>,
) -> Vec<usize> {
    if parent.is_empty() {
        return Vec::new();
    }
    let Some(vs_idx) = d.subsystem_at(parent) else {
        return Vec::new();
    };
    if !is_variant_subsystem(&d.blocks[vs_idx]) {
        return Vec::new();
    }
    let choices = variant_choices(d, vs_idx, base_vars);
    let any_active = choices.iter().any(|c| c.active);
    choices
        .into_iter()
        .filter(|c| !c.active && (any_active || !c.control.trim().is_empty()))
        .map(|c| c.block)
        .collect()
}

fn pos_key(p: [f64; 4]) -> [u64; 4] {
    [
        p[0].to_bits(),
        p[1].to_bits(),
        p[2].to_bits(),
        p[3].to_bits(),
    ]
}

fn is_state_breaker(b: &BlockRec) -> bool {
    matches!(
        b.block_type.as_str(),
        "Integrator" | "DiscreteIntegrator" | "UnitDelay" | "Delay" | "Memory" | "TransportDelay"
    )
}

fn is_source_block(b: &BlockRec) -> bool {
    matches!(
        b.block_type.as_str(),
        "Inport"
            | "Constant"
            | "Clock"
            | "DigitalClock"
            | "Step"
            | "Ramp"
            | "Sin"
            | "DiscretePulseGenerator"
            | "SignalGenerator"
            | "FromWorkspace"
            | "Ground"
            | "EnablePort"
            | "TriggerPort"
    )
}

fn is_sink_block(b: &BlockRec) -> bool {
    matches!(
        b.block_type.as_str(),
        "Outport" | "Scope" | "ToWorkspace" | "Display" | "Terminator" | "StopSimulation"
    )
}

/// Computes displayed rectangles for every block in `blocks` (in matching order).
/// Blocks with explicit unique positions keep their `block_rect`. When 2 or more
/// blocks share the same raw position (e.g. default `[100 100 130 130]` when
/// added without `'Position'`), those blocks receive a deterministic layered
/// left-to-right layout instead of an overlapping diagonal pile.
pub fn layout_rects(d: &Diagram, blocks: &[usize]) -> Vec<Rect> {
    let mut rects: Vec<Rect> = blocks.iter().map(|&i| block_rect(&d.blocks[i])).collect();
    if blocks.len() < 2 {
        return rects;
    }

    let mut pos_counts: HashMap<[u64; 4], usize> = HashMap::new();
    for &i in blocks {
        *pos_counts.entry(pos_key(d.blocks[i].position)).or_insert(0) += 1;
    }

    // Indices into `blocks` (local 0..blocks.len()) whose position is shared.
    let unpos: Vec<usize> = blocks
        .iter()
        .enumerate()
        .filter(|&(_, &bi)| {
            pos_counts
                .get(&pos_key(d.blocks[bi].position))
                .copied()
                .unwrap_or(0)
                >= 2
        })
        .map(|(local, _)| local)
        .collect();
    if unpos.is_empty() {
        return rects;
    }

    // Build mapping from diagram block index -> unpos index (0..m).
    let m = unpos.len();
    let mut bi_to_u: HashMap<usize, usize> = HashMap::with_capacity(m);
    for (u, &local) in unpos.iter().enumerate() {
        bi_to_u.insert(blocks[local], u);
    }

    // Collect directed edges between unpositioned blocks.
    let parent = blocks
        .first()
        .and_then(|&i| d.blocks.get(i))
        .map_or("", |b| b.parent.as_str());
    let mut all_adj: Vec<Vec<usize>> = vec![Vec::new(); m];
    let mut all_rev: Vec<Vec<usize>> = vec![Vec::new(); m];
    let mut dag_adj: Vec<Vec<usize>> = vec![Vec::new(); m];
    let mut indeg: Vec<usize> = vec![0; m];

    for line in &d.lines {
        if is_variant_passthrough_line(d, parent, line) {
            continue;
        }
        let Some(&u) = bi_to_u.get(&line.src.block) else {
            continue;
        };
        for &dst in &line.dsts {
            let Some(&v) = bi_to_u.get(&dst.block) else {
                continue;
            };
            if u == v || all_adj[u].contains(&v) {
                continue;
            }
            all_adj[u].push(v);
            all_rev[v].push(u);
            // Break obvious feedback edges into state blocks only if `v` can reach `u`
            // or `u > v` when `v` is a state/delay block; standard Kahn + cycle break handles the rest.
            let skip_for_dag = is_state_breaker(&d.blocks[blocks[unpos[v]]]) && u > v;
            if !skip_for_dag {
                dag_adj[u].push(v);
                indeg[v] += 1;
            }
        }
    }

    // Layered topological assignment (Kahn with deterministic cycle breaking).
    let mut layer = vec![0usize; m];
    let mut visited = vec![false; m];
    let mut q: VecDeque<usize> = (0..m).filter(|&u| indeg[u] == 0).collect();

    let mut remaining = m;
    while remaining > 0 {
        if q.is_empty() {
            // Pick the unvisited node with smallest remaining in-degree (tie-break by order).
            if let Some(seed) = (0..m)
                .filter(|&u| !visited[u])
                .min_by_key(|&u| (indeg[u], u))
            {
                q.push_back(seed);
            } else {
                break;
            }
        }
        while let Some(u) = q.pop_front() {
            if visited[u] {
                continue;
            }
            visited[u] = true;
            remaining -= 1;
            for &v in &dag_adj[u] {
                if !visited[v] {
                    layer[v] = layer[v].max(layer[u] + 1);
                    indeg[v] = indeg[v].saturating_sub(1);
                    if indeg[v] == 0 {
                        q.push_back(v);
                    }
                }
            }
        }
    }

    // Place completely disconnected nodes cleanly by role (sources left, others middle, sinks right).
    let has_any_edge = all_adj.iter().any(|e| !e.is_empty());
    let max_connected_layer = layer.iter().copied().max().unwrap_or(0);
    for u in 0..m {
        if all_adj[u].is_empty() && all_rev[u].is_empty() {
            let b = &d.blocks[blocks[unpos[u]]];
            if is_source_block(b) {
                layer[u] = 0;
            } else if is_sink_block(b) {
                layer[u] = if has_any_edge {
                    max_connected_layer.max(1)
                } else {
                    2
                };
            } else if !has_any_edge {
                layer[u] = 1;
            }
        }
    }

    // Compress empty layer indices so there are no unused blank columns.
    let mut used_layers: Vec<usize> = layer.clone();
    used_layers.sort_unstable();
    used_layers.dedup();
    for l in &mut layer {
        *l = used_layers.binary_search(l).unwrap_or(0);
    }
    let num_layers = used_layers.len().max(1);

    // Group nodes by layer and order within each layer by predecessor barycenter.
    let mut cols: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    for (u, &c) in layer.iter().enumerate() {
        cols[c].push(u);
    }
    let mut row_of = vec![0usize; m];
    for (c, col_nodes) in cols.iter_mut().enumerate() {
        if c > 0 {
            col_nodes.sort_by(|&a, &b| {
                let bary = |u: usize| -> f32 {
                    let mut sum = 0.0f32;
                    let mut cnt = 0usize;
                    for &p in &all_rev[u] {
                        if layer[p] < c {
                            sum += row_of[p] as f32;
                            cnt += 1;
                        }
                    }
                    if cnt > 0 {
                        sum / cnt as f32
                    } else {
                        u as f32 + 1000.0
                    }
                };
                bary(a).total_cmp(&bary(b)).then_with(|| a.cmp(&b))
            });
        }
        for (r, &u) in col_nodes.iter().enumerate() {
            row_of[u] = r;
        }
    }

    // If some blocks already have explicit positions, place the auto-laid-out group
    // cleanly below them so the two groups never overlap.
    let mut base_y = 40.0f32;
    let base_x = 40.0f32;
    if unpos.len() < blocks.len() {
        for (local, rect) in rects.iter().enumerate() {
            if !bi_to_u.contains_key(&blocks[local]) {
                base_y = base_y.max(rect.bottom() + AUTO_ROW_STEP);
            }
        }
        base_y = (base_y / 8.0).ceil() * 8.0;
    }

    for (c, col_nodes) in cols.iter().enumerate() {
        for (r, &u) in col_nodes.iter().enumerate() {
            let local = unpos[u];
            let raw = rects[local];
            let w = raw.width().max(AUTO_MIN_W);
            let h = raw.height().max(AUTO_MIN_H);
            let x = base_x + c as f32 * AUTO_COL_STEP;
            let y = base_y + r as f32 * AUTO_ROW_STEP;
            rects[local] = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
        }
    }

    rects
}

/// `moves`, and the places of the blocks that [`layout_rects`] shows elsewhere
/// than stored. With one of them moved the others would be laid out anew, so
/// all of them get the place where they are seen.
pub fn moves_with_places(
    d: &Diagram,
    blocks: &[usize],
    mut moves: Vec<(usize, [f64; 4])>,
) -> Vec<(usize, [f64; 4])> {
    let laid_out: Vec<(usize, Rect)> = blocks
        .iter()
        .copied()
        .zip(layout_rects(d, blocks))
        .filter(|&(i, shown)| shown != block_rect(&d.blocks[i]))
        .collect();
    let moved = |i: usize, moves: &[(usize, [f64; 4])]| moves.iter().any(|m| m.0 == i);
    if laid_out.iter().any(|&(i, _)| moved(i, &moves)) {
        for (i, r) in laid_out {
            if !moved(i, &moves) {
                moves.push((i, [r.left(), r.top(), r.right(), r.bottom()].map(f64::from)));
            }
        }
    }
    moves
}

/// Normalised rectangle for a raw `[left top right bottom]` position, at least
/// [`MIN_SIDE`] wide and high.
pub fn rect_of(position: [f64; 4]) -> Rect {
    let [l, t, r, bt] = position;
    let (l, r) = (l.min(r), l.max(r));
    let (t, bt) = (t.min(bt), t.max(bt));
    let r = r.max(l + MIN_SIDE);
    let bt = bt.max(t + MIN_SIDE);
    Rect::from_min_max(
        Pos2::new(l as f32, t as f32),
        Pos2::new(r as f32, bt as f32),
    )
}

/// The block's rectangle in model pixels, normalised and at least
/// [`MIN_SIDE`] wide and high.
pub fn block_rect(b: &BlockRec) -> Rect {
    rect_of(b.position)
}

/// Displayed rectangle of block `i` in `blocks` (applying automatic layered
/// left-to-right layout when multiple blocks share a default position).
pub fn shown_rect(d: &Diagram, blocks: &[usize], i: usize) -> Rect {
    let rects = layout_rects(d, blocks);
    blocks
        .iter()
        .position(|&bi| bi == i)
        .map_or_else(|| block_rect(&d.blocks[i]), |local| rects[local])
}

/// (inputs, outputs, state ports) of a block: from the library rule and the
/// dialog values, else (subsystems, charts, Model blocks, S-functions,
/// unknown types) from its port handles.
pub fn port_counts(b: &BlockRec) -> (usize, usize, usize) {
    let handles = (
        b.ports.inport.len(),
        b.ports.outport.len(),
        b.ports.state.len(),
    );
    // A subsystem's ports are its Inport and Outport blocks; those of a Model
    // block or an S-function come from the file it names.
    if b.block_type == "SubSystem" || library::ports_kept_on_block(b.rule()) {
        return handles;
    }
    match library::port_counts(b.rule(), &b.params) {
        Ok(c) if b.library_row().is_some() => (c.inputs, c.outputs, c.state),
        _ => handles,
    }
}

/// Direction a port points (wire arrival direction for Inport, departure direction for Outport/State).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortDir {
    Right,
    Left,
    Up,
    Down,
}

impl PortDir {
    fn unit(self) -> Vec2 {
        match self {
            Self::Right => Vec2::new(1.0, 0.0),
            Self::Left => Vec2::new(-1.0, 0.0),
            Self::Up => Vec2::new(0.0, -1.0),
            Self::Down => Vec2::new(0.0, 1.0),
        }
    }
    fn opposite(self) -> Self {
        match self {
            Self::Right => Self::Left,
            Self::Left => Self::Right,
            Self::Up => Self::Down,
            Self::Down => Self::Up,
        }
    }
}

fn is_left_oriented(b: &BlockRec) -> bool {
    b.attr_index("Orientation")
        .is_some_and(|k| b.attrs[k].1.trim().eq_ignore_ascii_case("left"))
}

/// Splits a subsystem's input ports into `(data_inputs, top_control_inputs)`,
/// where `EnablePort` / `TriggerPort` / `ActionPort` sit on the top edge.
fn subsystem_input_split(d: &Diagram, block_idx: usize) -> (usize, usize) {
    let Some(b) = d.blocks.get(block_idx) else {
        return (0, 0);
    };
    if b.block_type != "SubSystem" || !b.mask_type.is_empty() {
        return (port_counts(b).0, 0);
    }
    let scope = d.inner_path(block_idx);
    let mut data = 0usize;
    let mut top = 0usize;
    for child in &d.blocks {
        if child.parent != scope {
            continue;
        }
        match child.block_type.as_str() {
            "Inport" => data += 1,
            "EnablePort" | "TriggerPort" | "ActionPort" => top += 1,
            _ => {}
        }
    }
    if top == 0 {
        (port_counts(b).0, 0)
    } else {
        (data, top)
    }
}

/// Model position and direction of port `k` (1-based) on `block_idx` within `r`.
/// For `Inport`, `PortDir` is the direction pointing INTO the block;
/// for `Outport`/`State`, `PortDir` is the direction pointing OUT OF the block.
pub fn port_geom_in(
    d: &Diagram,
    block_idx: usize,
    r: Rect,
    kind: PortKind,
    k: usize,
) -> (Pos2, PortDir) {
    let b = &d.blocks[block_idx];
    let (inputs, outputs, state) = port_counts(b);
    let flipped = is_left_oriented(b);
    let along_y =
        |idx: usize, n: usize| r.top() + r.height() * (idx as f32 - 0.5) / n.max(1) as f32;
    let along_x =
        |idx: usize, n: usize| r.left() + r.width() * (idx as f32 - 0.5) / n.max(1) as f32;
    match kind {
        PortKind::Inport => {
            let (data_in, top_in) = subsystem_input_split(d, block_idx);
            if top_in > 0 && k > data_in {
                let top_k = k - data_in;
                (
                    Pos2::new(along_x(top_k, top_in.max(top_k)), r.top()),
                    PortDir::Down,
                )
            } else {
                let side_n = if top_in > 0 {
                    data_in.max(k)
                } else {
                    inputs.max(k)
                };
                if flipped {
                    (Pos2::new(r.right(), along_y(k, side_n)), PortDir::Left)
                } else {
                    (Pos2::new(r.left(), along_y(k, side_n)), PortDir::Right)
                }
            }
        }
        PortKind::Outport => {
            if flipped {
                (
                    Pos2::new(r.left(), along_y(k, outputs.max(k))),
                    PortDir::Left,
                )
            } else {
                (
                    Pos2::new(r.right(), along_y(k, outputs.max(k))),
                    PortDir::Right,
                )
            }
        }
        PortKind::State => (
            Pos2::new(along_x(k, state.max(k)), r.bottom()),
            PortDir::Down,
        ),
    }
}

/// Model position of port `k` (from 1) of a kind within rectangle `r` (without diagram context).
#[cfg(test)]
fn port_point_in(b: &BlockRec, r: Rect, kind: PortKind, k: usize) -> Pos2 {
    let (inputs, outputs, state) = port_counts(b);
    let flipped = is_left_oriented(b);
    let along = |n: usize| r.top() + r.height() * (k as f32 - 0.5) / n.max(1) as f32;
    match kind {
        PortKind::Inport => {
            let x = if flipped { r.right() } else { r.left() };
            Pos2::new(x, along(inputs.max(k)))
        }
        PortKind::Outport => {
            let x = if flipped { r.left() } else { r.right() };
            Pos2::new(x, along(outputs.max(k)))
        }
        PortKind::State => Pos2::new(
            r.left() + r.width() * (k as f32 - 0.5) / state.max(k).max(1) as f32,
            r.bottom(),
        ),
    }
}

/// Model position of port `k` (from 1) of a kind: inputs spread down the
/// left edge (or right when left-oriented), outputs down the opposite edge,
/// the state port on the bottom.
#[cfg(test)]
pub fn port_point(b: &BlockRec, kind: PortKind, k: usize) -> Pos2 {
    port_point_in(b, block_rect(b), kind, k)
}

/// Effective displayed rectangle of block `i` in model pixels, honoring live
/// drag overrides (overrides are explicit positions with no auto-layout shift).
fn effective_rect_from(
    d: &Diagram,
    blocks: &[usize],
    rects: &[Rect],
    i: usize,
    overrides: &[(usize, [f64; 4])],
) -> Rect {
    if let Some(&(_, pos)) = overrides.iter().find(|&&(idx, _)| idx == i) {
        rect_of(pos)
    } else if let Some(local) = blocks.iter().position(|&bi| bi == i) {
        rects[local]
    } else {
        block_rect(&d.blocks[i])
    }
}

fn port_geom_with(
    d: &Diagram,
    p: PortRef,
    rect_fn: &impl Fn(usize) -> Rect,
) -> Option<(Pos2, PortDir)> {
    (p.block < d.blocks.len()).then(|| port_geom_in(d, p.block, rect_fn(p.block), p.kind, p.port))
}

/// A routed line in model pixels: orthogonal segments, and the branch points
/// (primary + any secondary T-junctions) when the signal feeds more than one input.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub segments: Vec<[Pos2; 2]>,
    /// Destination index in `Line.dsts` that each segment belongs to, or
    /// `None` for the shared trunk of a multi-destination line.
    pub segment_dsts: Vec<Option<usize>>,
    /// Primary branch point (first element of `branches`), if any.
    pub branch: Option<Pos2>,
    /// All branch junction dots (T- and +-junctions) on this net.
    pub branches: Vec<Pos2>,
    pub ends: Vec<Pos2>,
    /// Arrival direction into each destination port (for arrowheads).
    pub end_dirs: Vec<PortDir>,
}

/// Routes every line in `parent` together so different nets never share
/// collinear overlapping segments or pass through another net's junction dot.
#[cfg(test)]
pub fn route_all(d: &Diagram, parent: &str) -> Vec<(usize, Route)> {
    let blocks = system_blocks(d, parent);
    let lines = system_lines(d, parent);
    let rects = layout_rects(d, &blocks);
    route_system(d, &blocks, &lines, &|i| {
        blocks
            .iter()
            .position(|&bi| bi == i)
            .map_or_else(|| block_rect(&d.blocks[i]), |local| rects[local])
    })
}

/// Routes `line` around all blocks (and their name labels) in the same system,
/// using the full system router so lane offsets match the rendered diagram.
#[cfg(test)]
pub fn route(d: &Diagram, line: &Line) -> Option<Route> {
    let parent = d.blocks.get(line.src.block)?.parent.as_str();
    let blocks = system_blocks(d, parent);
    let lines = system_lines(d, parent);
    let rects = layout_rects(d, &blocks);
    let rect_fn = |i: usize| {
        blocks
            .iter()
            .position(|&bi| bi == i)
            .map_or_else(|| block_rect(&d.blocks[i]), |local| rects[local])
    };
    if let Some(target_idx) = d.lines.iter().position(|l| std::ptr::eq(l, line)) {
        let all = route_system(d, &blocks, &lines, &rect_fn);
        if let Some((_, r)) = all.into_iter().find(|(idx, _)| *idx == target_idx) {
            return Some(r);
        }
    }
    let obstacles = build_obstacles(d, &blocks, &rect_fn);
    let mut occ = OccupiedNets::default();
    route_with(d, &obstacles, line, 0, &rect_fn, &mut occ)
}

/// Wire clearance around block bodies, in model pixels.
const WIRE_MARGIN: f32 = 4.0;
/// Track offset outside obstacle boxes, in model pixels.
const TRACK_GAP: f32 = 4.0;
/// Lane step separating parallel runs of distinct nets (one `tokens::S` grid step).
const LANE_STEP: f32 = tokens::S;
/// Minimum centre-to-centre separation between segments of different nets.
const NET_SEP: f32 = tokens::XS;
/// Clearance required around another net's branch junction dot.
const DOT_CLEARANCE: f32 = 4.5;
/// Port lead-out / lead-in stub length, in model pixels.
const PORT_STUB: f32 = 12.0;
/// Model-space height reserved below a block for its name label.
pub(crate) const NAME_LABEL_HEIGHT: f32 = 18.0;

/// Estimated model-space bounding rectangle of block `b`'s name label below `r`.
pub(crate) fn model_name_rect(b: &BlockRec, r: Rect) -> Option<Rect> {
    if !shows_name(b) || b.name.is_empty() {
        return None;
    }
    let half_w = ((b.name.chars().count() as f32 * 7.2) * 0.5).max(r.width() * 0.5) + 3.0;
    Some(Rect::from_min_max(
        Pos2::new(r.center().x - half_w, r.bottom()),
        Pos2::new(r.center().x + half_w, r.bottom() + NAME_LABEL_HEIGHT),
    ))
}

#[derive(Clone, Copy, Debug)]
struct BlockObstacle {
    block: usize,
    body: Rect,
    body_padded: Rect,
    label: Option<Rect>,
}

fn build_obstacles(
    d: &Diagram,
    blocks: &[usize],
    rect_fn: &impl Fn(usize) -> Rect,
) -> Vec<BlockObstacle> {
    blocks
        .iter()
        .copied()
        .filter_map(|i| {
            let b = d.blocks.get(i)?;
            let body = rect_fn(i);
            Some(BlockObstacle {
                block: i,
                body,
                body_padded: body.expand(WIRE_MARGIN),
                label: model_name_rect(b, body),
            })
        })
        .collect()
}

fn segment_hits_rect(a: Pos2, b: Pos2, r: Rect) -> bool {
    const EPS: f32 = 0.25;
    if (a.y - b.y).abs() <= 1e-3 {
        let y = (a.y + b.y) * 0.5;
        let x0 = a.x.min(b.x);
        let x1 = a.x.max(b.x);
        y > r.top() + EPS && y < r.bottom() - EPS && x1 > r.left() + EPS && x0 < r.right() - EPS
    } else if (a.x - b.x).abs() <= 1e-3 {
        let x = (a.x + b.x) * 0.5;
        let y0 = a.y.min(b.y);
        let y1 = a.y.max(b.y);
        x > r.left() + EPS && x < r.right() - EPS && y1 > r.top() + EPS && y0 < r.bottom() - EPS
    } else {
        Rect::from_two_pos(a, b).intersects(r.shrink(EPS))
    }
}

fn segment_hit_count(a: Pos2, b: Pos2, rects: &[Rect]) -> usize {
    if (b - a).length_sq() < 1e-4 {
        return 0;
    }
    rects
        .iter()
        .filter(|&&r| segment_hits_rect(a, b, r))
        .count()
}

fn polyline_hits(pts: &[Pos2], rects: &[Rect]) -> usize {
    pts.windows(2)
        .map(|w| segment_hit_count(w[0], w[1], rects))
        .sum()
}

/// Occupied segments and branch junction dots from already-routed nets so
/// subsequent nets pick separate parallel lanes and stay clear of other nets' dots.
#[derive(Default)]
struct OccupiedNets {
    /// `(y, x0, x1, net_id)`
    h_segs: Vec<(f32, f32, f32, usize)>,
    /// `(x, y0, y1, net_id)`
    v_segs: Vec<(f32, f32, f32, usize)>,
    /// `(pos, net_id)`
    dots: Vec<(Pos2, usize)>,
}

impl OccupiedNets {
    fn record_route(&mut self, net_id: usize, route: &Route) {
        for &[a, b] in &route.segments {
            if (b - a).length_sq() < 1e-4 {
                continue;
            }
            if (a.y - b.y).abs() <= 1e-3 {
                let y = (a.y + b.y) * 0.5;
                self.h_segs.push((y, a.x.min(b.x), a.x.max(b.x), net_id));
            } else if (a.x - b.x).abs() <= 1e-3 {
                let x = (a.x + b.x) * 0.5;
                self.v_segs.push((x, a.y.min(b.y), a.y.max(b.y), net_id));
            }
        }
        for &dot in &route.branches {
            self.dots.push((dot, net_id));
        }
    }

    fn segment_conflicts(&self, a: Pos2, b: Pos2, my_net: usize) -> bool {
        if (b - a).length_sq() < 1e-4 {
            return false;
        }
        for &(dot, net) in &self.dots {
            if net != my_net && dist_to_segment(dot, a, b).0 < DOT_CLEARANCE {
                return true;
            }
        }
        if (a.y - b.y).abs() <= 1e-3 {
            let y = (a.y + b.y) * 0.5;
            let x0 = a.x.min(b.x);
            let x1 = a.x.max(b.x);
            for &(oy, ox0, ox1, net) in &self.h_segs {
                if net != my_net && (y - oy).abs() < NET_SEP && x1 > ox0 - 0.5 && x0 < ox1 + 0.5 {
                    return true;
                }
            }
        } else if (a.x - b.x).abs() <= 1e-3 {
            let x = (a.x + b.x) * 0.5;
            let y0 = a.y.min(b.y);
            let y1 = a.y.max(b.y);
            for &(ox, oy0, oy1, net) in &self.v_segs {
                if net != my_net && (x - ox).abs() < NET_SEP && y1 > oy0 - 0.5 && y0 < oy1 + 0.5 {
                    return true;
                }
            }
        }
        false
    }

    fn polyline_conflicts(&self, pts: &[Pos2], my_net: usize) -> bool {
        pts.windows(2)
            .any(|w| self.segment_conflicts(w[0], w[1], my_net))
    }

    /// How often `pts` runs across a line of another net.
    fn crossings(&self, pts: &[Pos2], my_net: usize) -> usize {
        let across = |segs: &[(f32, f32, f32, usize)], at: f32, from: f32, to: f32, own: f32| {
            segs.iter()
                .filter(|&&(o, lo, hi, net)| {
                    net != my_net && lo < at && at < hi && from.min(to) < o && o < from.max(to)
                })
                .count()
                * usize::from(own.abs() <= 1e-3)
        };
        pts.windows(2)
            .map(|w| {
                let (a, b) = (w[0], w[1]);
                across(&self.h_segs, a.x, a.y, b.y, a.x - b.x)
                    + across(&self.v_segs, a.y, a.x, b.x, a.y - b.y)
            })
            .sum()
    }

    fn point_conflicts(&self, p: Pos2, my_net: usize) -> bool {
        for &(dot, net) in &self.dots {
            if net != my_net && (dot - p).length() < DOT_CLEARANCE + 2.0 {
                return true;
            }
        }
        for &(oy, ox0, ox1, net) in &self.h_segs {
            if net != my_net
                && dist_to_segment(p, Pos2::new(ox0, oy), Pos2::new(ox1, oy)).0 < DOT_CLEARANCE
            {
                return true;
            }
        }
        for &(ox, oy0, oy1, net) in &self.v_segs {
            if net != my_net
                && dist_to_segment(p, Pos2::new(ox, oy0), Pos2::new(ox, oy1)).0 < DOT_CLEARANCE
            {
                return true;
            }
        }
        false
    }
}

fn stub_along(
    origin: Pos2,
    dir: PortDir,
    own_block: usize,
    obstacles: &[BlockObstacle],
    default_stub: f32,
) -> Pos2 {
    let mut stub = default_stub;
    match dir {
        PortDir::Right => {
            for o in obstacles {
                if o.block == own_block {
                    continue;
                }
                if origin.y >= o.body.top() - 2.0
                    && origin.y <= o.body.bottom() + 2.0
                    && o.body.left() > origin.x
                    && o.body.left() < origin.x + stub + 4.0
                {
                    stub = stub.min(((o.body.left() - origin.x) * 0.5).max(2.0));
                }
            }
            Pos2::new(origin.x + stub, origin.y)
        }
        PortDir::Left => {
            for o in obstacles {
                if o.block == own_block {
                    continue;
                }
                if origin.y >= o.body.top() - 2.0
                    && origin.y <= o.body.bottom() + 2.0
                    && o.body.right() < origin.x
                    && o.body.right() > origin.x - stub - 4.0
                {
                    stub = stub.min(((origin.x - o.body.right()) * 0.5).max(2.0));
                }
            }
            Pos2::new(origin.x - stub, origin.y)
        }
        PortDir::Up => {
            for o in obstacles {
                if o.block == own_block {
                    continue;
                }
                if origin.x >= o.body.left() - 2.0
                    && origin.x <= o.body.right() + 2.0
                    && o.body.bottom() < origin.y
                    && o.body.bottom() > origin.y - stub - 4.0
                {
                    stub = stub.min(((origin.y - o.body.bottom()) * 0.5).max(2.0));
                }
            }
            Pos2::new(origin.x, origin.y - stub)
        }
        PortDir::Down => {
            for o in obstacles {
                if o.block == own_block {
                    continue;
                }
                if origin.x >= o.body.left() - 2.0
                    && origin.x <= o.body.right() + 2.0
                    && o.body.top() > origin.y
                    && o.body.top() < origin.y + stub + 4.0
                {
                    stub = stub.min(((o.body.top() - origin.y) * 0.5).max(2.0));
                }
            }
            Pos2::new(origin.x, origin.y + stub)
        }
    }
}

fn src_stub_point(
    src: Pos2,
    src_dir: PortDir,
    src_port: PortRef,
    obstacles: &[BlockObstacle],
) -> Pos2 {
    if src_port.kind == PortKind::State {
        let extra = obstacles
            .iter()
            .find(|o| o.block == src_port.block)
            .and_then(|o| o.label)
            .map_or(PORT_STUB, |l| {
                (l.bottom() - src.y + TRACK_GAP).max(PORT_STUB)
            });
        return stub_along(src, PortDir::Down, src_port.block, obstacles, extra);
    }
    stub_along(src, src_dir, src_port.block, obstacles, PORT_STUB)
}

fn dst_stub_point(
    end: Pos2,
    dst_dir: PortDir,
    dst_port: PortRef,
    obstacles: &[BlockObstacle],
) -> Pos2 {
    // Wire approaches from opposite of the inward port direction.
    stub_along(
        end,
        dst_dir.opposite(),
        dst_port.block,
        obstacles,
        PORT_STUB,
    )
}

fn simplify_orthogonal(pts: Vec<Pos2>) -> Vec<Pos2> {
    let mut out: Vec<Pos2> = Vec::with_capacity(pts.len());
    for p in pts {
        if let Some(&last) = out.last()
            && (p - last).length_sq() < 1e-4
        {
            continue;
        }
        while out.len() >= 2 {
            let b = out[out.len() - 1];
            let a = out[out.len() - 2];
            let same_x = (a.x - b.x).abs() < 1e-3 && (b.x - p.x).abs() < 1e-3;
            let same_y = (a.y - b.y).abs() < 1e-3 && (b.y - p.y).abs() < 1e-3;
            let mono_y = (b.y - a.y) * (p.y - b.y) >= 0.0;
            let mono_x = (b.x - a.x) * (p.x - b.x) >= 0.0;
            if (same_x && mono_y) || (same_y && mono_x) {
                out.pop();
            } else {
                break;
            }
        }
        out.push(p);
    }
    out
}

fn dedup_sorted(vals: &mut Vec<f32>, tol: f32) {
    vals.sort_by(|a, b| a.total_cmp(b));
    let mut out = Vec::with_capacity(vals.len());
    for v in vals.drain(..) {
        if out.last().is_none_or(|&prev: &f32| (v - prev).abs() > tol) {
            out.push(v);
        }
    }
    *vals = out;
}

#[derive(Clone, Copy)]
struct AStarNode {
    f: f32,
    g: f32,
    ix: usize,
    iy: usize,
    dir: u8,
}

impl PartialEq for AStarNode {
    fn eq(&self, other: &Self) -> bool {
        self.f.to_bits() == other.f.to_bits()
    }
}
impl Eq for AStarNode {}
impl Ord for AStarNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.total_cmp(&self.f)
    }
}
impl PartialOrd for AStarNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// True when orthogonal segment `[a, b]` strictly crosses orthogonal segment `trunk`
/// (meeting at an endpoint such as the branch knee does not count as a crossing).
fn segment_crosses_trunk(a: Pos2, b: Pos2, trunk: [Pos2; 2]) -> bool {
    const EPS: f32 = 0.25;
    let [t0, t1] = trunk;
    if (t1 - t0).length_sq() < 1e-4 || (b - a).length_sq() < 1e-4 {
        return false;
    }
    let trunk_h = (t0.y - t1.y).abs() <= 1e-3;
    let trunk_v = (t0.x - t1.x).abs() <= 1e-3;
    let seg_h = (a.y - b.y).abs() <= 1e-3;
    let seg_v = (a.x - b.x).abs() <= 1e-3;
    if trunk_h && seg_v {
        let ty = (t0.y + t1.y) * 0.5;
        let tx0 = t0.x.min(t1.x);
        let tx1 = t0.x.max(t1.x);
        let sx = (a.x + b.x) * 0.5;
        let sy0 = a.y.min(b.y);
        let sy1 = a.y.max(b.y);
        sx > tx0 + EPS && sx < tx1 - EPS && sy0 < ty - EPS && sy1 > ty + EPS
    } else if trunk_v && seg_h {
        let tx = (t0.x + t1.x) * 0.5;
        let ty0 = t0.y.min(t1.y);
        let ty1 = t0.y.max(t1.y);
        let sy = (a.y + b.y) * 0.5;
        let sx0 = a.x.min(b.x);
        let sx1 = a.x.max(b.x);
        sy > ty0 + EPS && sy < ty1 - EPS && sx0 < tx - EPS && sx1 > tx + EPS
    } else {
        false
    }
}

fn polyline_crosses_trunk(pts: &[Pos2], trunk: Option<[Pos2; 2]>) -> bool {
    let Some(t) = trunk else {
        return false;
    };
    pts.windows(2).any(|w| segment_crosses_trunk(w[0], w[1], t))
}

#[allow(clippy::too_many_arguments)]
fn route_orthogonal_between(
    start: Pos2,
    goal: Pos2,
    src_dir: PortDir,
    dst_dir: PortDir,
    body_rects: &[Rect],
    label_rects: &[Rect],
    src_obs: Option<&BlockObstacle>,
    dst_obs: Option<&BlockObstacle>,
    trunk: Option<[Pos2; 2]>,
    my_net: usize,
    occ: &OccupiedNets,
) -> Vec<Pos2> {
    if (goal - start).length_sq() < 1e-4 {
        return vec![start];
    }

    let is_clean = |pts: &[Pos2], check_labels: bool| -> bool {
        polyline_hits(pts, body_rects) == 0
            && !occ.polyline_conflicts(pts, my_net)
            && !polyline_crosses_trunk(pts, trunk)
            && (!check_labels || polyline_hits(pts, label_rects) == 0)
    };

    let moving_forward = match (src_dir, dst_dir) {
        (PortDir::Right, PortDir::Right) => start.x <= goal.x,
        (PortDir::Left, PortDir::Left) => start.x >= goal.x,
        _ => false,
    };

    // Fast path 1: straight horizontal segment when aligned and moving forward.
    if (start.y - goal.y).abs() <= 0.25 && moving_forward {
        let straight = vec![start, goal];
        if is_clean(&straight, true) {
            return straight;
        }
    }

    // Fast path 2a: clean L-route for top control ports (`dst_dir == Down`).
    if dst_dir == PortDir::Down {
        for cand in [
            vec![start, Pos2::new(goal.x, start.y), goal],
            vec![start, Pos2::new(start.x, goal.y), goal],
        ] {
            if is_clean(&cand, true) {
                return simplify_orthogonal(cand);
            }
        }
    }

    // Fast path 2b: clean 3-segment Z-route with lane-stepped vertical column.
    if moving_forward {
        let mid_x = (start.x + goal.x) * 0.5;
        let x_min = start.x.min(goal.x);
        let x_max = start.x.max(goal.x);
        let mut x_cands = vec![mid_x];
        for step in 1..=6 {
            let d = step as f32 * LANE_STEP;
            if mid_x + d <= x_max {
                x_cands.push(mid_x + d);
            }
            if mid_x - d >= x_min {
                x_cands.push(mid_x - d);
            }
        }
        x_cands.push(start.x);
        x_cands.push(goal.x);
        for x in x_cands {
            let cand = vec![start, Pos2::new(x, start.y), Pos2::new(x, goal.y), goal];
            if is_clean(&cand, true) {
                return simplify_orthogonal(cand);
            }
        }
    }

    // Fast path 2c: direct C/L-turn for opposing horizontal orientations (e.g. a
    // right-facing output feeding a left-facing feedback block below or above).
    // Stepping outward from the farther stub avoids hooking upward over the trunk.
    if matches!(
        (src_dir, dst_dir),
        (PortDir::Right, PortDir::Left) | (PortDir::Left, PortDir::Right)
    ) {
        let (x_base, sign) = if src_dir == PortDir::Right {
            (start.x.max(goal.x), 1.0_f32)
        } else {
            (start.x.min(goal.x), -1.0_f32)
        };
        for check_labels in [true, false] {
            for step in 0..=6 {
                let x = x_base + sign * step as f32 * LANE_STEP;
                let cand = vec![start, Pos2::new(x, start.y), Pos2::new(x, goal.y), goal];
                if is_clean(&cand, check_labels) {
                    return simplify_orthogonal(cand);
                }
            }
        }
    }

    // Fast path 3: lane-stacked U-channel above or below blocking obstacles,
    // offsetting horizontal runs and vertical risers by LANE_STEP so distinct
    // nets never share collinear runs or pass through another net's branch dot.
    let x_lo = start.x.min(goal.x) - 2.0;
    let x_hi = start.x.max(goal.x) + 2.0;
    let mut low_y = start.y.max(goal.y) + 20.0;
    let mut high_y = start.y.min(goal.y) - 20.0;
    for o in [src_obs, dst_obs].into_iter().flatten() {
        low_y = low_y.max(o.body_padded.bottom() + TRACK_GAP);
        high_y = high_y.min(o.body_padded.top() - TRACK_GAP);
        if let Some(lbl) = o.label {
            low_y = low_y.max(lbl.bottom() + TRACK_GAP);
        }
    }
    let y_band_lo = high_y;
    let y_band_hi = low_y;
    for &r in body_rects.iter().chain(label_rects.iter()) {
        if r.right() >= x_lo && r.left() <= x_hi && r.bottom() >= y_band_lo && r.top() <= y_band_hi
        {
            low_y = low_y.max(r.bottom() + TRACK_GAP);
            high_y = high_y.min(r.top() - TRACK_GAP);
        }
    }
    let src_step = match src_dir {
        PortDir::Right => LANE_STEP,
        PortDir::Left => -LANE_STEP,
        _ => 0.0,
    };
    let dst_step = match dst_dir.opposite() {
        PortDir::Right => LANE_STEP,
        PortDir::Left => -LANE_STEP,
        _ => 0.0,
    };
    // A reader takes a crossing for a connection, so a detour of this length is
    // better than one. The usual feedback line runs below its row, not above it
    // and down through the line of the wanted value.
    const CROSSING: f32 = 200.;
    let mut best_u: Option<(f32, usize, Vec<Pos2>)> = None;
    for check_labels in [true, false] {
        for lane in 0..14 {
            let offset = lane as f32 * LANE_STEP;
            for y_ch in [low_y + offset, high_y - offset] {
                for sx_k in 0..4 {
                    let sx = start.x + sx_k as f32 * src_step;
                    for gx_k in 0..4 {
                        let gx = goal.x + gx_k as f32 * dst_step;
                        let cand = vec![
                            start,
                            Pos2::new(sx, start.y),
                            Pos2::new(sx, y_ch),
                            Pos2::new(gx, y_ch),
                            Pos2::new(gx, goal.y),
                            goal,
                        ];
                        if is_clean(&cand, check_labels) {
                            let len: f32 = cand.windows(2).map(|w| (w[1] - w[0]).length()).sum();
                            let crossed = occ.crossings(&cand, my_net);
                            let cost = len + CROSSING * crossed as f32;
                            if best_u.as_ref().is_none_or(|(best, ..)| cost < *best) {
                                best_u = Some((cost, crossed, cand));
                            }
                        }
                        if dst_step == 0.0 {
                            break;
                        }
                    }
                    if src_step == 0.0 {
                        break;
                    }
                }
            }
            if best_u.as_ref().is_some_and(|&(_, crossed, _)| crossed == 0) {
                break;
            }
        }
        if let Some((_, _, path)) = best_u {
            return simplify_orthogonal(path);
        }
    }

    // General path: compact orthogonal track-grid A* around nearby obstacles and
    // already-occupied nets, injecting ±LANE_STEP tracks around occupied segments.
    let route_box = Rect::from_two_pos(start, goal).expand(140.0);
    let mut relevant: Vec<Rect> = body_rects
        .iter()
        .chain(label_rects.iter())
        .copied()
        .filter(|r| r.intersects(route_box))
        .collect();
    if relevant.len() > 48 {
        let center = route_box.center();
        relevant.sort_by(|a, b| {
            a.center()
                .distance_sq(center)
                .total_cmp(&b.center().distance_sq(center))
        });
        relevant.truncate(48);
    }

    let mut xs = vec![start.x, goal.x, (start.x + goal.x) * 0.5];
    let mut ys = vec![start.y, goal.y];
    for k in 0..8 {
        let off = k as f32 * LANE_STEP;
        ys.push(low_y + off);
        ys.push(high_y - off);
    }
    for k in 1..=3 {
        let off = k as f32 * LANE_STEP;
        xs.push(start.x + off);
        xs.push(start.x - off);
        xs.push(goal.x + off);
        xs.push(goal.x - off);
    }
    for r in &relevant {
        xs.push(r.left() - TRACK_GAP);
        xs.push(r.right() + TRACK_GAP);
        ys.push(r.top() - TRACK_GAP);
        ys.push(r.bottom() + TRACK_GAP);
    }
    for &(oy, ox0, ox1, net) in &occ.h_segs {
        if net != my_net
            && oy >= route_box.top()
            && oy <= route_box.bottom()
            && ox1 >= route_box.left()
            && ox0 <= route_box.right()
        {
            ys.push(oy - LANE_STEP);
            ys.push(oy + LANE_STEP);
        }
    }
    for &(ox, oy0, oy1, net) in &occ.v_segs {
        if net != my_net
            && ox >= route_box.left()
            && ox <= route_box.right()
            && oy1 >= route_box.top()
            && oy0 <= route_box.bottom()
        {
            xs.push(ox - LANE_STEP);
            xs.push(ox + LANE_STEP);
        }
    }
    dedup_sorted(&mut xs, 2.5);
    dedup_sorted(&mut ys, 2.5);
    // Ensure exact start/goal coordinates exist in the grid.
    if !xs.iter().any(|&v| (v - start.x).abs() < 1e-3) {
        xs.push(start.x);
    }
    if !xs.iter().any(|&v| (v - goal.x).abs() < 1e-3) {
        xs.push(goal.x);
    }
    if !ys.iter().any(|&v| (v - start.y).abs() < 1e-3) {
        ys.push(start.y);
    }
    if !ys.iter().any(|&v| (v - goal.y).abs() < 1e-3) {
        ys.push(goal.y);
    }
    xs.sort_by(|a, b| a.total_cmp(b));
    ys.sort_by(|a, b| a.total_cmp(b));

    let sx = xs.iter().position(|&v| (v - start.x).abs() < 1e-3).unwrap();
    let sy = ys.iter().position(|&v| (v - start.y).abs() < 1e-3).unwrap();
    let tx = xs.iter().position(|&v| (v - goal.x).abs() < 1e-3).unwrap();
    let ty = ys.iter().position(|&v| (v - goal.y).abs() < 1e-3).unwrap();

    let nx = xs.len();
    let ny = ys.len();
    let state_count = nx * ny * 2;
    let idx = |ix: usize, iy: usize, dir: u8| -> usize { ((iy * nx) + ix) * 2 + dir as usize };

    let mut dist = vec![f32::INFINITY; state_count];
    let mut prev = vec![usize::MAX; state_count];
    let mut heap = BinaryHeap::new();
    let h = |ix: usize, iy: usize| -> f32 { (xs[ix] - goal.x).abs() + (ys[iy] - goal.y).abs() };

    for dir in [0u8, 1u8] {
        let s_id = idx(sx, sy, dir);
        dist[s_id] = 0.0;
        heap.push(AStarNode {
            f: h(sx, sy),
            g: 0.0,
            ix: sx,
            iy: sy,
            dir,
        });
    }

    const BEND_PENALTY: f32 = 16.0;
    const BODY_PENALTY: f32 = 100_000.0;
    const NET_PENALTY: f32 = 50_000.0;
    const LABEL_PENALTY: f32 = 400.0;
    let mut goal_state = None;
    let mut pops = 0usize;

    while let Some(cur) = heap.pop() {
        pops += 1;
        if pops > 8000 {
            break;
        }
        let cur_id = idx(cur.ix, cur.iy, cur.dir);
        if cur.g > dist[cur_id] + 1e-4 {
            continue;
        }
        if cur.ix == tx && cur.iy == ty {
            goal_state = Some(cur_id);
            break;
        }
        let p_cur = Pos2::new(xs[cur.ix], ys[cur.iy]);
        let neighbors = [
            (cur.ix.checked_sub(1), Some(cur.iy), 0u8),
            ((cur.ix + 1 < nx).then_some(cur.ix + 1), Some(cur.iy), 0u8),
            (Some(cur.ix), cur.iy.checked_sub(1), 1u8),
            (Some(cur.ix), (cur.iy + 1 < ny).then_some(cur.iy + 1), 1u8),
        ];
        for (nix_opt, niy_opt, ndir) in neighbors {
            let (Some(nix), Some(niy)) = (nix_opt, niy_opt) else {
                continue;
            };
            let p_next = Pos2::new(xs[nix], ys[niy]);
            let step = (p_next - p_cur).length();
            let b_hits = segment_hit_count(p_cur, p_next, body_rects);
            let l_hits = segment_hit_count(p_cur, p_next, label_rects);
            let net_hit = occ.segment_conflicts(p_cur, p_next, my_net);
            let trunk_hit = trunk.is_some_and(|t| segment_crosses_trunk(p_cur, p_next, t));
            let bend = if ndir != cur.dir { BEND_PENALTY } else { 0.0 };
            let mut penalty = 0.0;
            if b_hits > 0 {
                penalty += BODY_PENALTY * b_hits as f32 + step * 50.0;
            }
            if net_hit {
                penalty += NET_PENALTY + step * 25.0;
            }
            if trunk_hit {
                penalty += NET_PENALTY;
            }
            if l_hits > 0 {
                penalty += LABEL_PENALTY * l_hits as f32;
            }
            let ng = cur.g + step + bend + penalty;
            let nid = idx(nix, niy, ndir);
            if ng < dist[nid] {
                dist[nid] = ng;
                prev[nid] = cur_id;
                heap.push(AStarNode {
                    f: ng + h(nix, niy),
                    g: ng,
                    ix: nix,
                    iy: niy,
                    dir: ndir,
                });
            }
        }
    }

    if let Some(mut sid) = goal_state {
        let mut pts = Vec::new();
        while sid != usize::MAX {
            let cell = sid / 2;
            let ix = cell % nx;
            let iy = cell / nx;
            pts.push(Pos2::new(xs[ix], ys[iy]));
            sid = prev[sid];
        }
        pts.reverse();
        return simplify_orthogonal(pts);
    }

    // Fallback: free U-channel lane below `low_y`.
    for k in 0..24 {
        let y_ch = low_y + k as f32 * LANE_STEP;
        let cand = vec![
            start,
            Pos2::new(start.x, y_ch),
            Pos2::new(goal.x, y_ch),
            goal,
        ];
        if !occ.polyline_conflicts(&cand, my_net) {
            return simplify_orthogonal(cand);
        }
    }
    simplify_orthogonal(vec![
        start,
        Pos2::new(start.x, low_y),
        Pos2::new(goal.x, low_y),
        goal,
    ])
}

fn push_clean_segments(
    segments: &mut Vec<[Pos2; 2]>,
    segment_dsts: &mut Vec<Option<usize>>,
    pts: Vec<Pos2>,
    dst_idx: Option<usize>,
) {
    let pts = simplify_orthogonal(pts);
    for w in pts.windows(2) {
        if (w[1] - w[0]).length_sq() >= 1e-4 {
            segments.push([w[0], w[1]]);
            segment_dsts.push(dst_idx);
        }
    }
}

/// Computes every T- and +-junction (degree >= 3) on an orthogonal multi-destination net
/// so secondary splits get junction dots just like the primary split.
fn compute_branch_dots(
    segments: &[[Pos2; 2]],
    src: Pos2,
    ends: &[Pos2],
    preferred_first: Pos2,
) -> Vec<Pos2> {
    let mut xs = Vec::with_capacity(segments.len() * 2);
    let mut ys = Vec::with_capacity(segments.len() * 2);
    for &[a, b] in segments {
        if (b - a).length_sq() < 1e-4 {
            continue;
        }
        xs.push(a.x);
        xs.push(b.x);
        ys.push(a.y);
        ys.push(b.y);
    }
    dedup_sorted(&mut xs, 0.25);
    dedup_sorted(&mut ys, 0.25);
    let nx = xs.len();
    let ny = ys.len();
    if nx == 0 || ny == 0 {
        return vec![preferred_first];
    }
    let nearest = |vals: &[f32], target: f32| -> usize {
        vals.iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| (*a - target).abs().total_cmp(&(*b - target).abs()))
            .map_or(0, |(i, _)| i)
    };
    const LEFT: u8 = 1;
    const RIGHT: u8 = 2;
    const UP: u8 = 4;
    const DOWN: u8 = 8;
    let mut mask = vec![0u8; nx * ny];
    for &[a, b] in segments {
        if (b - a).length_sq() < 1e-4 {
            continue;
        }
        if (a.y - b.y).abs() <= 1e-3 {
            let iy = nearest(&ys, (a.y + b.y) * 0.5);
            let ix_a = nearest(&xs, a.x);
            let ix_b = nearest(&xs, b.x);
            let (ix0, ix1) = (ix_a.min(ix_b), ix_a.max(ix_b));
            for ix in ix0..ix1 {
                mask[iy * nx + ix] |= RIGHT;
                mask[iy * nx + (ix + 1)] |= LEFT;
            }
        } else if (a.x - b.x).abs() <= 1e-3 {
            let ix = nearest(&xs, (a.x + b.x) * 0.5);
            let iy_a = nearest(&ys, a.y);
            let iy_b = nearest(&ys, b.y);
            let (iy0, iy1) = (iy_a.min(iy_b), iy_a.max(iy_b));
            for iy in iy0..iy1 {
                mask[iy * nx + ix] |= DOWN;
                mask[(iy + 1) * nx + ix] |= UP;
            }
        }
    }
    let mut dots = Vec::new();
    for iy in 0..ny {
        for ix in 0..nx {
            if mask[iy * nx + ix].count_ones() >= 3 {
                let p = Pos2::new(xs[ix], ys[iy]);
                if (p - src).length() < 1.0 || ends.iter().any(|&e| (p - e).length() < 1.0) {
                    continue;
                }
                dots.push(p);
            }
        }
    }
    if dots.is_empty() {
        dots.push(preferred_first);
    } else if let Some(pos) = dots
        .iter()
        .position(|&p| (p - preferred_first).length() <= 1.0)
    {
        dots.swap(0, pos);
    }
    dots
}

fn route_with(
    d: &Diagram,
    obstacles: &[BlockObstacle],
    line: &Line,
    net_id: usize,
    rect_fn: &impl Fn(usize) -> Rect,
    occ: &mut OccupiedNets,
) -> Option<Route> {
    let (src, src_dir) = port_geom_with(d, line.src, rect_fn)?;
    let end_geoms: Vec<(Pos2, PortDir)> = line
        .dsts
        .iter()
        .filter_map(|&p| port_geom_with(d, p, rect_fn))
        .collect();
    let ends: Vec<Pos2> = end_geoms.iter().map(|&(p, _)| p).collect();
    let end_dirs: Vec<PortDir> = end_geoms.iter().map(|&(_, dir)| dir).collect();
    if ends.is_empty() {
        let route = Route {
            segments: vec![[src, src + src_dir.unit() * PORT_STUB]],
            segment_dsts: vec![None],
            branch: None,
            branches: Vec::new(),
            ends,
            end_dirs,
        };
        occ.record_route(net_id, &route);
        return Some(route);
    }

    let mut body_rects: Vec<Rect> = Vec::with_capacity(obstacles.len());
    let mut label_rects: Vec<Rect> = Vec::with_capacity(obstacles.len());
    for o in obstacles {
        body_rects.push(o.body_padded);
        if let Some(lbl) = o.label {
            label_rects.push(lbl);
        }
    }

    let src_obs = obstacles.iter().find(|o| o.block == line.src.block);
    let src_out = src_stub_point(src, src_dir, line.src, obstacles);

    let mut segments = Vec::new();
    let mut segment_dsts = Vec::new();

    if ends.len() == 1 {
        let end = ends[0];
        let dst_dir = end_dirs[0];
        let dst_port = line.dsts[0];
        let dst_obs = obstacles.iter().find(|o| o.block == dst_port.block);
        let dst_in = dst_stub_point(end, dst_dir, dst_port, obstacles);
        let mut pts = vec![src];
        if (src_out - src).length_sq() >= 1e-4 {
            pts.push(src_out);
        }
        let middle = route_orthogonal_between(
            src_out,
            dst_in,
            src_dir,
            dst_dir,
            &body_rects,
            &label_rects,
            src_obs,
            dst_obs,
            None,
            net_id,
            occ,
        );
        pts.extend(middle);
        pts.push(end);
        push_clean_segments(&mut segments, &mut segment_dsts, pts, Some(0));
        let route = Route {
            segments,
            segment_dsts,
            branch: None,
            branches: Vec::new(),
            ends,
            end_dirs,
        };
        occ.record_route(net_id, &route);
        return Some(route);
    }

    // Multi-destination (branched) line: pick a branch knee along `src_dir`
    // that stays clear of obstacles and of every already-routed net.
    let mut knee_cands: Vec<Pos2> = Vec::new();
    if line.src.kind == PortKind::Outport {
        match src_dir {
            PortDir::Right => {
                let nearest_fwd = ends
                    .iter()
                    .filter(|e| e.x > src.x + 24.0)
                    .map(|e| e.x)
                    .fold(f32::INFINITY, f32::min);
                if nearest_fwd.is_finite() {
                    let mid = (src.x + nearest_fwd) * 0.5;
                    knee_cands.push(Pos2::new(mid, src.y));
                    for k in 1..=4 {
                        let d = k as f32 * LANE_STEP;
                        if mid - d >= src_out.x {
                            knee_cands.push(Pos2::new(mid - d, src.y));
                        }
                        if mid + d <= nearest_fwd - PORT_STUB {
                            knee_cands.push(Pos2::new(mid + d, src.y));
                        }
                    }
                }
                knee_cands.push(src_out);
                for k in 1..=6 {
                    knee_cands.push(Pos2::new(src_out.x + k as f32 * LANE_STEP, src.y));
                }
            }
            PortDir::Left => {
                let nearest_fwd = ends
                    .iter()
                    .filter(|e| e.x < src.x - 24.0)
                    .map(|e| e.x)
                    .fold(f32::NEG_INFINITY, f32::max);
                if nearest_fwd.is_finite() {
                    let mid = (src.x + nearest_fwd) * 0.5;
                    knee_cands.push(Pos2::new(mid, src.y));
                    for k in 1..=4 {
                        let d = k as f32 * LANE_STEP;
                        if mid + d <= src_out.x {
                            knee_cands.push(Pos2::new(mid + d, src.y));
                        }
                        if mid - d >= nearest_fwd + PORT_STUB {
                            knee_cands.push(Pos2::new(mid - d, src.y));
                        }
                    }
                }
                knee_cands.push(src_out);
                for k in 1..=6 {
                    knee_cands.push(Pos2::new(src_out.x - k as f32 * LANE_STEP, src.y));
                }
            }
            _ => knee_cands.push(src_out),
        }
    } else {
        knee_cands.push(src_out);
    }
    let has_down_branch = ends.iter().any(|e| e.y > src.y + 4.0);
    let knee_valid = |cand: Pos2| {
        segment_hit_count(src_out, cand, &body_rects) == 0
            && !occ.point_conflicts(cand, net_id)
            && !occ.segment_conflicts(src_out, cand, net_id)
    };
    let knee = if has_down_branch {
        knee_cands
            .iter()
            .copied()
            .find(|&cand| {
                knee_valid(cand)
                    && segment_hit_count(cand, Pos2::new(cand.x, cand.y + 44.0), &label_rects) == 0
            })
            .or_else(|| knee_cands.iter().copied().find(|&cand| knee_valid(cand)))
            .unwrap_or(src_out)
    } else {
        knee_cands
            .into_iter()
            .find(|&cand| knee_valid(cand))
            .unwrap_or(src_out)
    };
    push_clean_segments(&mut segments, &mut segment_dsts, vec![src, knee], None);

    for (k, ((&end, &dst_dir), &dst_port)) in ends.iter().zip(&end_dirs).zip(&line.dsts).enumerate()
    {
        let dst_obs = obstacles.iter().find(|o| o.block == dst_port.block);
        let dst_in = dst_stub_point(end, dst_dir, dst_port, obstacles);
        let mut pts = route_orthogonal_between(
            knee,
            dst_in,
            src_dir,
            dst_dir,
            &body_rects,
            &label_rects,
            src_obs,
            dst_obs,
            Some([src, knee]),
            net_id,
            occ,
        );
        pts.push(end);
        push_clean_segments(&mut segments, &mut segment_dsts, pts, Some(k));
    }

    let branches = compute_branch_dots(&segments, src, &ends, knee);
    let route = Route {
        segments,
        segment_dsts,
        branch: branches.first().copied(),
        branches,
        ends,
        end_dirs,
    };
    occ.record_route(net_id, &route);
    Some(route)
}

/// Routes every line in `lines` jointly so distinct nets claim separate lanes,
/// avoid collinear overlapping runs, and stay clear of other nets' branch dots.
pub fn route_system(
    d: &Diagram,
    blocks: &[usize],
    lines: &[usize],
    rect_fn: &impl Fn(usize) -> Rect,
) -> Vec<(usize, Route)> {
    let obstacles = build_obstacles(d, blocks, rect_fn);
    let mut order: Vec<(usize, bool, i32)> = lines
        .iter()
        .copied()
        .map(|l| {
            let line = &d.lines[l];
            let branched = line.dsts.len() > 1;
            let span = port_geom_with(d, line.src, rect_fn)
                .map(|(s, _)| {
                    line.dsts
                        .iter()
                        .filter_map(|&p| port_geom_with(d, p, rect_fn))
                        .map(|(e, _)| ((e.x - s.x).abs() + (e.y - s.y).abs()) as i32)
                        .min()
                        .unwrap_or(0)
                })
                .unwrap_or(0);
            (l, branched, span)
        })
        .collect();
    // Route short single-destination nets first so direct horizontal links keep
    // straight tracks and longer / branched nets stack cleanly onto offset lanes.
    order.sort_by_key(|&(l, branched, span)| (branched, span, l));

    let mut occ = OccupiedNets::default();
    let mut routed: Vec<(usize, Route)> = Vec::with_capacity(lines.len());
    for (l, _, _) in order {
        if let Some(r) = route_with(d, &obstacles, &d.lines[l], l, rect_fn, &mut occ) {
            routed.push((l, r));
        }
    }
    routed.sort_by_key(|&(l, _)| l);
    routed
}

/// Whether `line` is a leftover direct `Inport -> Outport` template line inside
/// a Variant Subsystem (`parent`), which variant compilation ignores.
fn is_variant_passthrough_line(d: &Diagram, parent: &str, line: &Line) -> bool {
    if parent.is_empty() {
        return false;
    }
    let Some(vs_idx) = d.subsystem_at(parent) else {
        return false;
    };
    if !is_variant_subsystem(&d.blocks[vs_idx]) {
        return false;
    }
    let src_is_inport = d
        .blocks
        .get(line.src.block)
        .is_some_and(|b| b.parent == parent && b.block_type == "Inport");
    src_is_inport
        && !line.dsts.is_empty()
        && line.dsts.iter().all(|dst| {
            d.blocks
                .get(dst.block)
                .is_some_and(|b| b.parent == parent && b.block_type == "Outport")
        })
}

/// Lines of the system at `parent` (their source block is in it), omitting
/// leftover `In1 -> Out1` template pass-through wires inside Variant Subsystems.
pub fn system_lines(d: &Diagram, parent: &str) -> Vec<usize> {
    (0..d.lines.len())
        .filter(|&l| {
            d.blocks
                .get(d.lines[l].src.block)
                .is_some_and(|b| b.parent == parent)
                && !is_variant_passthrough_line(d, parent, &d.lines[l])
        })
        .collect()
}

/// Bounding box of the blocks as drawn (auto-layout included), in model pixels.
pub fn bounds(d: &Diagram, blocks: &[usize]) -> Option<Rect> {
    layout_rects(d, blocks)
        .into_iter()
        .reduce(|a, b| a.union(b))
}

/// The topmost block under the model point `p`. Paint draws `blocks` in
/// order, so the last one is on top and is tested first. Hit rectangles are
/// the displayed rectangles.
pub fn block_at(d: &Diagram, blocks: &[usize], p: [f64; 2]) -> Option<usize> {
    let p = Pos2::new(p[0] as f32, p[1] as f32);
    let rects = layout_rects(d, blocks);
    blocks
        .iter()
        .enumerate()
        .rev()
        .find(|&(local, _)| rects[local].expand(2.).contains(p))
        .map(|(_, &i)| i)
}

/// Screen position of port `p` (with cascade included).
#[cfg(test)]
pub fn port_screen_pos(
    origin: Pos2,
    camera: &Camera,
    d: &Diagram,
    blocks: &[usize],
    p: PortRef,
) -> Option<Pos2> {
    if p.block >= d.blocks.len() {
        return None;
    }
    let r = shown_rect(d, blocks, p.block);
    let (q, _) = port_geom_in(d, p.block, r, p.kind, p.port);
    Some(camera.to_screen(origin, [q.x as f64, q.y as f64]))
}

/// Model position of port `p` (with cascade included).
pub fn port_model_pos(d: &Diagram, blocks: &[usize], p: PortRef) -> Option<Pos2> {
    if p.block >= d.blocks.len() {
        return None;
    }
    let r = shown_rect(d, blocks, p.block);
    Some(port_geom_in(d, p.block, r, p.kind, p.port).0)
}

/// Filter for [`port_at`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortFilter {
    /// Output and State ports (sources for starting a wire).
    Sources,
    /// Input ports (destinations for dropping a wire).
    Inputs,
}

/// Closest matching port within hit radius of `screen`.
pub fn port_at(
    origin: Pos2,
    camera: &Camera,
    d: &Diagram,
    blocks: &[usize],
    screen: Pos2,
    filter: PortFilter,
) -> Option<PortRef> {
    let to = |q: Pos2| camera.to_screen(origin, [q.x as f64, q.y as f64]);
    let radius = match filter {
        PortFilter::Sources => 7.5,
        PortFilter::Inputs => 10.0,
    };
    let rects = layout_rects(d, blocks);
    let mut best: Option<(f32, PortRef)> = None;
    for (local, &i) in blocks.iter().enumerate().rev() {
        let b = &d.blocks[i];
        let shown = rects[local];
        let screen_rect = Rect::from_min_max(to(shown.min), to(shown.max));
        let (inputs, outputs, state) = port_counts(b);
        let kinds: &[(PortKind, usize)] = match filter {
            PortFilter::Sources => &[(PortKind::Outport, outputs), (PortKind::State, state)],
            PortFilter::Inputs => &[(PortKind::Inport, inputs)],
        };
        for &(kind, n) in kinds {
            for k in 1..=n {
                let (pt, dir) = port_geom_in(d, i, shown, kind, k);
                let c = to(pt);
                let dist = (screen - c).length();
                if dist > radius {
                    continue;
                }
                // Keep source hit zone on/outside the edge so dragging the
                // interior of a block still moves it.
                if filter == PortFilter::Sources {
                    let inside_ok = match dir {
                        PortDir::Right => {
                            screen.x >= screen_rect.right() - (screen_rect.width() * 0.25).min(6.)
                        }
                        PortDir::Left => {
                            screen.x <= screen_rect.left() + (screen_rect.width() * 0.25).min(6.)
                        }
                        PortDir::Down => {
                            screen.y >= screen_rect.bottom() - (screen_rect.height() * 0.25).min(6.)
                        }
                        PortDir::Up => {
                            screen.y <= screen_rect.top() + (screen_rect.height() * 0.25).min(6.)
                        }
                    };
                    if !inside_ok {
                        continue;
                    }
                }
                if best.is_none_or(|(d_best, _)| dist < d_best) {
                    best = Some((
                        dist,
                        PortRef {
                            block: i,
                            port: k,
                            kind,
                        },
                    ));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Result of hitting a signal line segment on the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineHit {
    pub line: usize,
    pub src: PortRef,
    /// `Some(dst)` when a specific branch was hit (or the line has 1 destination);
    /// `None` when the shared trunk of a branched line was hit.
    pub dst: Option<PortRef>,
    /// Closest point on the hit segment, in model coordinates.
    pub model_point: Pos2,
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> (f32, f32) {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq <= 1e-6 {
        return ((p - a).length(), 0.);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0., 1.);
    let proj = a + ab * t;
    ((p - proj).length(), t)
}

/// Closest line segment within 6 screen points of `screen`.
pub fn line_at(
    origin: Pos2,
    camera: &Camera,
    d: &Diagram,
    blocks: &[usize],
    lines: &[usize],
    screen: Pos2,
) -> Option<LineHit> {
    let to = |q: Pos2| camera.to_screen(origin, [q.x as f64, q.y as f64]);
    let rects = layout_rects(d, blocks);
    let rect_fn = |i: usize| {
        blocks
            .iter()
            .position(|&bi| bi == i)
            .map_or_else(|| block_rect(&d.blocks[i]), |local| rects[local])
    };
    let routed = route_system(d, blocks, lines, &rect_fn);
    let mut best: Option<(f32, LineHit)> = None;
    for (l, r) in &routed {
        let line = &d.lines[*l];
        for (&[a, b], &dst_idx) in r.segments.iter().zip(&r.segment_dsts) {
            let (dist, t) = dist_to_segment(screen, to(a), to(b));
            if dist <= 6.0 && best.is_none_or(|(d_best, _)| dist < d_best) {
                let model_point = Pos2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
                best = Some((
                    dist,
                    LineHit {
                        line: *l,
                        src: line.src,
                        dst: dst_idx.and_then(|k| line.dsts.get(k).copied()),
                        model_point,
                    },
                ));
            }
        }
    }
    best.map(|(_, hit)| hit)
}

/// Whether `b` shows its name label below the block rectangle.
pub fn shows_name(b: &BlockRec) -> bool {
    b.attrs
        .iter()
        .find(|(k, _)| k == "ShowName")
        .is_none_or(|(_, v)| v != "off")
}

/// Places a block's name label below `block_rect`, shifting horizontally or
/// flipping above when the centred default would overlap another block body.
pub fn place_block_label(
    block_rect: Rect,
    label_size: Vec2,
    other_blocks: &[Rect],
    zoom: f32,
) -> Pos2 {
    let gap_y = 2.0;
    let backing_pad = Vec2::new(2.0, 1.0);
    let block_clear = (1.5 * zoom).clamp(1.0, 3.0);
    let is_clear = |pos: Pos2| -> bool {
        let backing = Rect::from_min_size(pos, label_size).expand2(backing_pad);
        other_blocks
            .iter()
            .all(|&ob| !backing.intersects(ob.expand(block_clear)))
    };
    let attached_x =
        |x: f32| -> bool { x <= block_rect.right() && x + label_size.x >= block_rect.left() };
    let try_row = |y: f32| -> Option<Pos2> {
        let center_x = block_rect.center().x - label_size.x * 0.5;
        let centered = Pos2::new(center_x, y);
        if is_clear(centered) {
            return Some(centered);
        }
        let row_top = y - backing_pad.y;
        let row_bot = y + label_size.y + backing_pad.y;
        let mut xs: Vec<f32> = Vec::new();
        for &ob in other_blocks {
            let expanded = ob.expand(block_clear);
            if expanded.bottom() < row_top || expanded.top() > row_bot {
                continue;
            }
            xs.push(expanded.left() - backing_pad.x - label_size.x);
            xs.push(expanded.right() + backing_pad.x);
        }
        xs.sort_by(|a, b| (a - center_x).abs().total_cmp(&(b - center_x).abs()));
        for x in xs {
            if attached_x(x) && is_clear(Pos2::new(x, y)) {
                return Some(Pos2::new(x, y));
            }
        }
        None
    };

    let below_y = block_rect.bottom() + gap_y;
    if let Some(p) = try_row(below_y) {
        return p;
    }
    let above_y = block_rect.top() - gap_y - label_size.y;
    if let Some(p) = try_row(above_y) {
        return p;
    }
    Pos2::new(block_rect.center().x - label_size.x * 0.5, below_y)
}

/// Topmost block whose visible name label contains `screen`.
pub fn label_at(
    ui: &egui::Ui,
    origin: Pos2,
    camera: &Camera,
    d: &Diagram,
    blocks: &[usize],
    screen: Pos2,
) -> Option<usize> {
    if camera.zoom < 0.3 {
        return None;
    }
    let to = |q: Pos2| camera.to_screen(origin, [q.x as f64, q.y as f64]);
    let rects = layout_rects(d, blocks);
    let screen_rects: Vec<Rect> = rects
        .iter()
        .map(|shown| Rect::from_min_max(to(shown.min), to(shown.max)))
        .collect();
    let font = egui::FontId::proportional((tokens::BODY * camera.zoom).clamp(6., 24.));
    let mut others = Vec::with_capacity(screen_rects.len().saturating_sub(1));
    for (local, &i) in blocks.iter().enumerate().rev() {
        let b = &d.blocks[i];
        if !shows_name(b) {
            continue;
        }
        let rect = screen_rects[local];
        others.clear();
        for (j, &r) in screen_rects.iter().enumerate() {
            if j != local {
                others.push(r);
            }
        }
        let galley = ui
            .painter()
            .layout_no_wrap(b.name.clone(), font.clone(), Color32::WHITE);
        let size = galley.size().max(Vec2::new(24., 12.));
        let pos = place_block_label(rect, size, &others, camera.zoom);
        if Rect::from_min_size(pos, size).expand(2.).contains(screen) {
            return Some(i);
        }
    }
    None
}

/// Blocks in `blocks` whose displayed screen rectangle intersects `selection`.
pub fn blocks_in_screen_rect(
    origin: Pos2,
    camera: &Camera,
    d: &Diagram,
    blocks: &[usize],
    selection: Rect,
) -> Vec<usize> {
    let to = |q: Pos2| camera.to_screen(origin, [q.x as f64, q.y as f64]);
    let rects = layout_rects(d, blocks);
    blocks
        .iter()
        .enumerate()
        .filter(|&(local, _)| {
            let shown = rects[local];
            let rect = Rect::from_min_max(to(shown.min), to(shown.max));
            rect.intersects(selection)
        })
        .map(|(_, &i)| i)
        .collect()
}

/// Visual editing overlays drawn on top of the diagram.
#[derive(Default)]
pub struct PaintOverlay<'a> {
    pub selected_blocks: &'a [usize],
    pub selected_branches: &'a [(PortRef, PortRef)],
    /// Source port of a signal line highlighted from the Logged Signals panel or context menu.
    pub highlighted_line_src: Option<PortRef>,
    /// Live snapped positions of blocks currently being dragged.
    pub drag_positions: &'a [(usize, [f64; 4])],
    /// Screen-space rubber-band rectangle.
    pub rubber_band: Option<Rect>,
    /// Model-space `(start, end, snapped_target_port)` for a wire being dragged.
    pub wire_preview: Option<(Pos2, Pos2, Option<Pos2>)>,
    /// Block currently showing an inline rename editor (suppresses static label).
    pub renaming: Option<usize>,
    /// Live-run Manual Switch overrides `(block_handle_bits, is_top)`.
    pub live_switches: &'a [(u64, bool)],
    /// Blocks named in a run error, highlighted with a red outline.
    pub error_blocks: &'a [usize],
    /// Blocks named in a run warning (e.g. algebraic loop), highlighted in amber.
    pub warning_blocks: &'a [usize],
    /// Inactive variant-choice blocks inside a Variant Subsystem, drawn dimmed.
    pub inactive_blocks: &'a [usize],
    /// Base workspace variables used to resolve active Variant Subsystem labels.
    pub base_vars: Option<&'a BTreeMap<String, matrust::Array>>,
    /// Port currently hovered by the pointer (enlarged + accented).
    pub hovered_port: Option<PortRef>,
}

/// The label under a block: its library mask type, user mask type, or block type.
pub fn type_label(b: &BlockRec) -> &str {
    if !b.mask_type.is_empty() {
        &b.mask_type
    } else if is_user_masked(b)
        && let Some(mt) = b.param("MaskType").map(str::trim).filter(|s| !s.is_empty())
    {
        mt
    } else {
        &b.block_type
    }
}

fn short_param<'a>(b: &'a BlockRec, param: &str, max_chars: usize) -> Option<&'a str> {
    let val = b.param(param)?.trim();
    if val.is_empty() || val.contains('\n') || val.contains('\r') || val.chars().count() > max_chars
    {
        return None;
    }
    Some(val)
}

fn param_value<'a>(b: &'a BlockRec, param: &str) -> Option<&'a str> {
    let val = b.param(param)?.trim();
    if val.is_empty() || val.contains('\n') || val.contains('\r') {
        return None;
    }
    Some(val)
}

fn sum_signs_label(b: &BlockRec) -> String {
    let raw = b.param("Inputs").unwrap_or("++").trim();
    let signs: String = raw.chars().filter(|&c| c == '+' || c == '-').collect();
    if signs.is_empty() {
        "+".to_string()
    } else {
        signs
    }
}

/// Referenced model name for a `ModelReference` block (extension stripped).
pub fn referenced_model_name(b: &BlockRec) -> Option<String> {
    if b.block_type != "ModelReference" {
        return None;
    }
    let raw = b
        .param("ModelName")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| b.param("ModelNameDialog").filter(|s| !s.trim().is_empty()))?
        .trim();
    let stripped = raw
        .strip_suffix(".slx")
        .or_else(|| raw.strip_suffix(".mdl"))
        .or_else(|| raw.strip_suffix(".mrsim"))
        .unwrap_or(raw);
    (!stripped.is_empty()).then(|| stripped.to_string())
}

/// Compact label painted inside a block's body rectangle: shows the key value
/// when short (Gain value, Constant value, Inport/Outport port number, Sum
/// signs, Enumerated Constant member, Model name) and compact symbols for
/// standard blocks so text stays readable inside the box.
pub fn body_label(b: &BlockRec) -> Cow<'_, str> {
    let raw = type_label(b);
    match raw {
        "Gain" => Cow::Borrowed(param_value(b, "Gain").unwrap_or("Gain")),
        "Bias" => Cow::Borrowed(param_value(b, "Bias").unwrap_or("Bias")),
        "Constant" => Cow::Borrowed(param_value(b, "Value").unwrap_or("Const")),
        "Inport" => Cow::Borrowed(short_param(b, "Port", 4).unwrap_or("In")),
        "Outport" => Cow::Borrowed(short_param(b, "Port", 4).unwrap_or("Out")),
        "Sum" => Cow::Owned(sum_signs_label(b)),
        "Enumerated Constant" => {
            if let Some(val) = b.param("Value").map(str::trim).filter(|s| !s.is_empty()) {
                let short = val.rsplit_once('.').map_or(val, |(_, member)| member);
                Cow::Borrowed(short)
            } else {
                Cow::Borrowed("Enum")
            }
        }
        "ModelReference" => referenced_model_name(b)
            .map(Cow::Owned)
            .unwrap_or(Cow::Borrowed("Model")),
        "Integrator" => Cow::Borrowed("1/s"),
        "DiscreteIntegrator" => Cow::Borrowed("1/z"),
        "UnitDelay" => Cow::Borrowed("1/z"),
        "Delay" => Cow::Borrowed("z^-n"),
        "Derivative" => Cow::Borrowed("du/dt"),
        "TransferFcn" => Cow::Borrowed("H(s)"),
        "DiscreteTransferFcn" => Cow::Borrowed("H(z)"),
        "DiscreteFilter" => Cow::Borrowed("F(z)"),
        "StateSpace" => Cow::Borrowed("SS"),
        "ZeroPole" => Cow::Borrowed("ZPK"),
        "RateTransition" => Cow::Borrowed("RT"),
        "EnablePort" => Cow::Borrowed("En"),
        "TriggerPort" => Cow::Borrowed("Trig"),
        "DiscretePulseGenerator" => Cow::Borrowed("Pulse"),
        "ToWorkspace" => Cow::Borrowed("ToWS"),
        "FromWorkspace" => Cow::Borrowed("FromWS"),
        "Terminator" => Cow::Borrowed("Term"),
        "Ground" => Cow::Borrowed("Gnd"),
        "Product" => Cow::Borrowed("\u{d7}"),
        "Saturation" => Cow::Borrowed("Sat"),
        "SubSystem" => {
            if is_user_masked(b) {
                Cow::Borrowed("Mask")
            } else if is_variant_subsystem(b) {
                Cow::Borrowed("Variant")
            } else {
                Cow::Borrowed("Sub")
            }
        }
        "PID 1dof" | "PID 2dof" => Cow::Borrowed("PID"),
        "RelationalOperator" => Cow::Borrowed("RelOp"),
        "BusCreator" | "BusSelector" => Cow::Borrowed("Bus"),
        "SignalGenerator" => Cow::Borrowed("Sig"),
        "SineWave" => Cow::Borrowed("Sin"),
        _ => Cow::Borrowed(raw),
    }
}

/// A polynomial as a block shows it, from the text of a coefficient vector:
/// `[0.197 1]` gives "0.197s+1" and `[tau 1]` gives "tau.s+1"; a vector that
/// is a variable, `num`, gives "num(s)". None for anything longer.
fn polynomial_text(value: &str, var: char) -> Option<String> {
    let value = value.trim();
    let is_name = |t: &str| {
        t.starts_with(|c: char| c.is_ascii_alphabetic())
            && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if is_name(value) {
        return Some(format!("{value}({var})"));
    }
    let inner = match value.strip_prefix('[') {
        Some(rest) => rest.strip_suffix(']')?,
        None => value,
    };
    let terms: Vec<&str> = inner
        .split([' ', ',', '\t'])
        .filter(|t| !t.is_empty())
        .collect();
    let mut text = String::new();
    for (i, term) in terms.iter().enumerate() {
        let number = term.parse::<f64>().ok().filter(|v| v.is_finite());
        if number.is_none() && !is_name(term) {
            return None;
        }
        if number == Some(0.) && terms.len() > 1 {
            continue;
        }
        let power = terms.len() - 1 - i;
        let (negative, size) = match term.strip_prefix(['-', '+']) {
            Some(size) => (term.starts_with('-'), size),
            None => (false, *term),
        };
        if negative {
            text.push('-');
        } else if !text.is_empty() {
            text.push('+');
        }
        if power == 0 {
            text.push_str(size);
            continue;
        }
        if number.is_none() {
            text.push_str(size);
            text.push('.');
        } else if number.map(f64::abs) != Some(1.) {
            text.push_str(size);
        }
        text.push(var);
        if power > 1 {
            for digit in power.to_string().chars() {
                text.push(match digit {
                    '0' => '\u{2070}',
                    '1' => '\u{b9}',
                    '2' => '\u{b2}',
                    '3' => '\u{b3}',
                    // U+2074 to U+2079 stand for 4 to 9.
                    d => char::from_u32(0x2070 + d as u32 - '0' as u32)?,
                });
            }
        }
    }
    if text.is_empty() {
        text.push('0');
    }
    Some(text)
}

/// Numerator and denominator that a transfer function block shows.
pub fn fraction_label(b: &BlockRec) -> Option<[String; 2]> {
    let var = match type_label(b) {
        "TransferFcn" => 's',
        "DiscreteTransferFcn" => 'z',
        _ => return None,
    };
    Some([
        polynomial_text(b.param("Numerator")?, var)?,
        polynomial_text(b.param("Denominator")?, var)?,
    ])
}

/// Draws `parts` as a fraction in the middle of `inner`; false, and nothing
/// drawn, when it does not fit at a readable size.
fn paint_fraction(
    painter: &egui::Painter,
    parts: &[String; 2],
    inner: Rect,
    zoom: f32,
    color: Color32,
) -> bool {
    let min_size = body_font_min(zoom);
    let gap = (1.5 * zoom).clamp(1., 3.);
    let layout = |size: f32| {
        parts
            .each_ref()
            .map(|t| painter.layout_no_wrap(t.clone(), egui::FontId::proportional(size), color))
    };
    let extent = |g: &[std::sync::Arc<egui::Galley>; 2]| {
        Vec2::new(
            g[0].size().x.max(g[1].size().x),
            g[0].size().y + g[1].size().y + 2. * gap,
        )
    };
    let mut size = (tokens::BODY * 0.9 * zoom).clamp(min_size, 20.);
    let mut galleys = layout(size);
    let full = extent(&galleys);
    let scale = (inner.width() / full.x).min(inner.height() / full.y);
    if scale < 1. {
        size = (size * scale).max(min_size);
        galleys = layout(size);
    }
    let used = extent(&galleys);
    if used.x > inner.width() + 0.5 || used.y > inner.height() + 0.5 {
        return false;
    }
    let centre = inner.center();
    let bar = centre.y - used.y * 0.5 + galleys[0].size().y + gap;
    let [top, bottom] = galleys;
    painter.line_segment(
        [
            Pos2::new(centre.x - used.x * 0.5, bar),
            Pos2::new(centre.x + used.x * 0.5, bar),
        ],
        Stroke::new(1., color),
    );
    painter.galley(
        Pos2::new(centre.x - top.size().x * 0.5, bar - gap - top.size().y),
        top,
        color,
    );
    painter.galley(
        Pos2::new(centre.x - bottom.size().x * 0.5, bar + gap),
        bottom,
        color,
    );
    true
}

/// Diagram-aware body label: resolves Variant Subsystem active choice names in
/// addition to [`body_label`].
pub fn body_label_in<'a>(
    d: &'a Diagram,
    block_idx: usize,
    base_vars: Option<&BTreeMap<String, matrust::Array>>,
) -> Cow<'a, str> {
    let b = &d.blocks[block_idx];
    if is_variant_subsystem(b) {
        let empty = BTreeMap::new();
        let vars = base_vars.unwrap_or(&empty);
        if let Some(active) = active_variant_name(d, block_idx, vars) {
            return Cow::Owned(active);
        }
        return Cow::Borrowed("Variant");
    }
    body_label(b)
}

/// Minimum readable body-label font size at `zoom` (never drops below
/// `tokens::CAPTION` at 100% zoom or higher; ellipsizes instead of shrinking
/// to unreadable text).
pub fn body_font_min(zoom: f32) -> f32 {
    if zoom >= 1.0 {
        tokens::CAPTION
    } else {
        (tokens::CAPTION * zoom).max(9.0)
    }
}

/// Inner text box inside a block body, leaving clear horizontal and vertical
/// padding inside the block's border stroke.
pub fn body_inner_rect(rect: Rect, zoom: f32) -> Rect {
    let pad_x = (5.0 * zoom)
        .clamp(4.0, 8.0)
        .min((rect.width() * 0.14).max(2.0));
    let pad_y = (3.0 * zoom)
        .clamp(2.0, 5.0)
        .min((rect.height() * 0.16).max(1.5));
    rect.shrink2(Vec2::new(pad_x, pad_y))
}

/// Lays out `label` to fit inside `inner` at a readable font size (never below
/// [`body_font_min`]), ellipsizing cleanly instead of shrinking below readable size.
fn layout_body_galley(
    painter: &egui::Painter,
    label: &str,
    inner: Rect,
    zoom: f32,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    let min_size = body_font_min(zoom);
    let max_size = (tokens::BODY * 0.9 * zoom)
        .min(inner.height() * 0.85)
        .clamp(min_size, 20.0);
    let try_layout = |size: f32| {
        painter.layout_no_wrap(label.to_string(), egui::FontId::proportional(size), color)
    };
    let galley = try_layout(max_size);
    if galley.size().x <= inner.width() {
        return galley;
    }
    let scaled = (max_size * (inner.width() / galley.size().x.max(1.0))).clamp(min_size, max_size);
    let galley = try_layout(scaled);
    if galley.size().x <= inner.width() {
        return galley;
    }
    let mut job = egui::text::LayoutJob::single_section(
        label.to_string(),
        egui::TextFormat::simple(egui::FontId::proportional(min_size), color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(inner.width());
    painter.layout_job(job)
}

/// What one paint drew (the layout tests read it).
#[derive(Default, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct Painted {
    pub blocks: usize,
    pub lines: usize,
    pub branches: usize,
    pub ports: usize,
    pub highlighted_lines: usize,
    pub error_blocks: usize,
    pub warning_blocks: usize,
    pub dimmed_blocks: usize,
    pub hovered_ports: usize,
}

/// Paints the system together with selection, drag, wire and rubber-band overlays.
pub fn paint_with_overlay(
    ui: &egui::Ui,
    view: Rect,
    camera: &Camera,
    d: &Diagram,
    blocks: &[usize],
    lines: &[usize],
    overlay: &PaintOverlay<'_>,
) -> Painted {
    let p = tokens::palette(ui.ctx());
    let painter = ui.painter_at(view);
    painter.rect_filled(view, 0., p.surface_sunken);
    let origin = view.min;
    let to = |q: Pos2| camera.to_screen(origin, [q.x as f64, q.y as f64]);
    let base_rects = layout_rects(d, blocks);
    let rect_fn = |i: usize| effective_rect_from(d, blocks, &base_rects, i, overlay.drag_positions);
    let zoom = camera.zoom;
    let line_stroke = Stroke::new((1.25 * zoom).clamp(1., 2.), p.text);
    let sel_line_stroke = Stroke::new((2.0 * zoom).clamp(1.5, 3.), p.accent);
    let hl_halo_stroke = Stroke::new((6.0 * zoom).clamp(4.0, 8.0), p.accent.linear_multiply(0.28));
    let hl_line_stroke = Stroke::new((2.5 * zoom).clamp(2.0, 3.5), p.accent);
    let mut painted = Painted::default();
    let routed = route_system(d, blocks, lines, &rect_fn);
    for (l, r) in &routed {
        let line = &d.lines[*l];
        let highlighted = overlay.highlighted_line_src == Some(line.src);
        let all_selected = !line.dsts.is_empty()
            && line
                .dsts
                .iter()
                .all(|&dst| overlay.selected_branches.contains(&(line.src, dst)));
        for (&[a, b], &dst_idx) in r.segments.iter().zip(&r.segment_dsts) {
            let selected = match dst_idx {
                Some(k) => line
                    .dsts
                    .get(k)
                    .is_some_and(|&dst| overlay.selected_branches.contains(&(line.src, dst))),
                None => all_selected,
            };
            let sa = to(a);
            let sb = to(b);
            if (sb - sa).length_sq() < 0.25 {
                continue;
            }
            if highlighted {
                painter.line_segment([sa, sb], hl_halo_stroke);
            }
            let stroke = if highlighted {
                hl_line_stroke
            } else if selected {
                sel_line_stroke
            } else {
                line_stroke
            };
            painter.line_segment([sa, sb], stroke);
        }
        if d.signal(line.src).logged
            && let Some(&[a, b]) = r.segments.first()
        {
            let sa = to(a);
            let sb = to(b);
            let dir = sb - sa;
            let len = dir.length();
            let badge = if len > 1.0 {
                sa + dir * (10.0 * zoom / len).min(0.45)
            } else {
                sa
            };
            painter.circle_filled(badge, (3.0 * zoom).clamp(2.0, 4.0), p.accent);
        }
        for (k, (&end, &end_dir)) in r.ends.iter().zip(&r.end_dirs).enumerate() {
            let e = to(end);
            let s = (4. * zoom).clamp(2., 6.);
            let selected = highlighted
                || line
                    .dsts
                    .get(k)
                    .is_some_and(|&dst| overlay.selected_branches.contains(&(line.src, dst)));
            let fwd = end_dir.unit() * s;
            let perp = Vec2::new(-fwd.y, fwd.x) * 0.6;
            painter.add(egui::Shape::convex_polygon(
                vec![e, e - fwd - perp, e - fwd + perp],
                if selected { p.accent } else { p.text },
                Stroke::NONE,
            ));
        }
        for &b in &r.branches {
            painter.circle_filled(
                to(b),
                (3. * zoom).clamp(2., 4.),
                if highlighted || all_selected {
                    p.accent
                } else {
                    p.text
                },
            );
            painted.branches += 1;
        }
        if highlighted {
            painted.highlighted_lines += 1;
        }
        painted.lines += 1;
    }
    let font = egui::FontId::proportional((tokens::BODY * zoom).clamp(6., 24.));
    let show_text = zoom >= 0.3;
    let screen_rects: Vec<Rect> = blocks
        .iter()
        .map(|&i| {
            let shown = rect_fn(i);
            Rect::from_min_max(to(shown.min), to(shown.max))
        })
        .collect();
    let mut other_screen_rects = Vec::with_capacity(screen_rects.len().saturating_sub(1));
    for (local, &i) in blocks.iter().enumerate() {
        let b = &d.blocks[i];
        let shown = rect_fn(i);
        let rect = screen_rects[local];
        if !rect.intersects(view) {
            continue;
        }
        painted.blocks += 1;
        let sub = opens(d, i);
        let selected = overlay.selected_blocks.contains(&i);
        let is_error = overlay.error_blocks.contains(&i);
        let is_warning = !is_error && overlay.warning_blocks.contains(&i);
        let is_inactive = overlay.inactive_blocks.contains(&i);
        let border = if is_error {
            Stroke::new(2., p.error)
        } else if is_warning {
            Stroke::new(2., p.warning)
        } else if selected {
            Stroke::new(2., p.accent)
        } else if is_inactive {
            Stroke::new(1., p.border)
        } else {
            Stroke::new(if sub { 1.5 } else { 1. }, p.text_muted)
        };
        let fill = if is_inactive {
            p.surface_sunken
        } else {
            p.surface
        };
        painter.rect(rect, 2., fill, border, egui::StrokeKind::Inside);
        if is_error {
            painted.error_blocks += 1;
        } else if is_warning {
            painted.warning_blocks += 1;
        }
        if is_inactive {
            painted.dimmed_blocks += 1;
        }
        if (is_error || is_warning) && selected {
            painter.rect_stroke(
                rect.expand(2.0),
                3.0,
                Stroke::new(1.5, p.accent),
                egui::StrokeKind::Outside,
            );
        }
        let drew_glyph = super::bd_interactive::paint_block_glyph(
            &painter,
            rect,
            b,
            overlay.live_switches,
            zoom,
            p,
        );
        if show_text {
            let body_color = if is_inactive {
                p.text_disabled
            } else {
                p.text_muted
            };
            let name_color = if is_inactive { p.text_disabled } else { p.text };
            if !drew_glyph {
                let inner = body_inner_rect(rect, zoom);
                if inner.width() >= 6.0 && inner.height() >= 6.0 {
                    let clipped = painter.with_clip_rect(inner.intersect(view));
                    let fraction = fraction_label(b)
                        .is_some_and(|f| paint_fraction(&clipped, &f, inner, zoom, body_color));
                    if !fraction {
                        let body = body_label_in(d, i, overlay.base_vars);
                        let galley =
                            layout_body_galley(&painter, body.as_ref(), inner, zoom, body_color);
                        let pos = Pos2::new(
                            inner.center().x - galley.size().x * 0.5,
                            inner.center().y - galley.size().y * 0.5,
                        );
                        clipped.galley(pos, galley, body_color);
                    }
                }
            }
            if shows_name(b) && overlay.renaming != Some(i) {
                other_screen_rects.clear();
                for (j, &r) in screen_rects.iter().enumerate() {
                    if j != local {
                        other_screen_rects.push(r);
                    }
                }
                let galley = painter.layout_no_wrap(b.name.clone(), font.clone(), name_color);
                let pos = place_block_label(rect, galley.size(), &other_screen_rects, zoom);
                let backing = Rect::from_min_size(pos, galley.size()).expand2(Vec2::new(2.0, 1.0));
                painter.rect_filled(backing, 0.0, p.surface_sunken);
                painter.galley(pos, galley, name_color);
            }
        }
        let (inputs, outputs, state) = port_counts(b);
        let base_s = (3.5 * zoom).clamp(2., 5.);
        let hover_s = (5.5 * zoom).clamp(4., 8.5);
        for (kind, n) in [
            (PortKind::Inport, inputs),
            (PortKind::Outport, outputs),
            (PortKind::State, state),
        ] {
            for k in 1..=n {
                let (pt, dir) = port_geom_in(d, i, shown, kind, k);
                let c = to(pt);
                let port_ref = PortRef {
                    block: i,
                    port: k,
                    kind,
                };
                let is_hovered = overlay.hovered_port == Some(port_ref);
                let s = if is_hovered { hover_s } else { base_s };
                let tip = dir.unit() * s;
                let side = Vec2::new(-tip.y, tip.x) * 0.7;
                let base = if kind == PortKind::Inport { c - tip } else { c };
                if is_hovered {
                    painter.circle_stroke(
                        c,
                        (6.5 * zoom).clamp(4.5, 9.0),
                        Stroke::new(1.5, p.accent),
                    );
                    painted.hovered_ports += 1;
                }
                painter.add(egui::Shape::convex_polygon(
                    vec![base + side, base + tip, base - side],
                    if is_hovered {
                        p.accent
                    } else if is_inactive {
                        p.text_disabled
                    } else {
                        port_color(p, kind)
                    },
                    Stroke::NONE,
                ));
                painted.ports += 1;
            }
        }
    }
    if let Some((start, end, snapped)) = overlay.wire_preview {
        let a = to(start);
        let b = to(snapped.unwrap_or(end));
        let mid_x = (a.x + b.x) / 2.;
        let wire_stroke = Stroke::new((1.5 * zoom).clamp(1.25, 2.5), p.accent);
        painter.line_segment([a, Pos2::new(mid_x, a.y)], wire_stroke);
        painter.line_segment([Pos2::new(mid_x, a.y), Pos2::new(mid_x, b.y)], wire_stroke);
        painter.line_segment([Pos2::new(mid_x, b.y), b], wire_stroke);
        if let Some(target) = snapped {
            painter.circle_stroke(
                to(target),
                (5. * zoom).clamp(3., 7.),
                Stroke::new(1.5, p.accent),
            );
        }
    }
    if let Some(band) = overlay.rubber_band {
        painter.rect(
            band,
            0.,
            p.accent.linear_multiply(0.12),
            Stroke::new(1., p.accent),
            egui::StrokeKind::Inside,
        );
    }
    painted
}

fn port_color(p: &tokens::Palette, kind: PortKind) -> Color32 {
    match kind {
        PortKind::State => p.accent,
        _ => p.text_muted,
    }
}
