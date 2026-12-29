//! MatRust in the browser: one console session behind a small JSON API.
//! The contract (README.md) is shared with the website; keep it stable.
use matrust::plot::{Figure, SnapshotStamp};
use matrust::{Array, Engine};
use std::collections::BTreeMap;
use std::sync::Once;
use wasm_bindgen::prelude::*;

mod workspace;

/// Text output returned by one run; the page should not have to render more.
const MAX_OUTPUT: usize = 1024 * 1024;
const TRUNCATED: &str = "\n[Output truncated: a run returns at most 1 MiB of text.]";

/// Most elements a vector shows in the VALUE column, as in the desktop.
const VECTOR_ELEMENTS: usize = 10;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = performance, js_name = now)]
    fn performance_now() -> f64;
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn console_error(message: &str);
}

/// A panic aborts the call; log its message first so the page can report it.
/// Rayon gets its one-thread pool here, before any kernel could ask for threads.
fn setup() {
    static SETUP: Once = Once::new();
    SETUP.call_once(|| {
        std::panic::set_hook(Box::new(|info| console_error(&format!("MatRust: {info}"))));
        if let Err(error) = matrust::initialize_worker_pool(1) {
            console_error(&format!("MatRust worker pool: {error}"));
        }
    });
}

/// One workspace with its figures, like one desktop Command Window.
#[wasm_bindgen]
pub struct Session {
    engine: Engine,
    previews: BTreeMap<u32, Box<Preview>>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl Session {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Session {
        setup();
        Session {
            engine: Engine::default(),
            previews: BTreeMap::new(),
        }
    }

    /// JSON `{"output", "error", "figures": [{"id", "svg"}], "ms"}`. `code` is
    /// the page editor's whole script: command syntax is lexical, as for a
    /// script file (a workspace variable `close` does not stop `close all`).
    pub fn run(&mut self, code: &str) -> String {
        self.run_inner(code, false)
    }

    /// Like run, with bounded previews. Keep the previous SVG for {id, unchanged:true},
    /// discard it for {id, skipped:true}. Each response lists all open IDs.
    #[wasm_bindgen(js_name = runPreview)]
    pub fn run_preview(&mut self, code: &str) -> String {
        self.run_inner(code, true)
    }

    /// Clear the workspace, figures and all engine state.
    pub fn reset(&mut self) {
        self.previews.clear();
        self.engine = Engine::default();
    }

    /// JSON `[{"name", "class", "size", "value"}]`, sorted by name.
    pub fn workspace(&self) -> String {
        let rows: Vec<_> = self
            .engine
            .workspace()
            .iter()
            .map(|(name, value)| {
                serde_json::json!({
                    "name": name,
                    "class": value.class(),
                    "size": size_label(value),
                    "value": value_preview(value),
                })
            })
            .collect();
        serde_json::Value::Array(rows).to_string()
    }
}

impl Session {
    fn run_inner(&mut self, code: &str, preview: bool) -> String {
        let start = performance_now();
        let (lines, error) = match self.engine.execute_script(code) {
            Ok(execution) => (execution.output, None),
            // Statements before the error ran; their output is kept.
            Err(error) => (
                std::mem::take(&mut self.engine.failed_output.output),
                Some(error),
            ),
        };
        let figures = self.open_figures(preview);
        let mut result = serde_json::json!({
            "output": bounded_output(&lines),
            "error": error,
            "ms": performance_now() - start,
        });
        result["figures"] = serde_json::Value::Array(figures);
        result.to_string()
    }

    fn open_figures(&mut self, preview: bool) -> Vec<serde_json::Value> {
        let mut figures: Vec<_> = self.engine.figures().collect();
        figures.sort_unstable_by_key(|(id, _)| *id);
        // Rebuild the cache from the visible range only. Closing, moving out of
        // range or switching to full responses invalidates the previous preview.
        let mut previous = std::mem::take(&mut self.previews);
        let mut rows = Vec::with_capacity(figures.len());
        for (index, (id, figure)) in figures.into_iter().enumerate() {
            let mut row = serde_json::json!({ "id": id });
            if preview && index >= MAX_PREVIEWS {
                row["skipped"] = true.into();
            } else {
                let cache = preview && can_stamp(figure);
                if cache
                    && let Some(old) = previous.remove(&id)
                    && old.identity.same_object(&figure.identity)
                    && old.stamp.matches(figure)
                {
                    row[if old.skipped { "skipped" } else { "unchanged" }] = true.into();
                    self.previews.insert(id, old);
                } else {
                    let svg = figure.svg();
                    let skipped = preview && !fits_preview(&svg);
                    if skipped {
                        row["skipped"] = true.into();
                    } else {
                        row["svg"] = svg.into();
                    }
                    if cache {
                        self.previews.insert(
                            id,
                            Box::new(Preview {
                                identity: figure.identity.clone(),
                                stamp: SnapshotStamp::new(figure),
                                skipped,
                            }),
                        );
                    }
                }
            }
            rows.push(row);
        }
        rows
    }
}

const MAX_PREVIEWS: usize = 16;
const MAX_SVG_UNITS: usize = 4 * 1024 * 1024;

fn fits_preview(svg: &str) -> bool {
    // JS String.length counts UTF-16 code units. Most SVGs fit by byte length.
    !svg.is_empty()
        && (svg.len() <= MAX_SVG_UNITS
            || (!svg.is_ascii() && svg.encode_utf16().nth(MAX_SVG_UNITS).is_none()))
}

struct Preview {
    identity: matrust::ObjectIdentity,
    stamp: SnapshotStamp,
    skipped: bool,
}

// SnapshotStamp clones and compares the complete rulers, including label
// text. Bound their extra storage across all axes of a figure. At 16 previews
// this retains at most 2,048 strings and 128 KiB of UTF-8 tick labels.
const MAX_CACHED_LABELS: usize = 128;
const MAX_CACHED_LABEL_BYTES: usize = 8 * 1024;

fn can_stamp_rulers(figure: &Figure) -> bool {
    let mut labels_left = MAX_CACHED_LABELS;
    let mut bytes_left = MAX_CACHED_LABEL_BYTES;
    for ruler in &figure.axes.extras.rulers {
        if !ruler.kind.is_numeric() {
            return false;
        }
        if let Some(labels) = &ruler.tick_labels {
            if labels.len() > labels_left {
                return false;
            }
            labels_left -= labels.len();
            for text in labels {
                if text.len() > bytes_left {
                    return false;
                }
                bytes_left -= text.len();
            }
        }
    }
    true
}

// SnapshotStamp holds weak XY storage, but clones other metadata and does
// not compare Z samples or every layout property. Restrict reuse to bounded
// 2D metadata without auxiliary sample buffers. Other plots still render.
fn can_stamp(f: &Figure) -> bool {
    let extras = &f.axes.extras;
    f.layout.is_none()
        && f.alphamap.is_none()
        && f.slice_viewers.is_empty()
        && f.orthoslice_viewers.is_empty()
        && extras.images.is_empty()
        && extras.volumes.is_empty()
        && extras.rois.is_empty()
        && extras.leaf_ticks.is_none()
        && can_stamp_rulers(f)
        && f.series.len() <= matrust::plot::MAX_SERIES
        && f.series.iter().all(|s| {
            s.z.is_empty()
                && s.user_data.is_none()
                && s.quiver.is_none()
                && s.patch.is_none()
                && s.indexed_patch.is_none()
                && s.patch_vertex_cdata.is_none()
                && s.marker_indices.is_none()
                && s.marker_sizes.is_none()
                && s.scatter_cdata.is_none()
                && s.face_colors.is_none()
                && s.face_edge_colors.is_none()
                && s.face_styles.is_none()
        })
}

/// MatRust version, as in the desktop About box.
#[wasm_bindgen]
pub fn version() -> String {
    matrust::VERSION.into()
}

/// Command Window text, cut at 1 MiB on a character boundary.
fn bounded_output(lines: &[String]) -> String {
    // Joining the entire output before truncating can allocate tens of MiB
    // for one browser run. Include separators in the same byte limit.
    let mut text = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i != 0 {
            if text.len() == MAX_OUTPUT {
                text.push_str(TRUNCATED);
                break;
            }
            text.push('\n');
        }
        let remaining = MAX_OUTPUT - text.len();
        if line.len() > remaining {
            text.push_str(&line[..line.floor_char_boundary(remaining)]);
            text.push_str(TRUNCATED);
            break;
        }
        text.push_str(line);
    }
    text
}

/// One real element as `format short` prints it alone (`16`, `0.8147`).
fn format_short(value: f64) -> String {
    matrust::display_format::disp(
        &matrust::Matrix::scalar(value).into(),
        &matrust::display_format::DisplayFormat::default(),
    )
    .ok()
    .flatten()
    .map_or_else(|| value.to_string(), |text| text.trim().to_owned())
}

/// Dimension string across all array axes (`"3x3"`, `"2x3x4"`).
fn size_label(value: &Array) -> String {
    let dims = value.dims();
    if dims.is_empty() {
        format!("{}x{}", value.rows(), value.cols())
    } else {
        dims.iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join("x")
    }
}

/// The desktop Workspace VALUE column (src/desktop/workspace_row.rs): a
/// scalar's value, a vector of up to ten elements, otherwise `<size> <class>`.
/// Reads at most ten elements or 32 characters.
fn value_preview(value: &Array) -> String {
    if value.is_empty() {
        return matrust::display_format::empty_caption(value.dims().as_ref(), value.class());
    }
    if value.is_nd() {
        return format!("{} {}", size_label(value), type_label(value));
    }
    // A column vector reads as MATLAB writes it: [1;2;3].
    let separator = if value.cols() == 1 { ";" } else { " " };
    let list = |items: &mut dyn Iterator<Item = String>| {
        format!("[{}]", items.collect::<Vec<_>>().join(separator))
    };
    let vector =
        (value.rows() == 1 || value.cols() == 1) && (2..=VECTOR_ELEMENTS).contains(&value.len());
    match value {
        Array::Str(s) if s.len() == 1 || vector => s.preview(VECTOR_ELEMENTS),
        Array::Numeric(m) if m.len() == 1 => format_short(m.data()[0]),
        Array::Numeric(m) if vector => list(&mut m.data().iter().map(|v| format_short(*v))),
        Array::Typed(t) if t.len() == 1 || vector => {
            let one = |i: usize| {
                if t.is_integer() {
                    t.int(i).to_string()
                } else {
                    format_short(t.real(i))
                }
            };
            if t.len() == 1 {
                one(0)
            } else {
                list(&mut (0..t.len()).map(one))
            }
        }
        Array::Logical(m) if m.len() == 1 => (m.data()[0] != 0).to_string(),
        Array::Logical(m) if vector => {
            list(&mut m.data().iter().map(|v| u8::from(*v != 0).to_string()))
        }
        Array::Complex(m) if m.len() == 1 => {
            let z = m.data()[0];
            format!(
                "{}{}{}i",
                format_short(z.re),
                if z.im < 0. { "-" } else { "+" },
                format_short(z.im.abs())
            )
        }
        Array::Character(c) if c.rows() <= 1 => {
            let mut chars = char::decode_utf16(c.units().iter().copied());
            let text: String = chars
                .by_ref()
                .take(32)
                .map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect();
            format!(
                "'{text}{}'",
                if chars.next().is_some() { "..." } else { "" }
            )
        }
        Array::Complex(_) => format!("{} {} (complex)", size_label(value), value.class()),
        _ => format!("{} {}", size_label(value), type_label(value)),
    }
}

fn type_label(value: &Array) -> &'static str {
    if value.is_complex() {
        if value.class() == "single" {
            "complex single"
        } else {
            "complex double"
        }
    } else if let Array::Sparse(s) = value {
        if s.is_logical() {
            "sparse logical"
        } else {
            "sparse double"
        }
    } else {
        value.class()
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn changing_a_tick_label_invalidates_only_its_figure() {
        // Run the native engine directly to avoid the browser clock and hooks.
        let mut session = Session {
            engine: Engine::default(),
            previews: BTreeMap::new(),
        };
        let mut preview = |code: &str| {
            session.engine.execute_script(code).unwrap();
            session.open_figures(true)
        };
        let first = preview(
            "figure(2); plot(1:3); figure(1); plot(1:2); xticks(1:2); xticklabels({'west','east'});",
        );
        assert!(first[0]["svg"].as_str().unwrap().contains("west"));
        let same = preview("disp(42);");
        assert!(
            same.iter()
                .all(|f| f["unchanged"] == true && f.get("svg").is_none())
        );
        let changed = preview("xticklabels({'left','east'});");
        let svg = changed[0]["svg"].as_str().unwrap();
        assert!(svg.contains("left") && !svg.contains("west"));
        assert_eq!(changed[1]["unchanged"], true);
        assert_eq!(preview("disp(43);")[0]["unchanged"], true);
    }

    #[test]
    fn preview_label_limits_apply_across_axes_and_count_utf8_bytes() {
        let mut figure = Figure::default();
        figure.axes.extras.rulers[0].tick_labels = Some(vec![String::new(); MAX_CACHED_LABELS]);
        assert!(can_stamp(&figure));
        figure.axes.extras.rulers[1].tick_labels = Some(vec![String::new()]);
        assert!(!can_stamp(&figure));
        for axis in 0..2 {
            figure.axes.extras.rulers[axis].tick_labels =
                Some(vec!["é".repeat(MAX_CACHED_LABEL_BYTES / 4)]);
        }
        assert!(can_stamp(&figure));
        figure.axes.extras.rulers[2].tick_labels = Some(vec!["x".into()]);
        assert!(!can_stamp(&figure));
    }
}
