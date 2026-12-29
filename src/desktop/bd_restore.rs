//! What no MATLAB statement can say about a block: its chart, the ports it
//! keeps from another file, and lines that went with such a port. Paste and
//! undo send it as one step of a transactional diagram edit.
use matrust::blocksim::diagram::{BlockRec, Diagram, PortKind, PortRef};
use matrust::blocksim::library::{self, PortCounts};
use matrust::blocksim::stateflow::model::ChartModel;
use matrust::{BlocksimExt, Engine};
use serde::{Deserialize, Serialize};

pub(super) const PREFIX: &str = "\0Block ";

/// The content of one block that `add_block` and `set_param` do not carry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockContent {
    chart: Option<ChartModel>,
    /// (inputs, outputs)
    ports: (usize, usize),
}

/// A line by the paths of its two blocks inside the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct LineEnds {
    src: String,
    from_state: bool,
    src_port: usize,
    dst: String,
    dst_port: usize,
}

/// Block paths are relative to the model, so a model saved under a new name
/// needs no change here.
#[derive(Serialize, Deserialize)]
struct Restore {
    block: String,
    content: BlockContent,
    lines: Vec<LineEnds>,
}

/// The content of `b` that its parameters do not tell, if it has any.
pub(super) fn content_of(b: &BlockRec) -> Option<BlockContent> {
    library::ports_kept_on_block(b.rule()).then(|| BlockContent {
        chart: b.chart.as_deref().cloned(),
        ports: (b.ports.inport.len(), b.ports.outport.len()),
    })
}

fn statement(block: String, content: BlockContent, lines: Vec<LineEnds>) -> String {
    let payload = serde_json::to_string(&Restore {
        block,
        content,
        lines,
    })
    .expect("block content contains only JSON-safe values");
    format!("{PREFIX}{payload}")
}

/// The step that gives the block at `inner_path` its content.
pub(super) fn content_statement(inner_path: &str, content: &BlockContent) -> String {
    statement(inner_path.to_string(), content.clone(), Vec::new())
}

/// The step that gives block `i` its content and the lines at its ports back.
pub(super) fn with_lines_statement(d: &Diagram, i: usize) -> Option<String> {
    let content = content_of(&d.blocks[i])?;
    let lines = d
        .lines
        .iter()
        .flat_map(|line| line.dsts.iter().map(move |dst| (line.src, *dst)))
        .filter(|(src, dst)| src.block == i || dst.block == i)
        .map(|(src, dst)| LineEnds {
            src: d.inner_path(src.block),
            from_state: src.kind == PortKind::State,
            src_port: src.port,
            dst: d.inner_path(dst.block),
            dst_port: dst.port,
        })
        .collect();
    Some(statement(d.inner_path(i), content, lines))
}

pub(super) fn apply(engine: &mut Engine, model: &str, payload: &str) -> Result<(), String> {
    let restore: Restore = serde_json::from_str(payload).map_err(|e| e.to_string())?;
    let reg = engine.blocksim_registry_mut();
    let m = reg.model_index(model).ok_or("The model is closed")?;
    let d = &mut reg.diagrams[m];
    let find = |d: &Diagram, path: &str| {
        (0..d.blocks.len())
            .find(|&i| d.inner_path(i) == path)
            .ok_or_else(|| format!("'{model}/{path}' was removed"))
    };
    let i = find(d, &restore.block)?;
    match restore.content.chart {
        Some(mut chart) => {
            chart.name = d.blocks[i].name.clone();
            d.blocks[i].chart = Some(Box::new(chart));
            d.sync_chart_ports(i, &mut reg.handles);
        }
        None => {
            let (inputs, outputs) = restore.content.ports;
            let counts = PortCounts {
                inputs,
                outputs,
                state: 0,
            };
            d.set_block_port_counts(i, counts, &mut reg.handles);
        }
    }
    for line in restore.lines {
        let src = PortRef {
            block: find(d, &line.src)?,
            port: line.src_port,
            kind: if line.from_state {
                PortKind::State
            } else {
                PortKind::Outport
            },
        };
        let dst = PortRef {
            block: find(d, &line.dst)?,
            port: line.dst_port,
            kind: PortKind::Inport,
        };
        let there = d.line_into(dst).is_some_and(|l| d.lines[l].src == src);
        if !there {
            d.connect(src, dst, &mut reg.handles)?;
        }
    }
    Ok(())
}
