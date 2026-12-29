//! Bounded desktop recovery and navigation state, independent of the UI runtime.
pub mod figure_window;
pub mod figures;
pub mod workspace;
pub use figures::SessionStore;
mod export;
#[cfg(test)]
mod layer_tests;
mod layout;
mod presets;
pub use export::{ExportFormat, ExportSettings};
pub use presets::{LayoutPresets, MAX_LAYOUT_PRESET_BYTES, MAX_LAYOUT_PRESETS, NamedLayout};
mod preview;
pub use layout::{
    CenterLayout, DesktopLayout, DesktopTheme, EditorColumns, FigureTileSize, FigureTiling,
    PaneMode, PanelLayout, SidebarPanel, ToolTab, ToolTabList, ToolTabs, ToolstripTab,
    WindowLayout, WindowRect, WorkspaceDock,
};
pub use preview::{PreviewFormat, PreviewNavigation, PreviewState, PreviewWindow};

use crate::{Result, document::Document, files, simulation::Model};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
};
pub const MAX_DOCUMENTS: usize = 32;
pub use crate::files::MAX_SESSION_BYTES;
struct BoundedJson<'a>(Vec<u8>, &'a std::sync::atomic::AtomicBool);
impl Write for BoundedJson<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        crate::dsp::check_cancel(self.1).map_err(std::io::Error::other)?;
        let size = self.0.len().saturating_add(bytes.len());
        if size > MAX_SESSION_BYTES {
            return Err(std::io::Error::other(
                "Session exceeds 32 MiB recovery limit; save and close unused scripts",
            ));
        }
        if size > self.0.capacity() {
            let capacity = size
                .max(self.0.capacity().saturating_mul(2))
                .clamp(4096, MAX_SESSION_BYTES);
            self.0
                .try_reserve_exact(capacity - self.0.len())
                .map_err(std::io::Error::other)?;
        }
        for chunk in bytes.chunks(65536) {
            crate::dsp::check_cancel(self.1).map_err(std::io::Error::other)?;
            self.0.extend_from_slice(chunk);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    #[serde(default, skip_serializing_if = "LayoutPresets::is_empty")]
    pub layout_presets: LayoutPresets,
    #[serde(default, deserialize_with = "export::recover_settings")]
    pub export: ExportSettings,
    #[serde(default, deserialize_with = "workspace::recover_manifest")]
    pub workspace_manifest: Option<workspace::Manifest>,
    #[serde(skip)]
    pub workspace: Option<std::collections::BTreeMap<String, crate::Array>>,
    #[serde(default, deserialize_with = "preview::recover_preview")]
    pub preview: Option<PreviewState>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "preview::recover_renderer"
    )]
    pub eps_renderer: Option<PathBuf>,
    #[serde(default, deserialize_with = "figures::recover_manifest")]
    pub figure_manifest: Option<figures::FigureManifest>,
    #[serde(skip)]
    pub figures: Option<figures::FigureSession>,
    #[serde(default, deserialize_with = "layout::recover_layout")]
    pub layout: DesktopLayout,
    pub version: u32,
    pub documents: Vec<Document>,
    pub active: usize,
    pub folder: PathBuf,
    pub recent: Vec<PathBuf>,
    pub history: Vec<String>,
    pub model: Model,
    #[serde(default)]
    pub model_path: Option<PathBuf>,
    /// Model the Block Diagram tab was showing, when that tab was open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_diagram_model: Option<String>,
    #[serde(default)]
    pub model_baseline: Option<Model>,
}
impl Session {
    pub fn validate(&mut self) -> Result<()> {
        self.layout_presets.normalize();
        self.export.normalize();
        if self
            .eps_renderer
            .as_ref()
            .is_some_and(|p| !preview::valid_renderer(p))
        {
            self.eps_renderer = None;
        }
        if let Some(preview) = &mut self.preview {
            preview.navigation.normalize();
        }
        if self.preview.as_ref().is_some_and(|p| !p.valid()) {
            self.preview = None;
        }
        self.layout.normalize();
        if self.version != 1
            || self.documents.is_empty()
            || self.documents.len() > MAX_DOCUMENTS
            || self.active >= self.documents.len()
        {
            return Err("Invalid session version or document list".into());
        }
        self.layout.editor_columns = self
            .layout
            .editor_columns
            .filter(|columns| columns.valid_for(self.documents.len(), self.active));
        for doc in &mut self.documents {
            doc.validate_recovery()?;
        }
        if self.recent.len() > 20
            || self.history.len() > 200
            || self.history.iter().map(String::len).sum::<usize>() > 2_000_000
        {
            return Err("Session history exceeds limit".into());
        }
        self.model.validate_storage()?;
        if let Some(baseline) = &self.model_baseline {
            baseline.validate_storage()?;
        }
        if self
            .block_diagram_model
            .as_deref()
            .is_some_and(|name| !crate::blocksim::registry::valid_model_name(name))
        {
            self.block_diagram_model = None;
        }
        Ok(())
    }
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = files::read_bounded(path, MAX_SESSION_BYTES)?;
        let mut session: Self =
            serde_json::from_slice(&bytes).map_err(|e| format!("Cannot read session: {e}"))?;
        session.validate()?;
        let recent = std::mem::take(&mut session.recent);
        for path in recent.into_iter().rev() {
            remember(&mut session.recent, path);
        }
        for doc in &mut session.documents {
            if !doc.dirty && doc.path.is_some() {
                // Refresh the saved text while retaining this tab's Save policy.
                let _ = doc.reload();
            }
        }
        Ok(session)
    }
    pub fn save(self, path: &Path) -> Result<()> {
        SessionStore::new(path).save(self)
    }
    fn save_json(mut self, path: &Path, cancel: &std::sync::atomic::AtomicBool) -> Result<()> {
        self.validate()?;
        let mut bytes = BoundedJson(Vec::new(), cancel);
        serde_json::to_writer(&mut bytes, &self).map_err(|e| e.to_string())?;
        publication_checkpoint(cancel)?;
        // The bounded final atomic write is the commit point; a late Stop does not undo it.
        files::atomic_write(path, &bytes.0)
    }
}

pub fn completion_at(text: &str, cursor: usize) -> Result<(String, Range<usize>)> {
    let pos = text
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()))
        .nth(cursor)
        .ok_or("Cursor is outside command")?;
    let identifier = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let start = text[..pos]
        .char_indices()
        .rev()
        .find(|(_, c)| !identifier(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = text[pos..]
        .char_indices()
        .find(|(_, c)| !identifier(*c))
        .map_or(text.len(), |(i, _)| pos + i);
    Ok((text[start..pos].into(), start..end))
}

#[derive(Default)]
pub struct History {
    pub entries: Vec<String>,
    cursor: usize,
    draft: String,
}
impl History {
    pub fn from_entries(entries: Vec<String>) -> Self {
        let cursor = entries.len();
        Self {
            entries,
            cursor,
            draft: String::new(),
        }
    }
    pub fn push(&mut self, command: String) {
        if !command.trim().is_empty() && self.entries.last() != Some(&command) {
            self.entries.push(command);
        }
        while self.entries.len() > 200
            || self.entries.iter().map(String::len).sum::<usize>() > 2_000_000
        {
            self.entries.remove(0);
        }
        self.cursor = self.entries.len();
        self.draft.clear();
    }
    pub fn previous(&mut self, current: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        if !self.showing_entry(current) {
            self.cursor = self.entries.len();
            self.draft = current.into();
        }
        self.cursor = self.cursor.saturating_sub(1);
        self.entries.get(self.cursor).cloned()
    }
    pub fn browsing(&self) -> bool {
        self.cursor < self.entries.len()
    }
    fn showing_entry(&self, current: &str) -> bool {
        self.entries.get(self.cursor).is_some_and(|s| s == current)
    }
    /// An edited recall becomes the live draft. Down must leave it in place.
    pub fn next_from(&mut self, current: &str) -> Option<String> {
        if !self.browsing() {
            return None;
        }
        if self.showing_entry(current) {
            return Some(self.next_entry());
        }
        self.cursor = self.entries.len();
        self.draft = current.into();
        None
    }
    pub fn next_entry(&mut self) -> String {
        self.cursor = (self.cursor + 1).min(self.entries.len());
        if self.cursor == self.entries.len() {
            self.draft.clone()
        } else {
            self.entries[self.cursor].clone()
        }
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.cursor = 0;
        self.draft.clear();
    }
}

#[cfg(test)]
#[test]
fn edited_recall_becomes_the_draft_without_changing_history() {
    let mut history = History::from_entries(vec!["first".into(), "second".into()]);
    assert_eq!(history.previous("draft").as_deref(), Some("second"));
    assert_eq!(history.next_from("second + 1"), None);
    assert!(!history.browsing());
    assert_eq!(history.next_entry(), "second + 1");
    assert_eq!(history.previous("second + 1").as_deref(), Some("second"));
    assert_eq!(history.next_from("second").as_deref(), Some("second + 1"));
    assert_eq!(history.previous("").as_deref(), Some("second"));
    assert_eq!(history.previous("second").as_deref(), Some("first"));
    assert_eq!(history.previous("edited").as_deref(), Some("second"));
    assert_eq!(history.next_from("second").as_deref(), Some("edited"));
    assert_eq!(history.entries, ["first", "second"]);
}

/// egui cursor offsets count Unicode characters, not bytes.
pub fn selected_text(text: &str, range: Range<usize>) -> Result<String> {
    if range.start >= range.end {
        return Err("Select code in the editor first".into());
    }
    let mut offsets = text
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()));
    let start = offsets
        .nth(range.start)
        .ok_or("Selection is out of bounds")?;
    let end = offsets
        .nth(range.end - range.start - 1)
        .ok_or("Selection is out of bounds")?;
    Ok(text[start..end].to_owned())
}
pub fn remember(recent: &mut Vec<PathBuf>, path: PathBuf) {
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    recent.retain(|p| p != &path);
    recent.insert(0, path);
    recent.truncate(20);
}

pub struct FolderEntry {
    pub path: PathBuf,
    pub name: String,
    pub directory: bool,
}
pub fn folder_entries(path: &Path) -> Result<Vec<FolderEntry>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .take(2001)
    {
        if entries.len() == 2000 {
            return Err("Folder contains more than 2000 entries; select a smaller folder".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        entries.push(FolderEntry {
            path: entry.path(),
            name: entry.file_name().to_string_lossy().into_owned(),
            directory: kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()),
        });
    }
    entries.sort_by_cached_key(|e| (!e.directory, e.name.to_lowercase()));
    Ok(entries)
}

/// Every builtin name (help, completion, `exist`); defined in `crate::help`.
pub use crate::help::functions_table::FUNCTIONS;
pub fn completions<'a>(prefix: &str, variables: impl Iterator<Item = &'a str>) -> Vec<String> {
    if prefix.is_empty() {
        return vec![];
    }
    let mut matches: Vec<_> = FUNCTIONS
        .iter()
        .copied()
        .chain(variables)
        .filter(|n| n.starts_with(prefix))
        .map(str::to_owned)
        .collect();
    matches.sort();
    matches.dedup();
    matches.truncate(20);
    matches
}

fn publication_checkpoint(cancel: &std::sync::atomic::AtomicBool) -> Result<()> {
    #[cfg(test)]
    STOP_BEFORE_COMMIT.with(|armed| {
        if armed.replace(false) {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    crate::dsp::check_cancel(cancel)
}
#[cfg(test)]
thread_local! { static STOP_BEFORE_COMMIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
