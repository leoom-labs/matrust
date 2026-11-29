//! Quiver properties share the ordinary Line styling and tessellated data view.
use super::{Engine, Value, quiver_geometry, text};
use crate::{
    GraphicsHandle, Matrix, Result,
    plot::{Axes, Figure, PlotKind, QuiverData, Series},
};

pub(in crate::engine) fn get(data: &QuiverData, name: &str) -> Option<Value> {
    let flag = |v| Value::Text(if v { "on" } else { "off" }.into());
    Some(match name {
        "type" => Value::Text("quiver".into()),
        "udata" => Value::Matrix(data.u.clone()),
        "vdata" => Value::Matrix(data.v.clone()),
        "wdata" => Value::Matrix(data.w.clone().unwrap_or_else(|| Matrix::scalar(0.))),
        "autoscale" => flag(data.auto_scale),
        "autoscalefactor" => Value::Matrix(Matrix::scalar(data.auto_scale_factor)),
        "maxheadsize" => Value::Matrix(Matrix::scalar(data.max_head_size)),
        "showarrowhead" => flag(data.show_arrow_head),
        "marker" => Value::Text(data.marker.clone().unwrap_or_else(|| "none".into())),
        _ => return None,
    })
}

pub(in crate::engine) fn set(
    e: &Engine,
    figure: &mut Figure,
    h: &GraphicsHandle,
    args: &[Value],
) -> Result<bool> {
    let Some(axes_id) = &h.axes else {
        return Ok(false);
    };
    let Some(axes) = figure
        .all_axes_mut()
        .find(|a| a.identity.same_object(axes_id))
    else {
        return Ok(false);
    };
    let Some(index) = axes
        .series
        .iter()
        .position(|s| s.identity.same_object(&h.object) && s.quiver.is_some())
    else {
        return Ok(false);
    };
    if !args.len().is_multiple_of(2) {
        return Err("Quiver expects property/value pairs".into());
    }
    let mut data = axes.series[index].quiver.clone().unwrap();
    let mut rest = Vec::new();
    let mut regenerate = false;
    for pair in args.as_chunks::<2>().0 {
        let name = text(&pair[0])
            .ok_or("Quiver property name must be text")?
            .to_ascii_lowercase();
        match name.as_str() {
            "autoscale" => data.auto_scale = super::on_off(&pair[1], "quiver", "AutoScale")?,
            "showarrowhead" => {
                data.show_arrow_head = super::on_off(&pair[1], "quiver", "ShowArrowHead")?
            }
            "autoscalefactor" | "maxheadsize" => {
                let value = super::scalar(e, &pair[1], "quiver", &name)?;
                if value < 0. {
                    return Err(format!("Quiver {name} must be non-negative"));
                }
                if name == "autoscalefactor" {
                    data.auto_scale_factor = value;
                } else {
                    data.max_head_size = value;
                }
            }
            "udata" | "vdata" | "wdata" => {
                let value = super::numeric(e, &pair[1], "quiver")?;
                if value.len() != data.u.len() {
                    return Err(
                        "Quiver vector data must have the same size as the coordinates".into(),
                    );
                }
                match name.as_str() {
                    "udata" => data.u = value,
                    "vdata" => data.v = value,
                    _ => {
                        if data.w.is_none() {
                            return Err("WData belongs to quiver3".into());
                        }
                        data.w = Some(value);
                    }
                }
            }
            "xdata" | "ydata" | "zdata" => {
                let value = super::numeric(e, &pair[1], "quiver")?;
                // Original base coordinates update the vector field. Expanded
                // coordinates keep the existing Line-property editing contract.
                if value.len() != data.u.len() {
                    rest.extend_from_slice(pair);
                    continue;
                }
                match name.as_str() {
                    "xdata" => data.x = value.data().to_vec().into(),
                    "ydata" => data.y = value.data().to_vec().into(),
                    _ if data.w.is_some() => data.z = Some(value.data().to_vec().into()),
                    _ => return Err("ZData belongs to quiver3".into()),
                }
            }
            "marker" => {
                let (_, props) =
                    super::super::plot_properties::Properties::parse(pair, PlotKind::Line)?;
                let mut probe = Series::new(Vec::new(), PlotKind::Line);
                props.apply(std::slice::from_mut(&mut probe), PlotKind::Line)?;
                let value = text(&pair[1]).ok_or("Marker must be text")?;
                data.marker = (!value.eq_ignore_ascii_case("none")).then(|| value.to_owned());
            }
            _ => {
                rest.extend_from_slice(pair);
                continue;
            }
        }
        regenerate = true;
    }
    if regenerate {
        let (x, y, z) = quiver_geometry(&data, &e.cancel)?;
        axes.series[index].points = x
            .into_iter()
            .zip(y)
            .map(|(x, y)| [x, y])
            .collect::<Vec<_>>()
            .into();
        axes.series[index].z = z.into();
    }
    // Apply legacy data/styling in the existing validated property machinery.
    axes.series[index].quiver = Some(data);
    let remaining = super::super::graphics_handles::dot_syntax::set_extended(e, h, figure, &rest)?;
    let axes = figure
        .all_axes_mut()
        .find(|a| a.identity.same_object(axes_id))
        .unwrap();
    let (start, props) =
        super::super::plot_properties::Properties::parse(&remaining, PlotKind::Line)?;
    if start != 0 {
        return Err("Quiver set requires property/value pairs only".into());
    }
    props.apply(&mut axes.series[index..index + 1], PlotKind::Line)?;
    sync_marker(axes, index)?;
    Ok(true)
}

fn sync_marker(axes: &mut Axes, index: usize) -> Result<()> {
    let main = &axes.series[index];
    let data = main.quiver.as_ref().unwrap();
    let old = data
        .marker_identity
        .as_ref()
        .and_then(|id| axes.series.iter().position(|s| s.identity.same_object(id)));
    if let Some(marker) = &data.marker {
        let mut helper = main.clone();
        helper.quiver = None;
        helper.identity = old.map_or_else(Default::default, |i| axes.series[i].identity.clone());
        helper.points = data
            .x
            .iter()
            .zip(data.y.iter())
            .map(|(&x, &y)| [x, y])
            .collect::<Vec<_>>()
            .into();
        helper.z = data.z.clone().unwrap_or_default();
        helper.label.clear();
        helper.legend_hidden = true;
        helper.pattern = crate::plot::LinePattern::None;
        let pairs = [Value::Text("Marker".into()), Value::Text(marker.clone())];
        let (_, props) = super::super::plot_properties::Properties::parse(&pairs, PlotKind::Line)?;
        props.apply(std::slice::from_mut(&mut helper), PlotKind::Line)?;
        axes.series[index].quiver.as_mut().unwrap().marker_identity = Some(helper.identity.clone());
        if let Some(i) = old {
            axes.series[i] = helper;
        } else {
            if axes.series.len() >= crate::plot::MAX_PLOT_SERIES {
                return Err("Quiver marker exceeds series limit".into());
            }
            axes.series.push(helper);
        }
    } else if let Some(i) = old {
        axes.series[i].visible = false;
    }
    Ok(())
}
