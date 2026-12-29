//! Only format the visible page. Keep Session.workspace() for clients that
//! need a complete snapshot and for backwards compatibility with older sites.
use super::{Session, size_label, value_preview};
use wasm_bindgen::prelude::*;

const PAGE_SIZE: usize = 50;

#[wasm_bindgen]
impl Session {
    #[wasm_bindgen(js_name = workspacePage)]
    pub fn workspace_page(&self, query: &str, start: usize) -> String {
        let query = query.trim().to_lowercase();
        let workspace = self.engine.workspace();
        let total = workspace.len();
        let matches: Vec<_> = workspace
            .iter()
            .filter(|(name, value)| {
                query.is_empty()
                    || name.to_lowercase().contains(&query)
                    || value.class().to_lowercase().contains(&query)
            })
            .collect();
        let last = matches.len().saturating_sub(1) / PAGE_SIZE;
        let start = (start / PAGE_SIZE).min(last) * PAGE_SIZE;
        let items: Vec<_> = matches[start..]
            .iter()
            .take(PAGE_SIZE)
            .map(|(name, value)| {
                serde_json::json!({
                    "name": name,
                    "class": value.class(),
                    "size": size_label(value),
                    "value": value_preview(value),
                })
            })
            .collect();
        serde_json::json!({
            "start": start,
            "total": total,
            "matches": matches.len(),
            "items": items,
        })
        .to_string()
    }
}
