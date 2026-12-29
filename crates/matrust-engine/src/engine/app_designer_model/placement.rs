//! Which component may stand in which container, and the sizes the containers
//! have when the app opens. The design canvas needs both: it shows a container
//! at another size than the app does.
use super::{
    AppComponent, AppComponentKind, AppGridTrack, AppModel, AppProblem, AppValue, codegen,
};

/// Space around and between the cells of a `uigridlayout` that sets neither.
const GRID_GAP: f64 = 10.0;
/// What a track of size `'fit'` gets when nothing is known about its content.
const FIT_HEIGHT: f64 = 28.0;
const FIT_WIDTH: f64 = 80.0;
/// What the frame and the title of a panel, or the row with the names of the
/// tabs, take from the height, and the frame from the width.
const TITLE: f64 = 48.0;
const FRAME: f64 = 18.0;
/// Room for a short text in a component placed with the pointer.
const TEXT_WIDTH: f64 = 120.0;
/// Components placed with the pointer stand on multiples of this.
const STEP: f64 = 8.0;

/// Why `kind` cannot be placed directly in `parent`; `None` as parent is the
/// figure or its grid. The text follows the name of the component.
pub fn parent_problem(
    kind: AppComponentKind,
    parent: Option<AppComponentKind>,
) -> Option<&'static str> {
    use AppComponentKind::{ButtonGroup, RadioButton, Tab, TabGroup};
    match (kind, parent) {
        (Tab, Some(TabGroup)) | (RadioButton, Some(ButtonGroup)) => None,
        (Tab, _) => Some("must be in a Tab Group. Place a Tab Group, then add the Tab to it."),
        (RadioButton, _) => {
            Some("must be in a Button Group. Place a Button Group, then add the button to it.")
        }
        (_, Some(TabGroup)) => Some("cannot be in a Tab Group itself, only in one of its tabs."),
        _ => None,
    }
}

/// The sizes of grid tracks that share `room`, gaps not included.
pub fn track_sizes(tracks: &[AppGridTrack], room: f64, gap: f64, fit: f64) -> Vec<f64> {
    let fixed = |track: &AppGridTrack| match track {
        AppGridTrack::Pixels(px) => px.max(0.0),
        AppGridTrack::Fit => fit,
        AppGridTrack::Weight(_) => 0.0,
    };
    let weight = |track: &AppGridTrack| match track {
        AppGridTrack::Weight(w) => w.max(0.0),
        _ => 0.0,
    };
    let taken = tracks.iter().map(fixed).sum::<f64>() + gap * tracks.len().saturating_sub(1) as f64;
    let shares = tracks.iter().map(weight).sum::<f64>();
    let left = (room - taken).max(0.0);
    tracks
        .iter()
        .map(|track| match track {
            AppGridTrack::Weight(_) if shares > 0.0 => left * weight(track) / shares,
            _ => fixed(track),
        })
        .collect()
}

/// Reads track sizes as they are typed: `1x, 40, fit`.
pub fn parse_track_list(text: &str) -> Result<Vec<AppGridTrack>, String> {
    let mut tracks = Vec::new();
    for word in text
        .split([',', ' ', '{', '}', '\'', '"'])
        .filter(|word| !word.is_empty())
    {
        let number = |digits: &str| {
            digits
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite() && *value > 0.0)
        };
        let track = if word.eq_ignore_ascii_case("fit") {
            Some(AppGridTrack::Fit)
        } else if let Some(share) = word.strip_suffix(['x', 'X']) {
            number(share).map(AppGridTrack::Weight)
        } else {
            number(word).map(AppGridTrack::Pixels)
        };
        tracks.push(track.ok_or_else(|| {
            format!("'{word}' is not a size. Use 1x or 2x for a share, 40 for pixels, or fit.")
        })?);
    }
    if tracks.is_empty() {
        return Err("Enter at least one size, such as 1x, 40 or fit.".into());
    }
    Ok(tracks)
}

/// Writes track sizes the way [`parse_track_list`] reads them.
pub fn format_track_list(tracks: &[AppGridTrack]) -> String {
    tracks
        .iter()
        .map(|track| match track {
            AppGridTrack::Pixels(px) => format!("{px}"),
            AppGridTrack::Weight(w) => format!("{w}x"),
            AppGridTrack::Fit => "fit".into(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether `value` can be the value of a component with these properties.
fn value_fits(component: &AppComponent, value: &AppValue) -> bool {
    match value {
        AppValue::Text(text) => component
            .props
            .items
            .as_ref()
            .is_none_or(|items| items.contains(text)),
        AppValue::Number(number) => component
            .props
            .limits
            .is_none_or(|[low, high]| (low..=high).contains(number)),
        AppValue::Bool(_) | AppValue::Lines(_) => true,
    }
}

/// Keeps `Value` inside new `Items` or `Limits`. An app whose value is not one of
/// its items does not start. `old_items` tells which item was renamed.
pub(super) fn follow_domain(component: &mut AppComponent, old_items: Option<&[String]>) {
    let Some(value) = &component.props.value else {
        return;
    };
    if value_fits(component, value) {
        return;
    }
    component.props.value = match value {
        AppValue::Text(text) => {
            let items = component.props.items.as_deref().unwrap_or_default();
            old_items
                .and_then(|old| old.iter().position(|item| item == text))
                .and_then(|place| items.get(place))
                .or_else(|| items.first())
                .cloned()
                .map(AppValue::Text)
        }
        AppValue::Number(number) => component
            .props
            .limits
            .map(|[low, high]| AppValue::Number(number.clamp(low, high))),
        other => Some(other.clone()),
    };
}

/// Reports a value outside the items or the limits.
pub(super) fn value_problem(component: &AppComponent) -> Option<AppProblem> {
    let value = component.props.value.as_ref()?;
    if value_fits(component, value) {
        return None;
    }
    let name = &component.name;
    match value {
        AppValue::Text(text) => Some(AppProblem::new(
            "value_not_in_items",
            format!(
                "Component '{name}' has the Value '{text}', which is not one of its Items ({}).",
                component.props.items.as_ref()?.join(", ")
            ),
        )),
        AppValue::Number(number) => {
            let [low, high] = component.props.limits?;
            let write = |x| codegen::format_number(x).unwrap_or_default();
            Some(AppProblem::new(
                "value_outside_limits",
                format!(
                    "Component '{name}' has the Value {}, which is outside its Limits [{} {}].",
                    write(*number),
                    write(low),
                    write(high)
                ),
            ))
        }
        AppValue::Bool(_) | AppValue::Lines(_) => None,
    }
}

impl AppModel {
    /// The container component `component` stands in; `None` in the figure or its grid.
    pub fn container_of(&self, component: &AppComponent) -> Option<&AppComponent> {
        self.component(component.parent.as_deref()?)
    }

    pub fn children_of<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a AppComponent> {
        self.components
            .iter()
            .filter(move |component| component.parent.as_deref() == Some(name))
    }

    /// `component` and the containers around it, from the inside to the outside.
    pub fn with_containers<'a>(
        &'a self,
        component: &'a AppComponent,
    ) -> impl Iterator<Item = &'a AppComponent> {
        // A damaged file can name containers in a circle.
        std::iter::successors(Some(component), |inner| self.container_of(inner))
            .take(self.components.len())
    }

    /// Why `component` cannot stand where it is, as a sentence.
    pub(super) fn placement_problem(&self, component: &AppComponent) -> Option<String> {
        let parent = self.container_of(component).map(|parent| parent.kind);
        let why = parent_problem(component.kind, parent)?;
        Some(format!(
            "{} '{}' {why}",
            component.kind.display_name(),
            component.name
        ))
    }

    /// Width and height a component has when the app opens.
    pub fn opening_size(&self, component: &AppComponent) -> [f64; 2] {
        if component.kind == AppComponentKind::Tab
            && let Some(group) = self.container_of(component)
            && group.kind == AppComponentKind::TabGroup
        {
            return self.opening_size(group);
        }
        let [_, _, width, height] = self.figure.position;
        match (&self.grid, component.grid_row, component.grid_column) {
            (Some(grid), Some(row), Some(column)) if self.is_in_root_grid(component) => {
                let span = |tracks: &[AppGridTrack], room: f64, fit, first: usize, last: usize| {
                    let sizes = track_sizes(tracks, room - 2.0 * GRID_GAP, GRID_GAP, fit);
                    let cells = sizes.iter().take(last).skip(first.saturating_sub(1));
                    cells.sum::<f64>() + GRID_GAP * last.saturating_sub(first) as f64
                };
                [
                    span(
                        &grid.column_width,
                        width,
                        FIT_WIDTH,
                        column.start(),
                        column.end(),
                    ),
                    span(&grid.row_height, height, FIT_HEIGHT, row.start(), row.end()),
                ]
            }
            _ => [component.position[2], component.position[3]],
        }
    }

    /// Width and height inside a container, below its title or its tabs.
    pub fn opening_inner_size(&self, container: &AppComponent) -> [f64; 2] {
        let [width, height] = self.opening_size(container);
        [(width - FRAME).max(STEP), (height - TITLE).max(STEP)]
    }

    /// `Position` for a new `kind` in `container`. `at` is the place of its upper
    /// left corner as parts of the width and height. Radio buttons stand in a column and
    /// are as wide as their group.
    pub fn position_in(
        &self,
        container: &AppComponent,
        kind: AppComponentKind,
        at: [f64; 2],
    ) -> [f64; 4] {
        let [width, height] = self.opening_inner_size(container);
        let [_, _, own_width, own_height] = kind.default_position();
        // The text of these needs more room than their default size has.
        let own_width = match kind {
            AppComponentKind::RadioButton => width,
            AppComponentKind::Label | AppComponentKind::CheckBox | AppComponentKind::Switch => {
                own_width.max(TEXT_WIDTH)
            }
            _ => own_width,
        }
        .min((width - 2.0 * STEP).max(STEP));
        let own_height = own_height.min((height - 2.0 * STEP).max(1.0));
        if kind == AppComponentKind::RadioButton {
            let taken = self.children_of(&container.name).count() as f64;
            let below_top = STEP + own_height + taken * (own_height + 2.0);
            let bottom = (height - below_top).max(0.0).floor();
            return [STEP, bottom, own_width, own_height];
        }
        let snap = |x: f64, room: f64| ((x / STEP).round() * STEP).min(room).max(0.0).floor();
        let left = snap(at[0] * width, width - own_width);
        let top = snap(at[1] * height, height - own_height);
        let bottom = (height - top - own_height).max(0.0).floor();
        [left, bottom, own_width, own_height]
    }
}
