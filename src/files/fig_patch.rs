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
pub(super) fn decode(
    node: &Fields<'_>,
    f: &mut Figure,
    points: usize,
    series: usize,
) -> Result<()> {
    let p = object(field(node, "properties")?)?;
    let mut engine = crate::Engine::default();
    engine.figure = Some(f.clone());
    let mut command = String::from("h=patch(");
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
            command.push(',');
        }
        first = false;
        command.push_str(&format!("'{key}',mr_{key}"));
        if let Some(text) = value.text() {
            // Text is parsed as a literal only after escaping quotes.
            let literal = text.replace('\'', "''");
            engine.execute(&format!("mr_{key}='{literal}';"))?;
        } else {
            let m = numeric(value)?;
            if matches!(key, "XData" | "Faces")
                && (m.len() + f.point_count() > points || f.series.len() >= series)
            {
                return Err("FIG patch exceeds figure budget".into());
            }
            engine.variables.insert(format!("mr_{key}"), m);
        }
    }
    command.push_str(");");
    engine.execute(&command)?;
    if let Some(value) = p.get("MatRustGouraud").and_then(|v| v.number(0))
        && let Some(mesh) = engine
            .figure
            .as_mut()
            .and_then(|f| f.series.last_mut())
            .and_then(|s| s.indexed_patch.as_mut())
    {
        mesh.interpolate = value != 0.;
    }
    // Keep remapped earlier patches too: adding another CData source can widen auto CLim.
    *f = engine.figure.take().ok_or("Missing FIG patch figure")?;
    Ok(())
}
