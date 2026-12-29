//! Ordinary legend handles and explicit series subsets; no exporter detection.
use super::{Engine, GraphicsArray, GraphicsHandle, GraphicsKind, Located, Result, Value, text};
use crate::{
    Array, CellArray, CharacterRow, ObjectIdentity,
    plot::{Axes, Figure, LegendLocation, LegendState},
};
use std::sync::Arc;

fn property(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "location"
            | "visible"
            | "autoupdate"
            | "interpreter"
            | "string"
            | "box"
            | "numcolumns"
            | "orientation"
            | "color"
            | "textcolor"
            | "edgecolor"
            | "fontsize"
            | "fontweight"
            | "fontangle"
    )
}
fn on_off(value: &Value) -> Result<bool> {
    match text(value)?.to_ascii_lowercase().as_str() {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("Legend option must be on or off".into()),
    }
}

impl Engine {
    fn legend_labels(&self, value: &Value) -> Result<Vec<String>> {
        let values = match value {
            Value::Container(Array::Cell(cell)) => {
                if cell.len() > crate::script_containers::MAX_CELL_SLOTS
                    || (!cell.is_empty() && cell.rows() != 1 && cell.cols() != 1)
                {
                    return Err("Legend labels require a cell vector of character rows".into());
                }
                let mut labels = Vec::new();
                for i in 0..cell.len() {
                    self.check_cancel()?;
                    let label = match cell.get_linear(i)?.as_ref() {
                        Array::Character(row) => row.to_utf8(&self.cancel)?,
                        Array::Str(s) if s.len() == 1 => {
                            s.data()[0].as_deref().unwrap_or_default().to_owned()
                        }
                        _ => return Err("Each legend label must be a character row".into()),
                    };
                    if label.len() > 4096 {
                        return Err("Legend label exceeds 4096 UTF-8 bytes".into());
                    }
                    labels.push(label);
                }
                labels
            }
            Value::Text(label) | Value::QuotedString(label) => vec![label.clone()],
            Value::Container(Array::Str(labels)) => labels
                .data()
                .iter()
                .map(|label| label.as_deref().unwrap_or_default().to_owned())
                .collect(),
            _ => {
                return Err(
                    "Legend labels require character text or a cell vector of character rows"
                        .into(),
                );
            }
        };
        if values.iter().any(|s| s.len() > 4096) {
            return Err("Legend label exceeds 4096 UTF-8 bytes".into());
        }
        Ok(values)
    }
    fn apply_legend_labels(&self, axes: &mut Axes, labels: Vec<String>) -> Result<()> {
        let indices: Vec<_> = axes.legend_members().map(|(i, _)| i).collect();
        if labels.len() != indices.len() {
            return Err("Provide exactly one label per selected legend series".into());
        }
        for (index, label) in indices.into_iter().zip(labels) {
            self.check_cancel()?;
            axes.set_legend_label(index, label);
        }
        Ok(())
    }
    fn apply_legend_properties(&self, axes: &mut Axes, args: &[Value]) -> Result<()> {
        if args.len() > 32 || !args.len().is_multiple_of(2) {
            return Err("Legend accepts at most 16 property/value pairs".into());
        }
        for pair in args.as_chunks::<2>().0 {
            self.check_cancel()?;
            match text(&pair[0])?.to_ascii_lowercase().as_str() {
                "location"=>{
                    let location=LegendLocation::parse(text(&pair[1])?)?;
                    if location!=axes.legend_location && let Some(placement)=&mut axes.placement {placement.imported_solved=false;}
                    axes.legend_location=location;
                },
                "color" => {
                    let style = axes.colors.get_or_insert_with(Default::default).legend.get_or_insert_with(Default::default);
                    if matches!(&pair[1], Value::Text(s) if s.eq_ignore_ascii_case("none")) {
                        style.background = None;
                        style.background_none = true;
                    } else {
                        style.background = Some(super::dot_syntax::any_rgb(&pair[1], &self.cancel)?);
                        style.background_none = false;
                    }
                },
                "textcolor" => {
                    let rgb = super::dot_syntax::any_rgb(&pair[1], &self.cancel)?;
                    let style = axes.colors.get_or_insert_with(Default::default).legend.get_or_insert_with(Default::default);
                    style.text = Some(rgb);
                },
                "edgecolor" => {
                    let style = axes.colors.get_or_insert_with(Default::default).legend.get_or_insert_with(Default::default);
                    if matches!(&pair[1], Value::Text(s) if s.eq_ignore_ascii_case("none")) {
                        style.border = None;
                        style.border_none = true;
                    } else {
                        style.border = Some(super::dot_syntax::any_rgb(&pair[1], &self.cancel)?);
                        style.border_none = false;
                    }
                },
                "visible"=>axes.legend=on_off(&pair[1])?,
                "autoupdate"=>axes.legend_state.as_mut().ok_or("Legend object is absent")?.auto_update=on_off(&pair[1])?,
                "string"=>self.apply_legend_labels(axes,self.legend_labels(&pair[1])?)?,
                "interpreter" => axes.extras.legend_interpreter = crate::plot::text_markup::Interpreter::parse(text(&pair[1])?)?,
                "numcolumns" => {
                    let v = super::dot_syntax::real_scalar(&pair[1], "NumColumns")?;
                    if v < 1. || v.fract() != 0. || v > usize::MAX as f64 {
                        return Err("Legend NumColumns must be a positive integer".into());
                    }
                    axes.extras.legend_num_columns = Some(v as usize);
                }
                "orientation" => {
                    let orientation = crate::plot::LegendOrientation::parse(text(&pair[1])?)?;
                    axes.extras.legend_orientation = orientation;
                    if orientation == crate::plot::LegendOrientation::Horizontal {
                        axes.extras.legend_num_columns = None;
                    }
                }
                "box" => axes.extras.legend_box = crate::plot::LegendBox::parse(text(&pair[1])?)?,
                "fontsize" => {
                    let size = super::dot_syntax::real_scalar(&pair[1], "FontSize")?;
                    crate::plot::validate_font_size(size)?;
                    axes.extras.legend_style.font_size = Some(size);
                }
                "fontweight" => {
                    axes.extras.legend_style.bold =
                        Some(super::dot_syntax::text_font_weight(&pair[1])?);
                }
                "fontangle" => {
                    axes.extras.legend_style.italic =
                        Some(super::dot_syntax::text_font_angle(&pair[1])?);
                }
                _=>return Err("Legend supports Location, Visible, AutoUpdate, String, Color, TextColor, EdgeColor, Interpreter, NumColumns, Orientation, Box, FontSize, FontWeight and FontAngle; no property change was published".into()),
            }
        }
        Ok(())
    }
    fn finish_legend_update(
        &mut self,
        id: u32,
        mut figure: Figure,
        previous: &ObjectIdentity,
    ) -> Result<()> {
        // The edited legend belongs to the currently targeted axes. Initialize
        // its held allocation before restoring the caller's active axes.
        figure.prepare_legend_layout()?;
        let position = figure
            .all_axes()
            .find(|(_, a)| a.identity.same_object(previous))
            .map(|(p, _)| p)
            .ok_or("Legend edit removed the active axes")?;
        super::select_live_axes(&mut figure, position)?;
        figure.validate()?;
        #[cfg(test)]
        super::tests::before_property_publish(&self.cancel);
        self.check_cancel()?;
        self.publish_graphics_figure(id, figure);
        Ok(())
    }
    pub(super) fn legend_object_call(
        &mut self,
        args: &[Value],
        out: &mut super::Execution,
    ) -> Result<Value> {
        self.check_cancel()?;
        if args.len() > crate::script_containers::MAX_CELL_SLOTS + 34 {
            return Err("Legend call exceeds bounded labels and properties".into());
        }
        let mut start = 0;
        let mut target = None;
        if let Some(Value::Container(Array::Graphics(handles))) = args.first()
            && handles.len() == 1
            && handles.scalar_handle()?.kind() == GraphicsKind::Axes
        {
            target = Some(self.locate_graphics(handles.scalar_handle()?)?);
            start = 1;
        }
        let mut subset = None;
        let mut selected = std::collections::HashSet::new();
        if let Some(Value::Container(Array::Graphics(handles))) = args.get(start) {
            if handles.len() > crate::plot::MAX_PLOT_SERIES
                || (!handles.is_empty() && handles.rows() != 1 && handles.cols() != 1)
            {
                return Err("Legend subset requires a bounded vector of series handles".into());
            }
            let mut members = Vec::new();
            for i in 0..handles.len() {
                self.check_cancel()?;
                let h = handles.get_linear(i)?;
                if !matches!(h.kind(), GraphicsKind::Series | GraphicsKind::ConstantLine) {
                    return Err(
                        "Legend subset accepts only series and constant line handles".into(),
                    );
                }
                let located = self.locate_graphics(h)?;
                if target.is_some_and(|t: Located| {
                    t.figure != located.figure || t.position != located.position
                }) {
                    return Err("Legend members must belong to one target axes".into());
                }
                if !selected.insert(h.object.recovery_key()) {
                    return Err("Legend subset contains a duplicate handle".into());
                }
                target = Some(located);
                members.push(h.object.clone());
            }
            subset = Some(members);
            start += 1;
        } else if let Some(Value::Matrix(empty)) = args.get(start)
            && empty.is_empty()
        {
            subset = Some(Vec::new());
            start += 1;
        }
        let id = target.map_or(self.current_figure, |t| t.figure);
        let is_uiaxes = super::super::ui_components::is_uiaxes_fig_id(id);
        if !is_uiaxes && !self.figures().any(|(n, _)| n == id) && self.figure_ids().len() >= 16 {
            return Err("Legend would exceed 16 figures".into());
        }
        let mut figure = if is_uiaxes {
            self.graphics_figure(id)?.clone()
        } else {
            self.figures()
                .find(|(n, _)| *n == id)
                .map(|(_, f)| f.clone())
                .unwrap_or_default()
        };
        figure.validate()?;
        figure.activate_tile();
        let previous = figure.axes.identity.clone();
        if let Some(target) = target {
            super::select_live_axes(&mut figure, target.position.unwrap())?;
        }
        let tail = &args[start..];
        let mut labels_end = tail.len();
        while labels_end >= 2 && matches!(&tail[labels_end-2],Value::Text(name) if property(name)) {
            labels_end -= 2;
        }
        // Legacy numeric location as last argument: -1 northeastoutside, 0 best,
        // 1 northeast, 2 northwest, 3 southwest, 4 southeast.
        let mut legacy_location = None;
        if labels_end == tail.len()
            && labels_end >= 1
            && let Value::Matrix(m) = &tail[labels_end - 1]
            && m.len() == 1
            && m.rows() == 1
            && m.cols() == 1
        {
            let v = m.as_scalar()?;
            if v.is_finite() && v.fract() == 0. {
                let loc = match v as i64 {
                    -1 => Some(LegendLocation::Northeastoutside),
                    0 => Some(LegendLocation::Best),
                    1 => Some(LegendLocation::Northeast),
                    2 => Some(LegendLocation::Northwest),
                    3 => Some(LegendLocation::Southwest),
                    4 => Some(LegendLocation::Southeast),
                    _ => None,
                };
                if let Some(loc) = loc {
                    legacy_location = Some(loc);
                    labels_end -= 1;
                } else {
                    return Err(
                        "Unsupported numeric legend location; supported values are -1, 0, 1, 2, 3, 4"
                            .into(),
                    );
                }
            }
        }
        let command = if subset.is_none() && labels_end == 1 {
            match &tail[0] {
                Value::Text(s)
                    if matches!(
                        s.to_ascii_lowercase().as_str(),
                        "off" | "hide" | "show" | "on" | "toggle"
                    ) =>
                {
                    Some(s.to_ascii_lowercase())
                }
                _ => None,
            }
        } else {
            None
        };
        if command.as_deref() == Some("off") {
            if labels_end != tail.len() {
                return Err("legend off does not accept properties".into());
            }
            figure.axes.legend = false;
            figure.axes.legend_state = None;
            figure.axes.extras.legend_title = None;
            figure.axes.extras.legend_num_columns = None;
            figure.axes.extras.legend_orientation = Default::default();
            figure.axes.extras.legend_box = Default::default();
            figure.axes.extras.legend_style = Default::default();
            if let Some(colors) = &mut figure.axes.colors {
                colors.legend = None;
            }
            let result = GraphicsArray::from_shared(0, 0, Vec::new(), &self.cancel)?;
            self.finish_legend_update(id, figure, &previous)?;
            return Ok(Value::Container(result.into()));
        }
        if figure.axes.legend_state.is_none() {
            figure.axes.legend_state = Some(LegendState {
                identity: ObjectIdentity::default(),
                members: figure.axes.default_legend_members(),
                auto_update: true,
            });
            figure.axes.name_constant_lines_in_legend();
        }
        figure.axes.extras.legend_title.get_or_insert_with(|| {
            let mut title = crate::plot::TextObject::new(0., 0., String::new());
            title.bold = true;
            title
        });
        let every = figure.axes.default_legend_members();
        let state = figure.axes.legend_state.as_mut().unwrap();
        if let Some(members) = subset {
            state.members = members;
        } else if command.is_none() && labels_end != 0 {
            state.members = every;
        }
        let mut ignore_extra = false;
        if command.is_none() && labels_end != 0 {
            let labels = if labels_end == 1 {
                self.legend_labels(&tail[0])?
            } else {
                let mut labels = Vec::new();
                for value in &tail[..labels_end] {
                    self.check_cancel()?;
                    let label = text(value)?;
                    if label.len() > 4096 {
                        return Err("Legend label exceeds 4096 UTF-8 bytes".into());
                    }
                    labels.push(label.to_owned());
                }
                labels
            };
            let mut labels = labels;
            let members = &mut state.members;
            ignore_extra = labels.len() > members.len();
            labels.truncate(members.len());
            members.truncate(labels.len());
            self.apply_legend_labels(&mut figure.axes, labels)?;
        }
        figure.axes.legend = match command.as_deref() {
            Some("hide") => false,
            Some("toggle") => !figure.axes.legend,
            _ => true,
        };
        if let Some(location) = legacy_location {
            if location != figure.axes.legend_location
                && let Some(placement) = &mut figure.axes.placement
            {
                placement.imported_solved = false;
            }
            figure.axes.legend_location = location;
        } else {
            self.apply_legend_properties(&mut figure.axes, &tail[labels_end..])?;
        }
        let state = figure.axes.legend_state.as_ref().unwrap();
        let result = GraphicsArray::scalar(
            GraphicsHandle::legend(&figure.identity, &figure.axes.identity, &state.identity),
            &self.cancel,
        )?;
        self.finish_legend_update(id, figure, &previous)?;
        if ignore_extra {
            self.lang_utils_call(
                "warning",
                &[Value::Text("Ignoring extra legend entries.".into())],
                out,
            )?;
        }
        Ok(Value::Container(result.into()))
    }
    pub(super) fn get_legend_property(&self, located: Located, args: &[Value]) -> Result<Value> {
        if args.len() != 1 {
            return Err("get requires one explicit legend property".into());
        }
        let figure = self.graphics_figure(located.figure)?;
        let (_, axes) = figure
            .all_axes()
            .find(|(p, _)| Some(*p) == located.position)
            .ok_or("Legend axes no longer exists")?;
        let state = axes
            .legend_state
            .as_ref()
            .ok_or("Legend no longer exists")?;
        let value=match text(&args[0])?.to_ascii_lowercase().as_str() {
            "title" => {
                let title = axes.extras.legend_title.as_ref().ok_or("Legend title no longer exists")?;
                return Ok(Value::Container(GraphicsArray::scalar(GraphicsHandle::axes_object(
                    &figure.identity, &axes.identity, &title.identity, GraphicsKind::Text
                ), &self.cancel)?.into()));
            },
            "color" | "textcolor" | "edgecolor" => {
                let prop = text(&args[0])?.to_ascii_lowercase();
                let legend_colors = axes.legend_colors();
                if prop == "color" && legend_colors.background_none {
                    return Ok(Value::Text("none".into()));
                }
                if prop == "edgecolor" && legend_colors.border_none {
                    return Ok(Value::Text("none".into()));
                }
                let colors = legend_colors.resolved(figure.resolve_appearance(self.graphics_theme_context));
                let index = match prop.as_str() {
                    "color" => 0, "textcolor" => 1, _ => 2,
                };
                return Ok(Value::Matrix(crate::Matrix::from_column_slice(1, 3, &colors[index])?));
            },
            "type"=>"legend", "location"=>axes.legend_location.name(),
            "visible"=>if axes.legend {"on"}else{"off"},
            "autoupdate"=>if state.auto_update {"on"}else{"off"},
            "interpreter"=>axes.extras.legend_interpreter.as_str(),
            "box"=>axes.extras.legend_box.name(),
            "orientation"=>axes.extras.legend_orientation.name(),
            "fontsize" => {
                let size = axes
                    .extras
                    .legend_style
                    .font_size
                    .unwrap_or_else(|| axes.extras.font_size.unwrap_or(10.) * 0.9);
                return Ok(Value::Matrix(crate::Matrix::from_column_slice(1, 1, &[size])?));
            }
            "fontweight" => if axes.extras.legend_style.bold.unwrap_or(false) { "bold" } else { "normal" },
            "fontangle" => if axes.extras.legend_style.italic.unwrap_or(false) { "italic" } else { "normal" },
            "numcolumns"=>{
                let cols = axes.extras.legend_num_columns.unwrap_or_else(|| {
                    if axes.extras.legend_orientation == crate::plot::LegendOrientation::Horizontal {
                        axes.legend_entries().count().max(1)
                    } else {
                        1
                    }
                });
                return Ok(Value::Matrix(crate::Matrix::from_column_slice(1, 1, &[cols as f64])?));
            },
            "string"=>{
                let mut labels=Vec::new();
                for (_,series) in axes.legend_members() {self.check_cancel()?;labels.push(Arc::new(CharacterRow::from_text(&series.label,&self.cancel)?.into()));}
                return Ok(Value::Container(CellArray::from_shared(labels.len(),1,labels,&self.cancel)?.into()));
            },
            _=>return Err("Unsupported legend query; supported properties are Type, Location, Visible, AutoUpdate, String, Color, TextColor, EdgeColor, Interpreter, NumColumns, Orientation and Box".into()),
        };
        Ok(Value::Text(value.into()))
    }
    pub(super) fn set_legend_properties(&mut self, located: Located, args: &[Value]) -> Result<()> {
        let mut figure = self.graphics_figure(located.figure)?.clone();
        let previous = figure.axes.identity.clone();
        super::select_live_axes(&mut figure, located.position.unwrap())?;
        self.apply_legend_properties(&mut figure.axes, args)?;
        self.finish_legend_update(located.figure, figure, &previous)
    }
}
