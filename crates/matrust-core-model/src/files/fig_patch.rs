//! Data-only polygon FIG exchange through the engine's bounded patch constructor.
use super::*;

fn numeric(value: &Value<'_>) -> Result<crate::Matrix> {
    let Value::Number { shape, .. } = value else {
        return Err("FIG patch requires numeric geometry".into());
    };
    crate::Matrix::from_column_vec(
        shape[0],
        shape[1],
        (0..value.len())
            .map(|i| {
                value
                    .number(i)
                    .ok_or_else(|| "Invalid FIG patch number".into())
            })
            .collect::<Result<Vec<_>>>()?,
    )
}
fn encoded(m: &crate::Matrix) -> mat::Encoded<'static> {
    mat::matrix(m.rows(), m.cols(), m.data().to_vec())
}
fn rgb(c: [u8; 3]) -> mat::Encoded<'static> {
    num(&c.map(|v| f64::from(v) / 255.))
}
fn indexed_color(c: crate::plot::IndexedColor) -> mat::Encoded<'static> {
    use crate::plot::IndexedColor::*;
    match c {
        Rgb(c) => rgb(c),
        Flat => mat::text("flat"),
        Interp => mat::text("interp"),
        None => mat::text("none"),
    }
}
pub(super) fn encode(s: &Series) -> Result<Vec<(&'static str, mat::Encoded<'static>)>> {
    let width = s
        .patch
        .ok_or("Missing FIG patch topology")?
        .vertices_per_face();
    let count = s.patch_face_count();
    let mut props = if let Some(m) = &s.indexed_patch
        && !m.positional
    {
        let mut p = vec![
            ("Faces", encoded(&m.faces)),
            ("Vertices", encoded(&m.vertices)),
            ("FaceColor", indexed_color(m.face_color)),
        ];
        p.push(("MatRustGouraud", num(&[f64::from(m.interpolate)])));
        if let Some(c) = &m.colors {
            p.push(("FaceVertexCData", encoded(c)));
        }
        p
    } else {
        let x = s.points.iter().map(|p| p[0]).collect();
        let y = s.points.iter().map(|p| p[1]).collect();
        let mut p = vec![
            ("XData", mat::matrix(width, count, x)),
            ("YData", mat::matrix(width, count, y)),
            (
                "FaceColor",
                if let Some(m) = &s.indexed_patch {
                    indexed_color(m.face_color)
                } else if s.face_color_none {
                    mat::text("none")
                } else {
                    rgb(s.color)
                },
            ),
        ];
        if !s.z.is_empty() {
            p.push(("ZData", mat::matrix(width, count, s.z.to_vec())));
        }
        if let Some(c) = s.indexed_patch.as_ref().and_then(|m| m.colors.as_ref()) {
            p.push(("CData", encoded(c)));
        }
        p
    };
    props.extend([
        (
            "EdgeColor",
            s.indexed_patch
                .as_ref()
                .and_then(|m| m.edge_mapped)
                .map_or_else(
                    || s.face_edge_color.map_or_else(|| mat::text("none"), rgb),
                    indexed_color,
                ),
        ),
        (
            "LineStyle",
            mat::text(match s.pattern {
                LinePattern::Solid => "-",
                LinePattern::Dashed => "--",
                LinePattern::Dotted => ":",
                LinePattern::DashDot => "-.",
                LinePattern::None => "none",
            }),
        ),
        ("DisplayName", mat::text(&s.label)),
        ("Visible", mat::text(if s.visible { "on" } else { "off" })),
    ]);
    if let Some(a) = s.face_alpha {
        props.push(("FaceAlpha", num(&[a])));
    }
    if let Some(a) = s.edge_alpha {
        props.push(("EdgeAlpha", num(&[a])));
    }
    if let Some(w) = s.line_width {
        props.push(("LineWidth", num(&[w])));
    }
    Ok(props)
}
/// What the engine runs to import one FIG patch: the `mr_<key>` assignments in
/// property order, then `command` (`h=patch('Faces',mr_Faces,...)`) on a copy
/// of the figure. `error` is a decode error met after `assignments`; the engine
/// returns it before running `command`.
pub struct FigPatchScript {
    pub assignments: Vec<(&'static str, FigPatchValue)>,
    pub error: Option<String>,
    pub command: String,
    /// `MatRustGouraud`: the new patch's indexed mesh interpolates when nonzero.
    pub gouraud: Option<f64>,
}
pub enum FigPatchValue {
    /// A char literal body, quotes already doubled.
    Text(String),
    Matrix(crate::Matrix),
}

/// Engine hook that sets `figure` to the figure after the engine's bounded
/// `patch` constructor ran `script` (`engine::figure_files::run_fig_patch`).
pub type FigPatchHook = fn(&mut Figure, FigPatchScript) -> Result<()>;

static FIG_PATCH_HOOK: std::sync::OnceLock<FigPatchHook> = std::sync::OnceLock::new();

/// Registered by the engine group on `Engine::default()` (first call wins).
pub fn set_fig_patch_hook(hook: FigPatchHook) {
    let _ = FIG_PATCH_HOOK.set(hook);
}

/// Data-only FIG patch import. The geometry checks are here; the patch itself is
/// built by the engine's `patch` constructor (through the registered `FigPatchHook`).
pub(super) fn decode(
    node: &Fields<'_>,
    f: &mut Figure,
    points: usize,
    series: usize,
) -> Result<()> {
    let p = object(field(node, "properties")?)?;
    let mut script = FigPatchScript {
        assignments: Vec::new(),
        error: None,
        command: String::from("h=patch("),
        gouraud: None,
    };
    let mut first = true;
    for key in [
        "Faces",
        "Vertices",
        "XData",
        "YData",
        "ZData",
        "FaceVertexCData",
        "CData",
        "FaceColor",
        "EdgeColor",
        "FaceAlpha",
        "EdgeAlpha",
        "LineWidth",
        "LineStyle",
        "DisplayName",
        "Visible",
    ] {
        let Some(value) = p.get(key) else {
            continue;
        };
        if value.len() == 0 && matches!(value, Value::Number { .. }) {
            continue;
        }
        if !first {
            script.command.push(',');
        }
        first = false;
        script.command.push_str(&format!("'{key}',mr_{key}"));
        if let Some(text) = value.text() {
            // Text is parsed as a literal only after escaping quotes.
            let literal = text.replace('\'', "''");
            script.assignments.push((key, FigPatchValue::Text(literal)));
        } else {
            let m = match numeric(value) {
                Ok(m) => m,
                Err(error) => {
                    script.error = Some(error);
                    break;
                }
            };
            if matches!(key, "XData" | "Faces")
                && (m.len() + f.point_count() > points || f.series.len() >= series)
            {
                script.error = Some("FIG patch exceeds figure budget".into());
                break;
            }
            script.assignments.push((key, FigPatchValue::Matrix(m)));
        }
    }
    script.command.push_str(");");
    script.gouraud = p.get("MatRustGouraud").and_then(|v| v.number(0));
    match FIG_PATCH_HOOK.get() {
        Some(hook) => hook(f, script),
        None => Err("FIG patch import needs the engine (no hook registered)".into()),
    }
}
