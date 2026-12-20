//! A chart replacement is one transactional diagram edit, including undo.
use super::bd_edit::EditPlan;
use matrust::blocksim::stateflow::{
    label::{parse_state_label, parse_transition_label},
    model::ChartModel,
};
use matrust::{BlocksimExt, Engine};

pub(super) const PREFIX: &str = "\0Stateflow ";
const MAX_EDIT: usize = 2 * 1024 * 1024;

pub(super) fn validate(chart: &ChartModel) -> Result<(), String> {
    chart.validate()?;
    for state in &chart.states {
        if !state.label_string.trim().is_empty() {
            parse_state_label(&state.label_string).map_err(|e| format!("{}: {e}", state.name))?;
        }
    }
    for edge in &chart.transitions {
        parse_transition_label(&edge.label_string)
            .map_err(|e| format!("Transition {}: {e}", edge.id))?;
    }
    Ok(())
}

pub(super) fn plan(
    model: &str,
    handle: f64,
    old: &ChartModel,
    new: &ChartModel,
) -> Result<EditPlan, String> {
    validate(new)?;
    let encode = |a: &ChartModel, b: &ChartModel| -> Result<String, String> {
        let payload = serde_json::to_string(&(handle, a, b)).map_err(|e| e.to_string())?;
        if payload.len() > MAX_EDIT {
            return Err("Chart edit exceeds the 2 MiB undo limit".into());
        }
        Ok(format!("{PREFIX}{payload}"))
    };
    Ok(EditPlan {
        model: model.to_owned(),
        forward: vec![encode(old, new)?],
        undo: vec![encode(new, old)?],
        label: "Edit chart".into(),
        is_save: false,
        select_added: None,
    })
}

pub(super) fn apply(engine: &mut Engine, model: &str, payload: &str) -> Result<(), String> {
    if payload.len() > MAX_EDIT {
        return Err("Chart edit too large".into());
    }
    let (handle, expected, chart): (f64, ChartModel, ChartModel) =
        serde_json::from_str(payload).map_err(|e| e.to_string())?;
    validate(&chart)?;
    let reg = engine.blocksim_registry_mut();
    let m = reg.model_index(model).ok_or("Chart model is closed")?;
    let d = &mut reg.diagrams[m];
    let i = d
        .blocks
        .iter()
        .position(|b| b.handle == handle)
        .ok_or("Chart was removed")?;
    if d.blocks[i].chart.as_deref() != Some(&expected) {
        return Err(
            "Chart changed since this draft was opened. Reopen it to edit the current version."
                .into(),
        );
    }
    let ports = chart.port_counts();
    if d.lines.iter().any(|line| {
        (line.src.block == i && line.src.port > ports.outputs)
            || line
                .dsts
                .iter()
                .any(|dst| dst.block == i && dst.port > ports.inputs)
    }) {
        return Err("Disconnect affected ports before removing chart inputs or outputs".into());
    }
    d.blocks[i].chart = Some(Box::new(chart));
    d.sync_chart_ports(i, &mut reg.handles);
    d.dirty = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bd_s5k_worker_edit_rejects_stale_draft_and_restores_chart() {
        let mut engine = Engine::default();
        engine
            .execute("new_system('edit'); add_block('sflib/Chart','edit/C');")
            .unwrap();
        let snapshot = engine.blocksim_snapshot(Some("edit"), 0).diagram.unwrap();
        let block = &snapshot.blocks[0];
        let old = block.chart.as_deref().unwrap();
        let mut new = old.clone();
        new.execute_at_initialization = !old.execute_at_initialization;
        let edit = plan("edit", block.handle, old, &new).unwrap();
        let apply = |engine: &mut Engine, commands: &[String]| {
            crate::worker::run_block_diagram_edit(engine, "edit", commands)
        };
        let after = apply(&mut engine, &edit.forward).unwrap().diagram.unwrap();
        assert_eq!(after.blocks[0].chart.as_deref(), Some(&new));
        assert!(apply(&mut engine, &edit.forward).is_err());
        let restored = apply(&mut engine, &edit.undo).unwrap().diagram.unwrap();
        assert_eq!(restored.blocks[0].chart.as_deref(), Some(old));
    }
}
