//! MatRust's versioned Stateflow OPC part. Chart records link to block SIDs.
//! The payload follows the same bounded ChartModel schema as native diagrams.
use super::model::ChartModel;
use crate::blocksim::Diagram;
use crate::blocksim::slx::opc::{self, MAX_PART_BYTES, XmlWriter};
use std::{collections::BTreeMap, sync::atomic::AtomicBool};

pub(crate) const REL: &str = "https://matrust.org/relationships/stateflow";
pub(crate) const PART: &str = "simulink/stateflow.xml";
pub(crate) const TYPE: &str = "application/vnd.matrust.simulink.stateflow+xml";

pub(crate) fn write(d: &Diagram, limit: usize) -> Result<Option<Vec<u8>>, String> {
    if !d.blocks.iter().any(|b| b.is_stateflow_chart()) {
        return Ok(None);
    }
    let mut xml = XmlWriter::with_limits(limit, MAX_PART_BYTES, MAX_PART_BYTES);
    xml.open_tag(
        "Stateflow",
        &[("Format", "matrust-stateflow"), ("Version", "1")],
    )?;
    for (i, b) in d
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.is_stateflow_chart())
    {
        let chart = b.chart.as_deref().ok_or("SLX: chart has no definition")?;
        chart.validate()?;
        let text = serde_json::to_string(chart).map_err(|e| e.to_string())?;
        xml.text_tag("Chart", &[("SID", &(i + 1).to_string())], &text)?;
    }
    xml.close_tag("Stateflow");
    Ok(Some(xml.into_bytes()))
}

pub(crate) fn read(
    bytes: &[u8],
    cancel: &AtomicBool,
) -> Result<BTreeMap<String, Box<ChartModel>>, String> {
    let root = opc::parse_xml_with_text_limit(bytes, MAX_PART_BYTES, cancel)?;
    if root.name != "Stateflow"
        || root.attr("Format") != Some("matrust-stateflow")
        || root.attr("Version") != Some("1")
    {
        return Err("SLX: unsupported Stateflow part format or version".into());
    }
    let mut charts = BTreeMap::new();
    for element in &root.children {
        opc::check_cancel(cancel)?;
        if element.name != "Chart" || !element.children.is_empty() {
            return Err("SLX: expected a Stateflow Chart record".into());
        }
        let sid = element.required_attr("SID")?.trim();
        if sid.is_empty() || charts.contains_key(sid) {
            return Err(format!("SLX: duplicate or empty Stateflow SID '{sid}'"));
        }
        let mut chart: Box<ChartModel> = serde_json::from_str(&element.text)
            .map_err(|e| format!("SLX: chart SID {sid}: {e}"))?;
        chart.validate()?;
        chart.repair_next_id();
        chart.renumber_ports();
        charts.insert(sid.to_owned(), chart);
    }
    Ok(charts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_chart_records() {
        let cancel = AtomicBool::new(false);
        for body in [
            "<Other/>",
            "<Chart SID=\"1\">broken</Chart>",
            "<Chart SID=\"\">{}</Chart>",
        ] {
            let input =
                format!("<Stateflow Format=\"matrust-stateflow\" Version=\"1\">{body}</Stateflow>");
            assert!(read(input.as_bytes(), &cancel).is_err());
        }
    }
}
