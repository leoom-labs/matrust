//! Interactive control point selection tool (`cpselect`).
//!
//! Behaviour follows the public MathWorks Image Processing Toolbox `cpselect`
//! reference page (documentation text only). Built on existing graphics
//! primitives (`figure`, `subplot`, `imshow`, `images.roi.Point`, `uicontrol`,
//! `setappdata`/`getappdata`, and the blocking `FigurePointerMode::ControlPoint`
//! protocol) so no new renderer is introduced and preloaded state is testable
//! headless.
use super::image_basic as basic;
use super::{
    DialogReply, DialogRequest, Engine, Execution, FigurePointerMode, FigurePointerRequest, Value,
};
use crate::syntax::{AnonymousFunction, Expr};
use crate::{Array, FunctionHandle, GraphicsHandle, Matrix, ObjectIdentity, Result, StructArray};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const MAX_SESSIONS: usize = 64;
const MAX_POINTS: usize = 10_000;

/// Per-engine state for active `cpselect` tool sessions.
#[derive(Clone, Default)]
pub struct State {
    next_id: usize,
    sessions: HashMap<usize, CpSelectSession>,
}

fn state(e: &Engine) -> &State {
    e.ext_ref::<State>()
}

fn state_mut(e: &mut Engine) -> &mut State {
    e.ext_or_default::<State>()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Moving,
    Fixed,
}

#[derive(Clone)]
struct CpPoint {
    pos: [f64; 2],
    predicted: bool,
    roi: Option<GraphicsHandle>,
}

#[derive(Clone)]
struct CpSlot {
    id: u64,
    moving: Option<CpPoint>,
    fixed: Option<CpPoint>,
}

#[derive(Clone)]
struct CpSelectSession {
    fig_id: u32,
    moving_axes: Value,
    fixed_axes: Value,
    moving_axes_id: ObjectIdentity,
    fixed_axes_id: ObjectIdentity,
    moving_image: Value,
    fixed_image: Value,
    moving_var_edit: Value,
    fixed_var_edit: Value,
    cpstruct_var_edit: Value,
    export_cpstruct_check: Value,
    next_point_id: u64,
    slots: Vec<CpSlot>,
}

pub fn handles(name: &str) -> bool {
    name == "cpselect"
}

pub fn statement(name: &str) -> bool {
    name == "cpselect"
}

pub fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if name != "cpselect" {
        return Err(format!("{name}: unknown control point selection builtin"));
    }
    if is_internal_dispatch(args, "__cb__") {
        cb_dispatch(e, args, out)?;
        return Ok(if count == 0 {
            Vec::new()
        } else {
            vec![Value::Void]
        });
    }
    if is_internal_dispatch(args, "__api__") {
        return api_dispatch(e, args, count, out);
    }
    cpselect_main(e, args, count, out)
}

fn is_internal_dispatch(args: &[Value], tag: &str) -> bool {
    args.len() >= 3 && matches!(&args[0], Value::Text(s) | Value::QuotedString(s) if s == tag)
}

fn text(s: &str) -> Value {
    Value::Text(s.to_owned())
}

fn row_vec(v: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        1,
        v.len(),
        v.to_vec(),
    )?))
}

fn points_matrix(pts: &[[f64; 2]]) -> Result<Value> {
    let n = pts.len();
    let mut data = Vec::with_capacity(n * 2);
    for p in pts {
        data.push(p[0]);
    }
    for p in pts {
        data.push(p[1]);
    }
    Ok(Value::Matrix(Matrix::from_column_vec(n, 2, data)?))
}

fn as_scalar_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Matrix(m) if m.len() == 1 => Some(m.data()[0]),
        Value::Logical(m) if m.len() == 1 => Some(if m.data()[0] != 0 { 1.0 } else { 0.0 }),
        Value::Container(Array::Numeric(m)) if m.len() == 1 => Some(m.data()[0]),
        Value::Container(Array::Typed(t)) if t.len() == 1 => t.to_f64_vec().ok().map(|d| d[0]),
        Value::Container(Array::Logical(m)) if m.len() == 1 => {
            Some(if m.data()[0] != 0 { 1.0 } else { 0.0 })
        }
        _ => None,
    }
}

fn parse_bool_option(e: &Engine, v: &Value, opt: &str) -> Result<bool> {
    let a = v.clone().array(&e.cancel)?;
    match a {
        Array::Logical(m) if m.len() == 1 => Ok(m.data()[0] != 0),
        Array::Numeric(m) if m.len() == 1 => {
            let x = m.data()[0];
            if x == 0.0 {
                Ok(false)
            } else if x == 1.0 {
                Ok(true)
            } else {
                Err(format!("cpselect: '{opt}' must be a logical scalar"))
            }
        }
        Array::Typed(t) if t.len() == 1 => {
            let x = t.to_f64_vec()?[0];
            if x == 0.0 {
                Ok(false)
            } else if x == 1.0 {
                Ok(true)
            } else {
                Err(format!("cpselect: '{opt}' must be a logical scalar"))
            }
        }
        _ => Err(format!("cpselect: '{opt}' must be a logical scalar")),
    }
}

fn make_api_handle(tag: &str, id: usize, method: &str) -> Value {
    let function = Arc::new(AnonymousFunction {
        params: vec!["varargin".into()],
        body: Expr::Call(
            "cpselect".into(),
            vec![
                Expr::String(tag.into()),
                Expr::Number(id as f64),
                Expr::String(method.into()),
                Expr::Name("varargin".into()),
            ],
        ),
        text: format!("@(varargin)cpselect('{tag}',{id},'{method}',varargin)"),
    });
    Value::Container(Array::Handle(FunctionHandle::anonymous(
        function,
        Vec::new(),
    )))
}

fn make_struct(e: &Engine, entries: Vec<(&str, Value)>) -> Result<Value> {
    let mut fields = Vec::with_capacity(entries.len());
    let mut slots = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        fields.push(k.to_owned());
        slots.push(Arc::new(v.array(&e.cancel)?));
    }
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, fields, slots, &e.cancel,
    )?)))
}

fn unpack_varargin(args: &[Value]) -> Vec<Value> {
    if args.len() == 1
        && let Value::Container(Array::Cell(c)) = &args[0]
    {
        return (0..c.len())
            .filter_map(|i| c.get_linear(i).ok().map(|a| Value::from((**a).clone())))
            .collect();
    }
    args.to_vec()
}

fn load_image(e: &mut Engine, arg: &Value, label: &str, out: &mut Execution) -> Result<Value> {
    let img = if let Some(path) = basic::text(e, arg) {
        if path.trim().is_empty() {
            return Err(format!("cpselect: {label} filename must be nonempty"));
        }
        e.call("imread", vec![text(&path)], out)
            .map_err(|err| format!("cpselect: failed to read {label} image '{path}': {err}"))?
    } else {
        arg.clone()
    };
    let _ = basic::image(e, "cpselect", &img).map_err(|_| {
        format!(
            "cpselect: {label} must be a nonempty real 2-D grayscale or 3-D RGB image, or a filename"
        )
    })?;
    Ok(img)
}

fn parse_points_matrix(e: &Engine, v: &Value, label: &str) -> Result<Vec<[f64; 2]>> {
    let a = v.clone().array(&e.cancel)?;
    if a.is_nd() {
        return Err(format!(
            "cpselect: {label} must be a real finite M-by-2 matrix"
        ));
    }
    let (h, w) = (a.rows(), a.cols());
    if h == 0 && (w == 0 || w == 2) {
        return Ok(Vec::new());
    }
    if w != 2 {
        return Err(format!(
            "cpselect: {label} must be a real finite M-by-2 matrix (got {h}-by-{w})"
        ));
    }
    if h > MAX_POINTS {
        return Err(format!(
            "cpselect: {label} exceeds maximum of {MAX_POINTS} control points"
        ));
    }
    let data = match a {
        Array::Numeric(m) => m.data().to_vec(),
        Array::Typed(t) => t.to_f64_vec()?,
        _ => {
            return Err(format!(
                "cpselect: {label} must be a real finite M-by-2 numeric matrix"
            ));
        }
    };
    if data.iter().any(|x| !x.is_finite()) {
        return Err(format!("cpselect: {label} must contain only finite values"));
    }
    let mut pts = Vec::with_capacity(h);
    for i in 0..h {
        pts.push([data[i], data[h + i]]);
    }
    Ok(pts)
}

struct RawMat {
    h: usize,
    w: usize,
    v: Vec<f64>,
}

fn struct_field_mat(_e: &Engine, s: &StructArray, name: &str) -> Result<RawMat> {
    let f = s
        .field_index(name)
        .ok_or_else(|| format!("cpselect: cpstruct is missing required field '{name}'"))?;
    let a = s.get(f, 0)?;
    if a.is_nd() {
        return Err(format!("cpselect: cpstruct.{name} must be 2-D"));
    }
    let (h, w) = (a.rows(), a.cols());
    let v = match &**a {
        Array::Numeric(m) => m.data().to_vec(),
        Array::Typed(t) => t.to_f64_vec()?,
        Array::Logical(m) => m
            .data()
            .iter()
            .map(|&x| if x != 0 { 1.0 } else { 0.0 })
            .collect(),
        _ => {
            return Err(format!(
                "cpselect: cpstruct.{name} must be a real numeric or logical matrix"
            ));
        }
    };
    Ok(RawMat { h, w, v })
}

fn parse_1based_index(x: f64, limit: usize) -> Result<usize> {
    if !x.is_finite() || x.fract() != 0.0 || x < 1.0 || x > limit as f64 {
        return Err("cpselect: cpstruct point index out of range".into());
    }
    Ok(x as usize - 1)
}

fn parse_id_val(x: f64) -> Result<u64> {
    if !x.is_finite() || x.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&x) {
        return Err("cpselect: cpstruct IDs must be nonnegative exact integers".into());
    }
    Ok(x as u64)
}

fn parse_id_map(m: &RawMat, n: usize, ids: &HashSet<u64>) -> Result<HashMap<usize, u64>> {
    if m.h > 0 && m.w != 2 {
        return Err("cpselect: cpstruct ID pairs must have two columns".into());
    }
    if m.h == 0 && m.w != 0 && m.w != 2 {
        return Err("cpselect: cpstruct ID pairs must have two columns".into());
    }
    let mut map = HashMap::new();
    let mut used = HashSet::new();
    for i in 0..m.h {
        let idx = parse_1based_index(m.v[i], n)?;
        let id = parse_id_val(m.v[m.h + i])?;
        if !ids.contains(&id) || map.insert(idx, id).is_some() || !used.insert(id) {
            return Err("cpselect: cpstruct has inconsistent or duplicate IDs".into());
        }
    }
    Ok(map)
}

fn parse_cpstruct(e: &Engine, v: &Value) -> Result<(Vec<CpSlot>, u64)> {
    let a = v.clone().array(&e.cancel)?;
    let Array::Struct(s) = a else {
        return Err("cpselect: cpstruct must be a scalar structure".into());
    };
    if s.len() != 1 {
        return Err("cpselect: cpstruct must be a scalar structure".into());
    }
    let moving = struct_field_mat(e, &s, "inputPoints")?;
    let fixed = struct_field_mat(e, &s, "basePoints")?;
    let pairs = struct_field_mat(e, &s, "inputBasePairs")?;
    let ids = struct_field_mat(e, &s, "ids")?;
    let mi = struct_field_mat(e, &s, "inputIdPairs")?;
    let fi = struct_field_mat(e, &s, "baseIdPairs")?;
    let pm = struct_field_mat(e, &s, "isInputPredicted")?;
    let pf = struct_field_mat(e, &s, "isBasePredicted")?;

    let valid_2col = |m: &RawMat| m.w == 2 || (m.h == 0 && m.w == 0);
    if !valid_2col(&moving)
        || !valid_2col(&fixed)
        || !valid_2col(&pairs)
        || moving.v.iter().chain(&fixed.v).any(|x| !x.is_finite())
    {
        return Err(
            "cpselect: cpstruct points and pairs must be finite two-column matrices".into(),
        );
    }
    if (ids.h != 1 && ids.w != 1 && !ids.v.is_empty())
        || (pm.h != 1 && pm.w != 1 && !pm.v.is_empty())
        || (pf.h != 1 && pf.w != 1 && !pf.v.is_empty())
        || pm.v.len() != moving.h
        || pf.v.len() != fixed.h
        || pm.v.iter().chain(&pf.v).any(|&x| x != 0.0 && x != 1.0)
    {
        return Err("cpselect: cpstruct has invalid IDs or prediction flags".into());
    }
    if pairs.h > MAX_POINTS || moving.h > MAX_POINTS || fixed.h > MAX_POINTS {
        return Err(format!(
            "cpselect: cpstruct exceeds maximum of {MAX_POINTS} control points"
        ));
    }

    let mut known_ids = HashSet::new();
    let mut max_id: u64 = 0;
    for &x in &ids.v {
        let id = parse_id_val(x)?;
        if !known_ids.insert(id) {
            return Err("cpselect: cpstruct contains duplicate IDs".into());
        }
        max_id = max_id.max(id.saturating_add(1));
    }
    let mm = parse_id_map(&mi, moving.h, &known_ids)?;
    let fm = parse_id_map(&fi, fixed.h, &known_ids)?;

    let mut slots = Vec::with_capacity(pairs.h);
    let mut seen_pairs = HashSet::new();
    let mut used_ids = HashSet::new();
    for i in 0..pairs.h {
        let x = if pairs.v[i] == 0.0 {
            None
        } else {
            Some(parse_1based_index(pairs.v[i], moving.h)?)
        };
        let y = if pairs.v[pairs.h + i] == 0.0 {
            None
        } else {
            Some(parse_1based_index(pairs.v[pairs.h + i], fixed.h)?)
        };
        if x.is_none() && y.is_none() {
            continue;
        }
        if let (Some(xi), Some(yi)) = (x, y)
            && !seen_pairs.insert((xi, yi))
        {
            return Err("cpselect: cpstruct contains duplicate point pair".into());
        }
        let slot_id = match (x.and_then(|xi| mm.get(&xi)), y.and_then(|yi| fm.get(&yi))) {
            (Some(&mid), Some(&fid)) if mid == fid => mid,
            (Some(&mid), None) => mid,
            (None, Some(&fid)) => fid,
            (Some(&mid), Some(&fid)) => {
                // Mismatched IDs in inputBasePairs: keep as two separate unmatched slots
                // so cpstruct2pairs semantics (only matching IDs are paired) are preserved.
                if used_ids.insert(mid) {
                    slots.push(CpSlot {
                        id: mid,
                        moving: x.map(|xi| CpPoint {
                            pos: [moving.v[xi], moving.v[moving.h + xi]],
                            predicted: pm.v[xi] != 0.0,
                            roi: None,
                        }),
                        fixed: None,
                    });
                }
                if used_ids.insert(fid) {
                    slots.push(CpSlot {
                        id: fid,
                        moving: None,
                        fixed: y.map(|yi| CpPoint {
                            pos: [fixed.v[yi], fixed.v[fixed.h + yi]],
                            predicted: pf.v[yi] != 0.0,
                            roi: None,
                        }),
                    });
                }
                continue;
            }
            (None, None) => {
                let id = max_id;
                max_id = max_id.saturating_add(1);
                id
            }
        };
        used_ids.insert(slot_id);
        slots.push(CpSlot {
            id: slot_id,
            moving: x.map(|xi| CpPoint {
                pos: [moving.v[xi], moving.v[moving.h + xi]],
                predicted: pm.v[xi] != 0.0,
                roi: None,
            }),
            fixed: y.map(|yi| CpPoint {
                pos: [fixed.v[yi], fixed.v[fixed.h + yi]],
                predicted: pf.v[yi] != 0.0,
                roi: None,
            }),
        });
    }
    Ok((slots, max_id))
}

fn build_cpstruct(e: &Engine, session: &CpSelectSession) -> Result<Value> {
    let mut moving_pts: Vec<[f64; 2]> = Vec::new();
    let mut fixed_pts: Vec<[f64; 2]> = Vec::new();
    let mut pairs_m: Vec<f64> = Vec::new();
    let mut pairs_f: Vec<f64> = Vec::new();
    let mut ids: Vec<f64> = Vec::new();
    let mut m_id_idx: Vec<f64> = Vec::new();
    let mut m_id_val: Vec<f64> = Vec::new();
    let mut f_id_idx: Vec<f64> = Vec::new();
    let mut f_id_val: Vec<f64> = Vec::new();
    let mut m_pred: Vec<f64> = Vec::new();
    let mut f_pred: Vec<f64> = Vec::new();

    for slot in &session.slots {
        if slot.moving.is_none() && slot.fixed.is_none() {
            continue;
        }
        let id = slot.id as f64;
        ids.push(id);
        let m_idx = if let Some(mp) = &slot.moving {
            moving_pts.push(mp.pos);
            let idx = moving_pts.len() as f64;
            m_id_idx.push(idx);
            m_id_val.push(id);
            m_pred.push(if mp.predicted { 1.0 } else { 0.0 });
            idx
        } else {
            0.0
        };
        let f_idx = if let Some(fp) = &slot.fixed {
            fixed_pts.push(fp.pos);
            let idx = fixed_pts.len() as f64;
            f_id_idx.push(idx);
            f_id_val.push(id);
            f_pred.push(if fp.predicted { 1.0 } else { 0.0 });
            idx
        } else {
            0.0
        };
        pairs_m.push(m_idx);
        pairs_f.push(f_idx);
    }

    let n_pairs = ids.len();
    let mut ib_pairs = Vec::with_capacity(n_pairs * 2);
    ib_pairs.extend_from_slice(&pairs_m);
    ib_pairs.extend_from_slice(&pairs_f);

    let nm = moving_pts.len();
    let mut input_id_pairs = Vec::with_capacity(nm * 2);
    input_id_pairs.extend_from_slice(&m_id_idx);
    input_id_pairs.extend_from_slice(&m_id_val);

    let nf = fixed_pts.len();
    let mut base_id_pairs = Vec::with_capacity(nf * 2);
    base_id_pairs.extend_from_slice(&f_id_idx);
    base_id_pairs.extend_from_slice(&f_id_val);

    make_struct(
        e,
        vec![
            ("inputPoints", points_matrix(&moving_pts)?),
            ("basePoints", points_matrix(&fixed_pts)?),
            (
                "inputBasePairs",
                Value::Matrix(Matrix::from_column_vec(n_pairs, 2, ib_pairs)?),
            ),
            (
                "ids",
                Value::Matrix(Matrix::from_column_vec(1, n_pairs, ids)?),
            ),
            (
                "inputIdPairs",
                Value::Matrix(Matrix::from_column_vec(nm, 2, input_id_pairs)?),
            ),
            (
                "baseIdPairs",
                Value::Matrix(Matrix::from_column_vec(nf, 2, base_id_pairs)?),
            ),
            (
                "isInputPredicted",
                Value::Matrix(Matrix::from_column_vec(nm, 1, m_pred)?),
            ),
            (
                "isBasePredicted",
                Value::Matrix(Matrix::from_column_vec(nf, 1, f_pred)?),
            ),
        ],
    )
}

fn matched_pairs(session: &CpSelectSession) -> (Vec<[f64; 2]>, Vec<[f64; 2]>) {
    let mut mp = Vec::new();
    let mut fp = Vec::new();
    for slot in &session.slots {
        if let (Some(m), Some(f)) = (&slot.moving, &slot.fixed)
            && !m.predicted
            && !f.predicted
        {
            mp.push(m.pos);
            fp.push(f.pos);
        }
    }
    (mp, fp)
}

fn sync_from_rois(e: &Engine, session: &mut CpSelectSession) {
    let Ok(fig) = e.graphics_figure(session.fig_id) else {
        // Figure was closed: retain the last known coordinates.
        return;
    };
    let moving_ax = fig
        .all_axes()
        .find(|(_, a)| a.identity.same_object(&session.moving_axes_id))
        .map(|(_, a)| a);
    let fixed_ax = fig
        .all_axes()
        .find(|(_, a)| a.identity.same_object(&session.fixed_axes_id))
        .map(|(_, a)| a);

    for slot in &mut session.slots {
        if let Some(ax) = moving_ax
            && let Some(mp) = &mut slot.moving
            && let Some(h) = &mp.roi
        {
            if let Some(r) = ax
                .extras
                .rois
                .iter()
                .find(|r| r.identity.same_object(&h.object))
            {
                if r.position.len() >= 2 {
                    mp.pos = [r.position[0], r.position[1]];
                }
            } else {
                slot.moving = None;
            }
        }
        if let Some(ax) = fixed_ax
            && let Some(fp) = &mut slot.fixed
            && let Some(h) = &fp.roi
        {
            if let Some(r) = ax
                .extras
                .rois
                .iter()
                .find(|r| r.identity.same_object(&h.object))
            {
                if r.position.len() >= 2 {
                    fp.pos = [r.position[0], r.position[1]];
                }
            } else {
                slot.fixed = None;
            }
        }
    }
    session
        .slots
        .retain(|s| s.moving.is_some() || s.fixed.is_some());
}

fn spawn_point_roi(
    e: &mut Engine,
    ax: &Value,
    pos: [f64; 2],
    label: &str,
    matched: bool,
    out: &mut Execution,
) -> Result<GraphicsHandle> {
    let color = if matched {
        row_vec(&[0.0, 0.4470, 0.7410])?
    } else {
        row_vec(&[0.8500, 0.3250, 0.0980])?
    };
    let val = e.call(
        "drawpoint",
        vec![
            ax.clone(),
            text("Position"),
            row_vec(&pos)?,
            text("Label"),
            text(label),
            text("Color"),
            color,
        ],
        out,
    )?;
    match val {
        Value::Container(Array::Graphics(arr)) => Ok(arr.scalar_handle()?.clone()),
        _ => Err("cpselect: failed to create point ROI".into()),
    }
}

fn make_uicontrol(
    e: &mut Engine,
    parent: &Value,
    description: [&str; 3],
    pos: [f64; 4],
    callback: Option<Value>,
    out: &mut Execution,
) -> Result<Value> {
    let [style, string_val, tag] = description;
    let mut args = vec![
        parent.clone(),
        text("Style"),
        text(style),
        text("String"),
        text(string_val),
        text("Tag"),
        text(tag),
        text("Position"),
        row_vec(&pos)?,
    ];
    if let Some(cb) = callback {
        args.push(text("Callback"));
        args.push(cb);
    }
    e.call("uicontrol", args, out)
}

fn add_point_to_session(
    e: &mut Engine,
    session_id: usize,
    side: Side,
    xy: [f64; 2],
    out: &mut Execution,
) -> Result<()> {
    if !xy[0].is_finite() || !xy[1].is_finite() {
        return Err("cpselect: point coordinates must be finite".into());
    }
    let (ax_val, target_slot_idx, matched_after, label_str) = {
        let Some(session) = state_mut(e).sessions.get_mut(&session_id) else {
            return Err("cpselect: invalid or closed session".into());
        };
        let mut snap = session.clone();
        sync_from_rois(e, &mut snap);
        let empty_idx = snap.slots.iter().position(|s| match side {
            Side::Moving => s.moving.is_none() && s.fixed.is_some(),
            Side::Fixed => s.fixed.is_none() && s.moving.is_some(),
        });
        if empty_idx.is_none() && snap.slots.len() >= MAX_POINTS {
            return Err(format!(
                "cpselect: maximum of {MAX_POINTS} control points reached"
            ));
        }
        let ax_val = match side {
            Side::Moving => snap.moving_axes.clone(),
            Side::Fixed => snap.fixed_axes.clone(),
        };
        let (idx, matched) = match empty_idx {
            Some(i) => (i, true),
            None => (snap.slots.len(), false),
        };
        let label_str = format!("{}", idx + 1);
        *state_mut(e).sessions.get_mut(&session_id).unwrap() = snap;
        (ax_val, empty_idx, matched, label_str)
    };

    let roi_handle = spawn_point_roi(e, &ax_val, xy, &label_str, matched_after, out)?;
    let pt = CpPoint {
        pos: xy,
        predicted: false,
        roi: Some(roi_handle),
    };

    let partner_roi = {
        let session = state_mut(e).sessions.get_mut(&session_id).unwrap();
        if let Some(idx) = target_slot_idx {
            match side {
                Side::Moving => {
                    session.slots[idx].moving = Some(pt);
                    session.slots[idx]
                        .fixed
                        .as_ref()
                        .and_then(|p| p.roi.clone())
                }
                Side::Fixed => {
                    session.slots[idx].fixed = Some(pt);
                    session.slots[idx]
                        .moving
                        .as_ref()
                        .and_then(|p| p.roi.clone())
                }
            }
        } else {
            let id = session.next_point_id;
            session.next_point_id = session.next_point_id.saturating_add(1);
            session.slots.push(CpSlot {
                id,
                moving: (side == Side::Moving).then_some(pt.clone()),
                fixed: (side == Side::Fixed).then_some(pt),
            });
            None
        }
    };
    if let Some(partner) = partner_roi {
        let partner_val = Value::Container(Array::Graphics(crate::GraphicsArray::scalar(
            partner, &e.cancel,
        )?));
        let _ = e.call(
            "set",
            vec![partner_val, text("Color"), row_vec(&[0.0, 0.4470, 0.7410])?],
            out,
        );
    }
    Ok(())
}

fn export_points(
    e: &mut Engine,
    session_id: usize,
    moving_var: &str,
    fixed_var: &str,
    cpstruct_var: Option<&str>,
    out: &mut Execution,
) -> Result<()> {
    let mut session = state(e)
        .sessions
        .get(&session_id)
        .ok_or("cpselect: invalid or closed session")?
        .clone();
    sync_from_rois(e, &mut session);
    let (mp, fp) = matched_pairs(&session);
    let mp_val = points_matrix(&mp)?;
    let fp_val = points_matrix(&fp)?;
    let cps_val = if cpstruct_var.is_some() {
        Some(build_cpstruct(e, &session)?)
    } else {
        None
    };
    if let Some(s) = state_mut(e).sessions.get_mut(&session_id) {
        *s = session;
    }
    e.call(
        "assignin",
        vec![text("base"), text(moving_var), mp_val],
        out,
    )?;
    e.call("assignin", vec![text("base"), text(fixed_var), fp_val], out)?;
    if let (Some(cname), Some(cval)) = (cpstruct_var, cps_val) {
        e.call("assignin", vec![text("base"), text(cname), cval], out)?;
    }
    Ok(())
}

fn refine_points_cpcorr(e: &mut Engine, session_id: usize, out: &mut Execution) -> Result<()> {
    let mut session = state(e)
        .sessions
        .get(&session_id)
        .ok_or("cpselect: invalid or closed session")?
        .clone();
    sync_from_rois(e, &mut session);
    let (mp, fp) = matched_pairs(&session);
    if mp.is_empty() {
        return Ok(());
    }
    let mp_val = points_matrix(&mp)?;
    let fp_val = points_matrix(&fp)?;
    let refined = e.call(
        "cpcorr",
        vec![
            mp_val,
            fp_val,
            session.moving_image.clone(),
            session.fixed_image.clone(),
        ],
        out,
    )?;
    let new_pts = parse_points_matrix(e, &refined, "cpcorr")?;
    if new_pts.len() != mp.len() {
        return Ok(());
    }
    let mut k = 0;
    let mut roi_updates: Vec<(GraphicsHandle, [f64; 2])> = Vec::new();
    for slot in &mut session.slots {
        if let (Some(m), Some(f)) = (&mut slot.moving, &slot.fixed)
            && !m.predicted
            && !f.predicted
        {
            m.pos = new_pts[k];
            if let Some(h) = &m.roi {
                roi_updates.push((h.clone(), m.pos));
            }
            k += 1;
        }
    }
    if let Some(s) = state_mut(e).sessions.get_mut(&session_id) {
        *s = session;
    }
    for (h, pos) in roi_updates {
        let hv = Value::Container(Array::Graphics(crate::GraphicsArray::scalar(h, &e.cancel)?));
        let _ = e.call("set", vec![hv, text("Position"), row_vec(&pos)?], out);
    }
    Ok(())
}

fn read_control_string(
    e: &mut Engine,
    ctrl: &Value,
    fallback: &str,
    out: &mut Execution,
) -> String {
    if let Ok(v) = e.call("get", vec![ctrl.clone(), text("String")], out)
        && let Some(s) = basic::text(e, &v)
        && !s.trim().is_empty()
    {
        return s.trim().to_owned();
    }
    fallback.to_owned()
}

fn read_control_value(e: &mut Engine, ctrl: &Value, out: &mut Execution) -> bool {
    e.call("get", vec![ctrl.clone(), text("Value")], out)
        .ok()
        .and_then(|v| as_scalar_f64(&v))
        .is_some_and(|x| x != 0.0)
}

fn cb_dispatch(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<()> {
    let id = as_scalar_f64(&args[1]).ok_or("cpselect: invalid session id")? as usize;
    let action = basic::text(e, &args[2]).ok_or("cpselect: invalid callback action")?;
    let Some(session) = state(e).sessions.get(&id).cloned() else {
        return Ok(());
    };
    match action.as_str() {
        "pickMoving" | "pickFixed" => {
            let extra = unpack_varargin(&args[3..]);
            let Some(Value::Container(Array::Struct(event))) = extra.get(1) else {
                return Err("cpselect: invalid point event".into());
            };
            let button = struct_field_mat(e, event, "Button")?;
            if button.v.as_slice() != [1.] {
                return Ok(());
            }
            let point = struct_field_mat(e, event, "IntersectionPoint")?;
            if point.v.len() != 3 {
                return Err("cpselect: invalid point event coordinates".into());
            }
            let side = if action == "pickMoving" {
                Side::Moving
            } else {
                Side::Fixed
            };
            add_point_to_session(e, id, side, [point.v[0], point.v[1]], out)?;
        }
        "export" => {
            let mvar = read_control_string(e, &session.moving_var_edit, "movingPoints", out);
            let fvar = read_control_string(e, &session.fixed_var_edit, "fixedPoints", out);
            let include_cps = read_control_value(e, &session.export_cpstruct_check, out);
            let cvar = include_cps
                .then(|| read_control_string(e, &session.cpstruct_var_edit, "cpstruct", out));
            export_points(e, id, &mvar, &fvar, cvar.as_deref(), out)?;
        }
        "refine" => {
            refine_points_cpcorr(e, id, out)?;
        }
        _ => {}
    }
    Ok(())
}

fn api_dispatch(
    e: &mut Engine,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let id = as_scalar_f64(&args[1]).ok_or("cpselect: invalid session id")? as usize;
    let method = basic::text(e, &args[2]).ok_or("cpselect: invalid API method")?;
    let extra = unpack_varargin(&args[3..]);
    let mut session = state(e)
        .sessions
        .get(&id)
        .ok_or("cpselect: invalid or closed session")?
        .clone();
    sync_from_rois(e, &mut session);
    if let Some(s) = state_mut(e).sessions.get_mut(&id) {
        *s = session.clone();
    }

    match method.as_str() {
        "getPoints" => {
            let (mp, fp) = matched_pairs(&session);
            let st = make_struct(
                e,
                vec![
                    ("movingPoints", points_matrix(&mp)?),
                    ("fixedPoints", points_matrix(&fp)?),
                ],
            )?;
            Ok(vec![st])
        }
        "getMovingPoints" => {
            let (mp, _) = matched_pairs(&session);
            Ok(vec![points_matrix(&mp)?])
        }
        "getFixedPoints" => {
            let (_, fp) = matched_pairs(&session);
            Ok(vec![points_matrix(&fp)?])
        }
        "getCpStruct" => Ok(vec![build_cpstruct(e, &session)?]),
        "getAxes" => Ok(vec![make_struct(
            e,
            vec![
                ("moving", session.moving_axes.clone()),
                ("fixed", session.fixed_axes.clone()),
            ],
        )?]),
        "addPoint" => {
            if extra.len() != 2 {
                return Err("cpselect: addPoint expects (side, [x y])".into());
            }
            let side_str = basic::text(e, &extra[0])
                .ok_or("cpselect: side must be 'moving' or 'fixed'")?
                .to_ascii_lowercase();
            let side = match side_str.as_str() {
                "moving" | "input" => Side::Moving,
                "fixed" | "base" => Side::Fixed,
                _ => return Err("cpselect: side must be 'moving' or 'fixed'".into()),
            };
            let pts = parse_points_matrix(e, &extra[1], "point")?;
            if pts.len() != 1 {
                return Err("cpselect: point must be a 1-by-2 coordinate vector".into());
            }
            add_point_to_session(e, id, side, pts[0], out)?;
            Ok(if count == 0 {
                Vec::new()
            } else {
                vec![Value::Void]
            })
        }
        "deletePair" => {
            if extra.len() != 1 {
                return Err("cpselect: deletePair expects a 1-based pair index".into());
            }
            let idx_f = as_scalar_f64(&extra[0]).ok_or("cpselect: pair index must be numeric")?;
            let idx = parse_1based_index(idx_f, session.slots.len())?;
            let removed = session.slots.remove(idx);
            if let Some(s) = state_mut(e).sessions.get_mut(&id) {
                *s = session;
            }
            for roi in [
                removed.moving.and_then(|p| p.roi),
                removed.fixed.and_then(|p| p.roi),
            ]
            .into_iter()
            .flatten()
            {
                let hv = Value::Container(Array::Graphics(crate::GraphicsArray::scalar(
                    roi, &e.cancel,
                )?));
                let _ = e.call("delete", vec![hv], out);
            }
            Ok(if count == 0 {
                Vec::new()
            } else {
                vec![Value::Void]
            })
        }
        "exportPoints" => {
            let mvar = extra
                .first()
                .and_then(|v| basic::text(e, v))
                .unwrap_or_else(|| "movingPoints".into());
            let fvar = extra
                .get(1)
                .and_then(|v| basic::text(e, v))
                .unwrap_or_else(|| "fixedPoints".into());
            let cvar = extra.get(2).and_then(|v| basic::text(e, v));
            export_points(e, id, &mvar, &fvar, cvar.as_deref(), out)?;
            Ok(if count == 0 {
                Vec::new()
            } else {
                vec![Value::Void]
            })
        }
        "refine" => {
            refine_points_cpcorr(e, id, out)?;
            Ok(if count == 0 {
                Vec::new()
            } else {
                vec![Value::Void]
            })
        }
        _ => Err(format!("cpselect: unknown API method '{method}'")),
    }
}

fn cpselect_main(
    e: &mut Engine,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    if args.len() < 2 {
        return Err("cpselect: expected at least 2 input arguments (moving, fixed)".into());
    }
    let moving_img = load_image(e, &args[0], "moving", out)?;
    let fixed_img = load_image(e, &args[1], "fixed", out)?;

    let mut initial_slots: Vec<CpSlot> = Vec::new();
    let mut next_point_id: u64 = 0;
    let mut nv_start = 2;

    if args.len() > 2 {
        let arg2_is_text = basic::text(e, &args[2]).is_some();
        if !arg2_is_text {
            let a2 = args[2].clone().array(&e.cancel)?;
            if matches!(a2, Array::Struct(_)) {
                let (slots, next_id) = parse_cpstruct(e, &args[2])?;
                initial_slots = slots;
                next_point_id = next_id;
                nv_start = 3;
            } else if args.len() >= 4 {
                let mp = parse_points_matrix(e, &args[2], "movingPoints")?;
                let fp = parse_points_matrix(e, &args[3], "fixedPoints")?;
                if mp.len() != fp.len() {
                    return Err(format!(
                        "cpselect: movingPoints ({} rows) and fixedPoints ({} rows) must have the same number of rows",
                        mp.len(),
                        fp.len()
                    ));
                }
                for (i, (m, f)) in mp.into_iter().zip(fp).enumerate() {
                    initial_slots.push(CpSlot {
                        id: i as u64,
                        moving: Some(CpPoint {
                            pos: m,
                            predicted: false,
                            roi: None,
                        }),
                        fixed: Some(CpPoint {
                            pos: f,
                            predicted: false,
                            roi: None,
                        }),
                    });
                    next_point_id = (i as u64) + 1;
                }
                nv_start = 4;
            } else {
                return Err(
                    "cpselect: expected (moving, fixed, cpstruct) or (moving, fixed, movingPoints, fixedPoints)"
                        .into(),
                );
            }
        }
    }

    let mut wait = false;
    let nv = &args[nv_start..];
    if !nv.len().is_multiple_of(2) {
        return Err("cpselect: name-value arguments must come in pairs".into());
    }
    for pair in nv.as_chunks::<2>().0 {
        let key = basic::text(e, &pair[0])
            .ok_or("cpselect: parameter names must be text")?
            .to_ascii_lowercase();
        match key.as_str() {
            "wait" => wait = parse_bool_option(e, &pair[1], "Wait")?,
            _ => return Err(format!("cpselect: unknown parameter '{}'", key)),
        }
    }

    if !wait && count > 1 {
        return Err("cpselect: multiple outputs require 'Wait', true".into());
    }
    if wait && count > 2 {
        return Err("cpselect: too many output arguments".into());
    }

    // Prune closed sessions if we hit the session cap.
    if state(e).sessions.len() >= MAX_SESSIONS {
        let open_ids: HashSet<u32> = e.figures().map(|(id, _)| id).collect();
        state_mut(e)
            .sessions
            .retain(|_, s| open_ids.contains(&s.fig_id));
        if state(e).sessions.len() >= MAX_SESSIONS {
            return Err(format!(
                "cpselect: maximum of {MAX_SESSIONS} open sessions reached"
            ));
        }
    }

    let fig_handle = e.call(
        "figure",
        vec![
            text("Name"),
            text("Control Point Selection Tool"),
            text("NumberTitle"),
            text("off"),
            text("Position"),
            row_vec(&[80.0, 80.0, 960.0, 560.0])?,
        ],
        out,
    )?;
    let fig_gh = match &fig_handle {
        Value::Container(Array::Graphics(arr)) => arr.scalar_handle()?.clone(),
        _ => return Err("cpselect: failed to create tool figure".into()),
    };
    let fig_id = e.locate_graphics(&fig_gh)?.figure;

    let moving_axes = e.call(
        "subplot",
        vec![
            Value::Matrix(Matrix::scalar(1.0)),
            Value::Matrix(Matrix::scalar(2.0)),
            Value::Matrix(Matrix::scalar(1.0)),
        ],
        out,
    )?;
    let _ = e.call(
        "set",
        vec![
            moving_axes.clone(),
            text("Tag"),
            text("cpselect_moving_axes"),
        ],
        out,
    );
    let moving_image_handle = e.call("imshow", vec![moving_img.clone()], out)?;
    let _ = e.call("title", vec![text("Moving Image")], out);

    let fixed_axes = e.call(
        "subplot",
        vec![
            Value::Matrix(Matrix::scalar(1.0)),
            Value::Matrix(Matrix::scalar(2.0)),
            Value::Matrix(Matrix::scalar(2.0)),
        ],
        out,
    )?;
    let _ = e.call(
        "set",
        vec![fixed_axes.clone(), text("Tag"), text("cpselect_fixed_axes")],
        out,
    );
    let fixed_image_handle = e.call("imshow", vec![fixed_img.clone()], out)?;
    let _ = e.call("title", vec![text("Fixed Image")], out);

    let moving_axes_id = match &moving_axes {
        Value::Container(Array::Graphics(arr)) => arr
            .scalar_handle()?
            .axes
            .clone()
            .ok_or("cpselect: missing moving axes identity")?,
        _ => return Err("cpselect: failed to create moving axes".into()),
    };
    let fixed_axes_id = match &fixed_axes {
        Value::Container(Array::Graphics(arr)) => arr
            .scalar_handle()?
            .axes
            .clone()
            .ok_or("cpselect: missing fixed axes identity")?,
        _ => return Err("cpselect: failed to create fixed axes".into()),
    };

    // Draw preloaded points as point ROIs with numeric labels.
    for (idx, slot) in initial_slots.iter_mut().enumerate() {
        let label = format!("{}", idx + 1);
        let matched = slot.moving.is_some() && slot.fixed.is_some();
        if let Some(mp) = &mut slot.moving {
            mp.roi = Some(spawn_point_roi(
                e,
                &moving_axes,
                mp.pos,
                &label,
                matched,
                out,
            )?);
        }
        if let Some(fp) = &mut slot.fixed {
            fp.roi = Some(spawn_point_roi(
                e,
                &fixed_axes,
                fp.pos,
                &label,
                matched,
                out,
            )?);
        }
    }

    let session_id = state(e).next_id;
    state_mut(e).next_id = state(e).next_id.saturating_add(1);

    let cb = |act: &str| make_api_handle("__cb__", session_id, act);
    let _ = make_uicontrol(
        e,
        &fig_handle,
        [
            "pushbutton",
            "Export Points to Workspace",
            "ExportPointsButton",
        ],
        [16.0, 12.0, 192.0, 28.0],
        Some(cb("export")),
        out,
    )?;
    let export_cpstruct_check = make_uicontrol(
        e,
        &fig_handle,
        ["checkbox", "Include cpstruct", "ExportCpstructCheck"],
        [216.0, 12.0, 128.0, 28.0],
        None,
        out,
    )?;
    let moving_var_edit = make_uicontrol(
        e,
        &fig_handle,
        ["edit", "movingPoints", "MovingVarEdit"],
        [352.0, 12.0, 128.0, 28.0],
        None,
        out,
    )?;
    let fixed_var_edit = make_uicontrol(
        e,
        &fig_handle,
        ["edit", "fixedPoints", "FixedVarEdit"],
        [488.0, 12.0, 128.0, 28.0],
        None,
        out,
    )?;
    let cpstruct_var_edit = make_uicontrol(
        e,
        &fig_handle,
        ["edit", "cpstruct", "CpstructVarEdit"],
        [624.0, 12.0, 96.0, 28.0],
        None,
        out,
    )?;
    let _ = make_uicontrol(
        e,
        &fig_handle,
        ["pushbutton", "Fine-tune (cpcorr)", "RefineButton"],
        [728.0, 12.0, 136.0, 28.0],
        Some(cb("refine")),
        out,
    )?;

    let session = CpSelectSession {
        fig_id,
        moving_axes: moving_axes.clone(),
        fixed_axes: fixed_axes.clone(),
        moving_axes_id: moving_axes_id.clone(),
        fixed_axes_id: fixed_axes_id.clone(),
        moving_image: moving_img,
        fixed_image: fixed_img,
        moving_var_edit,
        fixed_var_edit,
        cpstruct_var_edit,
        export_cpstruct_check,
        next_point_id,
        slots: initial_slots,
    };
    state_mut(e).sessions.insert(session_id, session);

    let api = make_struct(
        e,
        vec![
            (
                "getPoints",
                make_api_handle("__api__", session_id, "getPoints"),
            ),
            (
                "getMovingPoints",
                make_api_handle("__api__", session_id, "getMovingPoints"),
            ),
            (
                "getFixedPoints",
                make_api_handle("__api__", session_id, "getFixedPoints"),
            ),
            (
                "getCpStruct",
                make_api_handle("__api__", session_id, "getCpStruct"),
            ),
            ("getAxes", make_api_handle("__api__", session_id, "getAxes")),
            (
                "addPoint",
                make_api_handle("__api__", session_id, "addPoint"),
            ),
            (
                "deletePair",
                make_api_handle("__api__", session_id, "deletePair"),
            ),
            (
                "exportPoints",
                make_api_handle("__api__", session_id, "exportPoints"),
            ),
            ("refine", make_api_handle("__api__", session_id, "refine")),
        ],
    )?;
    let _ = e.call(
        "setappdata",
        vec![fig_handle.clone(), text("api"), api],
        out,
    );
    let _ = e.call(
        "setappdata",
        vec![
            fig_handle.clone(),
            text("cpselect_id"),
            Value::Matrix(Matrix::scalar(session_id as f64)),
        ],
        out,
    );

    // Default tools keep picking through ordinary worker-owned image callbacks.
    // The blocking Wait protocol retains priority while it owns the pointer.
    for (image, action) in [
        (moving_image_handle, "pickMoving"),
        (fixed_image_handle, "pickFixed"),
    ] {
        e.call("set", vec![image, text("ButtonDownFcn"), cb(action)], out)?;
    }

    if !wait {
        return Ok(if count == 0 {
            Vec::new()
        } else {
            vec![fig_handle]
        });
    }

    // Blocking interactive mode ('Wait', true).
    let request = FigurePointerRequest {
        figure: fig_id,
        axes: moving_axes_id,
        mode: FigurePointerMode::ControlPoint {
            fixed_axes: fixed_axes_id,
        },
    };
    loop {
        e.check_cancel()?;
        if e.locate_graphics(&fig_gh).is_err() {
            break;
        }
        super::figure_pointer::publish_frame(e, &request)?;
        match e.dlg_ask_raw(DialogRequest::FigurePointer(request.clone()), out)? {
            DialogReply::FigurePoints(points) => {
                if points.len() > super::MAX_FIGURE_POINTS
                    || points.iter().flatten().any(|v| !v.is_finite())
                {
                    return Err("cpselect: invalid figure pointer reply".into());
                }
                for p in points {
                    let side = if p[2] == 0.0 {
                        Side::Moving
                    } else {
                        Side::Fixed
                    };
                    add_point_to_session(e, session_id, side, [p[0], p[1]], out)?;
                }
            }
            DialogReply::RoiActions(actions) => {
                if actions.len() > 256 {
                    return Err("cpselect: oversized ROI action reply".into());
                }
                for action in actions {
                    super::figure_pointer::apply_roi_action(e, action, out)?;
                }
                if let Some(mut snap) = state(e).sessions.get(&session_id).cloned() {
                    sync_from_rois(e, &mut snap);
                    if let Some(s) = state_mut(e).sessions.get_mut(&session_id) {
                        *s = snap;
                    }
                }
            }
            DialogReply::RoiFigureClosed => {
                if let Some(mut snap) = state(e).sessions.get(&session_id).cloned() {
                    sync_from_rois(e, &mut snap);
                    if let Some(s) = state_mut(e).sessions.get_mut(&session_id) {
                        *s = snap;
                    }
                }
                let _ = e.close_existing_figure(fig_id, &fig_gh.figure);
                break;
            }
            DialogReply::Cancelled => break,
            DialogReply::Unsupported => {
                return Err(
                    "cpselect: interactive control point selection with 'Wait', true needs the desktop figure; unavailable in headless and browser hosts"
                        .into(),
                );
            }
            DialogReply::Failed(why) => return Err(format!("cpselect: {why}")),
            _ => return Err("cpselect: invalid figure pointer reply".into()),
        }
    }

    let mut session = state(e)
        .sessions
        .get(&session_id)
        .ok_or("cpselect: session state lost")?
        .clone();
    sync_from_rois(e, &mut session);
    let (mp, fp) = matched_pairs(&session);
    let mp_val = points_matrix(&mp)?;
    let fp_val = points_matrix(&fp)?;
    state_mut(e).sessions.remove(&session_id);

    Ok(match count {
        0 | 1 => vec![mp_val],
        _ => vec![mp_val, fp_val],
    })
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_cpselect` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_cpselect, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_cpselect::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_cpselect::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
