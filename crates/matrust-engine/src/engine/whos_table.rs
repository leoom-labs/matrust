//! The table that `whos` prints, for the workspace and for a MAT file.
use crate::Result;

const MAX_TEXT: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct WhosTable {
    rows: Vec<Row>,
    bytes: usize,
}

struct Row {
    name: String,
    /// The rows, and the other dimensions with their "x" marks.
    size: (String, String),
    bytes: String,
    class: String,
    attributes: String,
}

impl WhosTable {
    pub(super) fn push(
        &mut self,
        name: &str,
        dims: &[usize],
        bytes: Option<u64>,
        class: &str,
        attributes: &[&str],
    ) -> Result<()> {
        let mut dims = dims.iter();
        let first = dims.next().map_or("0".into(), usize::to_string);
        let row = Row {
            name: name.into(),
            size: (first, dims.map(|d| format!("x{d}")).collect()),
            bytes: bytes.map_or("?".into(), |n| n.to_string()),
            class: class.into(),
            attributes: attributes.join(", "),
        };
        self.bytes += name.len() + class.len() + row.attributes.len() + 64;
        if self.bytes > MAX_TEXT {
            return Err("Workspace display exceeds 2 MiB".into());
        }
        self.rows.push(row);
        Ok(())
    }

    /// Headings, an empty line and one line per variable; nothing when there
    /// is no variable. The sizes stand level at their first "x".
    pub(super) fn text(&self) -> String {
        if self.rows.is_empty() {
            return String::new();
        }
        let width = |least: usize, of: fn(&Row) -> &str| {
            let longest = self.rows.iter().map(|r| of(r).chars().count()).max();
            longest.unwrap_or(0).max(least)
        };
        let name = width(4, |r| &r.name);
        let left = width(3, |r| &r.size.0);
        let right = width(3, |r| &r.size.1);
        let bytes = width(5, |r| &r.bytes);
        let class = width(5, |r| &r.class);
        let mut text = format!(
            "  {:<name$}  {:^size$}  {:>bytes$}  {:<class$}  Attributes\n",
            "Name",
            "Size",
            "Bytes",
            "Class",
            size = left + right
        );
        for row in &self.rows {
            let line = format!(
                "  {:<name$}  {:>left$}{:<right$}  {:>bytes$}  {:<class$}  {}",
                row.name, row.size.0, row.size.1, row.bytes, row.class, row.attributes
            );
            text.push('\n');
            text.push_str(line.trim_end());
        }
        text
    }
}
