//! Chart-local functions share the existing interpreter's lexical function scope.
use super::junctions::MAX_JUNCTION_STEPS;
use super::label::TransitionLabel;
use super::model::{ChartModel, DataScope, JunctionType, SfFunction, SfId};
use crate::blocksim::block::R;
use crate::syntax::{self, StatementKind};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

const MAX_FUNCTION_SOURCE: usize = 1 << 20;

fn append(source: &mut String, name: &str, body: &str) -> R<()> {
    if body.len() + source.len() >= MAX_FUNCTION_SOURCE {
        return Err("chart function source exceeds 1 MiB".into());
    }
    let statements = syntax::parse(body).map_err(|e| format!("chart function {name}: {e}"))?;
    let [stmt] = statements.as_slice() else {
        return Err(format!("expected one definition for chart function {name}"));
    };
    let StatementKind::Function(f) = &stmt.kind else {
        return Err(format!("expected function definition for {name}"));
    };
    if f.name != name {
        return Err(format!(
            "chart function {name} declares a different function '{}'",
            f.name
        ));
    }
    source.push_str(body);
    source.push('\n');
    if !f.explicit_end {
        source.push_str("end\n");
    }
    Ok(())
}

pub(super) fn compile(chart: &ChartModel, parsed: &[TransitionLabel]) -> R<String> {
    let mut source = String::new();
    for f in &chart.em_functions {
        if f.parent_id.is_some() {
            return Err("state-local embedded functions are not supported yet".into());
        }
        append(&mut source, &f.name, &f.script)?;
    }
    for f in &chart.functions {
        let body = graphical(chart, f, parsed)?;
        append(&mut source, &f.name, &body)?;
    }
    Ok(source)
}

/// Lower a graphical function's junctions to a bounded loop in an ordinary
/// function workspace. State transitions never enter this private graph.
fn graphical(chart: &ChartModel, f: &SfFunction, parsed: &[TransitionLabel]) -> R<String> {
    if f.parent_id.is_some() {
        return Err("state-local graphical functions are not supported yet".into());
    }
    let nodes: BTreeSet<_> = chart
        .junctions
        .iter()
        .filter(|j| j.parent_id == Some(f.id) && j.kind == JunctionType::Connective)
        .map(|j| j.id)
        .collect();
    let mut edges = BTreeMap::<Option<SfId>, Vec<usize>>::new();
    for (idx, tr) in chart.transitions.iter().enumerate() {
        if tr.parent_id != Some(f.id) {
            if tr.source.is_some_and(|s| nodes.contains(&s))
                || tr.destination.is_some_and(|d| nodes.contains(&d))
            {
                return Err("transition crosses a graphical function boundary".into());
            }
            continue;
        }
        if tr.source.is_some_and(|s| !nodes.contains(&s))
            || !tr.destination.is_some_and(|d| nodes.contains(&d))
        {
            return Err("graphical functions require local connective junctions".into());
        }
        if !parsed[idx].events.is_empty() || !parsed[idx].transition_action.is_empty() {
            return Err(
                "graphical function segments support guards and condition actions only".into(),
            );
        }
        edges.entry(tr.source).or_default().push(idx);
    }
    if !edges.contains_key(&None) {
        return Err(format!(
            "graphical function {} has no default transition",
            f.name
        ));
    }
    let mut src = format!("function {}\n", f.label_string.trim());
    for d in chart.data.iter().filter(|d| d.parent_id == Some(f.id)) {
        if !matches!(d.data_type.as_str(), "double" | "Inherit: Same as Simulink") {
            return Err(format!(
                "unsupported graphical function data type {}",
                d.data_type
            ));
        }
        if d.scope == DataScope::Local {
            let init = if d.initial_value.trim().is_empty() {
                "0"
            } else {
                d.initial_value.trim()
            };
            syntax::parse_expression(init).map_err(|e| e.to_string())?;
            writeln!(src, "{} = {init};", d.name).unwrap();
        }
    }
    src.push_str("mrSfNode=0;\n");
    writeln!(src, "for mrSfIteration=1:{MAX_JUNCTION_STEPS}").unwrap();
    for (i, (node, mut list)) in edges.into_iter().enumerate() {
        let prefix = if i == 0 { "if" } else { "elseif" };
        writeln!(src, "{prefix} mrSfNode=={}", node.unwrap_or(0)).unwrap();
        list.sort_by_key(|&k| {
            (
                parsed[k].condition.is_none(),
                chart.transitions[k].execution_order,
                chart.transitions[k].id,
            )
        });
        for (branch, k) in list.into_iter().enumerate() {
            let label = &parsed[k];
            let prefix = if branch == 0 { "if" } else { "elseif" };
            let guard = label.condition_text.as_deref().unwrap_or("1");
            writeln!(src, "{prefix} {guard}").unwrap();
            if let Some(text) = &label.condition_action_text {
                src.push_str(text);
                src.push('\n');
            }
            writeln!(
                src,
                "mrSfNode={};",
                chart.transitions[k].destination.unwrap()
            )
            .unwrap();
            if src.len() > MAX_FUNCTION_SOURCE {
                return Err("graphical function source exceeds 1 MiB".into());
            }
        }
        src.push_str("else\nerror('No graphical function branch matched');\nend\n");
    }
    src.push_str("else\nreturn;\nend\nend\nerror('MAX_JUNCTION_STEPS exceeded');\nend\n");
    Ok(src)
}
