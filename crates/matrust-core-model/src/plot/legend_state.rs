//! Bounded ordered legend membership. Tokens retain no graph or sample buffers.
use super::{Axes, ConstantLineObject, PlotKind, Series};
use crate::{ObjectIdentity, Result};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct LegendState {
    pub identity: ObjectIdentity,
    pub members: Vec<ObjectIdentity>,
    pub auto_update: bool,
}

/// On-disk indices are local to one axes; process-local identities never escape.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct LegendMetadata {
    pub members: Vec<usize>,
    pub auto_update: bool,
    #[serde(default, skip_serializing_if = "interpreter_is_default")]
    pub interpreter: super::text_markup::Interpreter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num_columns: Option<usize>,
    #[serde(default, skip_serializing_if = "super::LegendOrientation::is_default")]
    pub orientation: super::LegendOrientation,
    #[serde(default, skip_serializing_if = "super::LegendBox::is_default")]
    pub r#box: super::LegendBox,
    #[serde(default, skip_serializing_if = "super::LabelStyle::is_default")]
    pub style: super::LabelStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<super::TextObject>,
}
fn interpreter_is_default(value: &super::text_markup::Interpreter) -> bool {
    *value == super::text_markup::Interpreter::Tex
}

/// The legend entry of an `xline` or `yline`: a series without points.
fn constant_line_entry(line: &ConstantLineObject) -> Series {
    let mut entry = Series::new(Vec::new(), PlotKind::Line);
    entry.identity = line.identity.clone();
    entry.label.clone_from(&line.display_name);
    entry.explicit_color = true;
    // The default colour of the line itself.
    let color = line.color.map_or([38; 3], |rgb| {
        rgb.map(|v| (v.clamp(0., 1.) * 255.).round() as u8)
    });
    // Neither renderer blends legend symbols, so mix the opacity in.
    let alpha = line.alpha.clamp(0., 1.);
    entry.color = color.map(|v| (f64::from(v) * alpha + 255. * (1. - alpha)).round() as u8);
    entry.pattern = line.pattern;
    entry.line_width = Some(line.line_width);
    entry.visible = line.visible;
    entry
}

impl Axes {
    /// Members are counted through the series first and then through the constant
    /// lines, so an index from `series.len()` on names a constant line.
    ///
    /// Includes empty labels for String queries and exact persistence. Renderer
    /// callers use legend_entries, which omits current-MATLAB empty labels.
    /// Without explicit legend state, series marked `legend_hidden` (chart
    /// helpers) are never members.
    pub fn legend_members(&self) -> impl Iterator<Item = (usize, Cow<'_, Series>)> {
        let lines = &self.extras.constant_lines;
        let member = move |index: usize| match self.series.get(index) {
            Some(series) => Cow::Borrowed(series),
            None => Cow::Owned(constant_line_entry(&lines[index - self.series.len()])),
        };
        let explicit = self.legend_state.as_ref().map(|state| {
            let mut indices = HashMap::with_capacity(self.series.len() + lines.len());
            for (index, identity) in self.legend_candidates().enumerate() {
                // Snapshot clones retain identity. Keep the first matching series.
                indices.entry(identity.recovery_key()).or_insert(index);
            }
            state.members.iter().filter_map(move |token| {
                let &index = indices.get(&token.recovery_key())?;
                Some((index, member(index)))
            })
        });
        let implicit = explicit.is_none().then(|| {
            (0..self.series.len() + lines.len())
                .filter(|&index| self.series.get(index).is_none_or(|s| !s.legend_hidden))
                .map(move |index| (index, member(index)))
        });
        explicit
            .into_iter()
            .flatten()
            .chain(implicit.into_iter().flatten())
    }
    pub fn legend_entries(&self) -> impl Iterator<Item = (usize, Cow<'_, Series>)> {
        self.legend_members()
            .filter(|(_, s)| !s.label.is_empty() && !s.legend_hidden)
    }
    fn legend_candidates(&self) -> impl Iterator<Item = &ObjectIdentity> {
        let lines = self.extras.constant_lines.iter().map(|l| &l.identity);
        self.series.iter().map(|s| &s.identity).chain(lines)
    }
    /// Everything `legend` lists by default, in the order of creation.
    pub fn default_legend_members(&self) -> Vec<ObjectIdentity> {
        let mut members: Vec<_> = self
            .series
            .iter()
            .filter(|s| !s.legend_hidden)
            .map(|s| s.identity.clone())
            .collect();
        for line in &self.extras.constant_lines {
            let order = line.identity.creation_order();
            let at = members
                .iter()
                .position(|m| m.creation_order() > order)
                .unwrap_or(members.len());
            members.insert(at, line.identity.clone());
        }
        members
    }
    /// Gives constant lines without a name the `dataN` of their place in the legend,
    /// as plotted series have it from the start.
    pub fn name_constant_lines_in_legend(&mut self) {
        let unnamed: Vec<_> = self
            .legend_members()
            .enumerate()
            .filter(|(_, (index, entry))| *index >= self.series.len() && entry.label.is_empty())
            .map(|(place, (index, _))| (index, format!("data{}", place + 1)))
            .collect();
        for (index, name) in unnamed {
            self.set_legend_label(index, name);
        }
    }
    /// The label of a legend member; `index` as in [`Self::legend_members`].
    pub fn set_legend_label(&mut self, index: usize, label: String) {
        if let Some(series) = self.series.get_mut(index) {
            series.label = label;
        } else if let Some(line) = self
            .extras
            .constant_lines
            .get_mut(index - self.series.len())
        {
            line.display_name = label;
        }
    }
    /// What a click in the legend shows and hides, indexed like its members.
    pub fn legend_visibility(&self) -> Vec<bool> {
        let lines = self.extras.constant_lines.iter().map(|l| l.visible);
        self.series.iter().map(|s| s.visible).chain(lines).collect()
    }
    pub fn set_legend_visibility(&mut self, visible: &[bool]) {
        let lines = self.extras.constant_lines.iter_mut();
        for (target, &visible) in self
            .series
            .iter_mut()
            .map(|s| &mut s.visible)
            .chain(lines.map(|l| &mut l.visible))
            .zip(visible)
        {
            *target = visible;
        }
    }
    /// Objects that no longer exist leave the legend.
    pub fn retain_legend_members(&mut self) {
        let live: HashSet<_> = self.legend_candidates().map(|i| i.recovery_key()).collect();
        if let Some(state) = &mut self.legend_state {
            state.members.retain(|m| live.contains(&m.recovery_key()));
        }
    }
    pub(super) fn validate_legend_state(&self) -> Result<()> {
        if let Some(state) = &self.legend_state {
            let mut members: HashSet<_> =
                self.legend_candidates().map(|i| i.recovery_key()).collect();
            if state.members.len() > members.len() {
                return Err("Legend exceeds axes membership".into());
            }
            let mut seen = HashSet::new();
            for token in &state.members {
                if !seen.insert(token.recovery_key()) {
                    return Err("Legend contains a duplicate series".into());
                }
                if !members.remove(&token.recovery_key()) {
                    return Err("Legend member does not belong to its axes".into());
                }
            }
        }
        Ok(())
    }
    pub(super) fn same_legend_metadata(&self, other: &Self) -> bool {
        match (&self.legend_state, &other.legend_state) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.auto_update == b.auto_update
                    && a.members.len() == b.members.len()
                    && self
                        .legend_members()
                        .map(|(i, _)| i)
                        .eq(other.legend_members().map(|(i, _)| i))
            }
            _ => false,
        }
    }
    /// GUI series deletion is an atomic metadata edit; identity-based order
    /// survives unrelated swaps. Removed objects always leave the legend.
    pub fn remove_series(&mut self, index: usize) -> Result<Series> {
        let series = self.series.get(index).ok_or("Series index out of range")?;
        if let Some(state) = &mut self.legend_state {
            state.members.retain(|id| !id.same_object(&series.identity));
        }
        let identity = series.identity.clone();
        self.remove_baseline_member(&identity);
        self.extras.append_cache = Default::default();
        Ok(self.series.remove(index))
    }
    pub(crate) fn legend_metadata(&self) -> Option<LegendMetadata> {
        self.legend_state.as_ref().map(|state| {
            let mut default_title = super::TextObject::new(0., 0., String::new());
            default_title.bold = true;
            LegendMetadata {
                members: self.legend_members().map(|(i, _)| i).collect(),
                auto_update: state.auto_update,
                interpreter: self.extras.legend_interpreter,
                num_columns: self.extras.legend_num_columns,
                orientation: self.extras.legend_orientation,
                r#box: self.extras.legend_box,
                style: self.extras.legend_style,
                title: self
                    .extras
                    .legend_title
                    .as_ref()
                    .filter(|t| !t.same(&default_title))
                    .cloned(),
            }
        })
    }
    pub(crate) fn restore_legend_metadata(
        &mut self,
        metadata: Option<LegendMetadata>,
    ) -> Result<()> {
        self.extras.legend_interpreter = metadata
            .as_ref()
            .map_or(Default::default(), |m| m.interpreter);
        self.extras.legend_num_columns = metadata
            .as_ref()
            .and_then(|m| m.num_columns.filter(|&n| n >= 1));
        self.extras.legend_orientation = metadata
            .as_ref()
            .map_or(Default::default(), |m| m.orientation);
        self.extras.legend_box = metadata.as_ref().map_or(Default::default(), |m| m.r#box);
        self.extras.legend_style = metadata.as_ref().map_or(Default::default(), |m| m.style);
        self.extras.legend_title = metadata.as_ref().map(|m| {
            m.title.clone().unwrap_or_else(|| {
                let mut title = super::TextObject::new(0., 0., String::new());
                title.bold = true;
                title
            })
        });
        self.legend_state = metadata
            .map(|metadata| -> Result<LegendState> {
                let live: Vec<_> = self.legend_candidates().cloned().collect();
                if metadata.members.len() > live.len() {
                    return Err("Legend exceeds axes membership".into());
                }
                let members = metadata
                    .members
                    .into_iter()
                    .map(|index| {
                        live.get(index)
                            .cloned()
                            .ok_or_else(|| "Invalid native legend series index".to_owned())
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(LegendState {
                    identity: ObjectIdentity::default(),
                    members,
                    auto_update: metadata.auto_update,
                })
            })
            .transpose()?;
        self.validate_legend_state()
    }
}
