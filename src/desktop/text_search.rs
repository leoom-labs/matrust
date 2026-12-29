//! Bounded disk-text search. No Engine state, UI widgets or file execution.
use matrust::Result;
use std::{
    fs::{self, File, Metadata},
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub const MAX_FILE: usize = 1_000_000;
pub const MAX_FILES: usize = 2_000;
pub const MAX_ENTRIES: usize = 20_000;
pub const MAX_READ: usize = 64 * 1024 * 1024;
pub const MAX_RESULTS: usize = 2_000;
pub const MAX_OUTPUT: usize = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 16;
const MAX_PATH: usize = 4096;
struct Limits {
    files: usize,
    entries: usize,
    read: usize,
    results: usize,
    output: usize,
    depth: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            files: MAX_FILES,
            entries: MAX_ENTRIES,
            read: MAX_READ,
            results: MAX_RESULTS,
            output: MAX_OUTPUT,
            depth: MAX_DEPTH,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub folder: PathBuf,
    pub text: String,
    pub match_case: bool,
    pub subfolders: bool,
}
pub struct Request {
    pub generation: u64,
    pub query: Query,
}
#[derive(Clone, Debug)]
pub struct Hit {
    pub path: Arc<PathBuf>,
    pub root: Arc<PathBuf>,
    pub raw_digest: blake3::Hash,
    pub text_digest: blake3::Hash,
    pub text_len: usize,
    pub bytes: Range<usize>,
    pub line: usize,
    pub context: String,
}
#[derive(Default, Debug)]
pub struct Counts {
    pub visited: usize,
    pub files: usize,
    pub read_bytes: usize,
    pub unsupported: usize,
    pub binary: usize,
    pub oversized: usize,
    pub linked: usize,
    pub unreadable: usize,
    pub depth: usize,
}
pub struct Results {
    pub hits: Vec<Hit>,
    pub counts: Counts,
    pub truncated: Option<&'static str>,
}
pub struct Finished {
    pub generation: u64,
    pub query: Query,
    pub result: Result<Results>,
}

fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Text search cancelled".into())
    } else {
        Ok(())
    }
}
fn linked(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}
fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| ["mr", "m", "txt"].iter().any(|e| s.eq_ignore_ascii_case(e)))
}
/// The selected canonical root is trusted; every descendant must be unlinked.
fn descendant(root: &Path, path: &Path) -> Result<()> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "Search path escaped Current Folder")?;
    let mut current = root.to_owned();
    for component in relative.components() {
        if !matches!(component, std::path::Component::Normal(_)) {
            return Err("Invalid search path component".into());
        }
        current.push(component);
        if linked(&fs::symlink_metadata(&current).map_err(|e| e.to_string())?) {
            return Err("Linked search descendants are skipped".into());
        }
    }
    if !fs::canonicalize(path)
        .map_err(|e| e.to_string())?
        .starts_with(root)
    {
        return Err("Search path escaped Current Folder".into());
    }
    Ok(())
}
struct Text {
    unchanged: bool,
    raw_digest: Option<blake3::Hash>,
    text: String,
}
impl Text {
    fn digests(&self) -> (blake3::Hash, blake3::Hash) {
        if self.unchanged
            && let Some(raw) = self.raw_digest
        {
            return (raw, raw);
        }
        let decoded = blake3::hash(self.text.as_bytes());
        (self.raw_digest.unwrap_or(decoded), decoded)
    }
}
fn read_text(root: &Path, path: &Path, cancel: &AtomicBool, budget: &mut usize) -> Result<Text> {
    check(cancel)?;
    descendant(root, path)?;
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let before = file.metadata().map_err(|e| e.to_string())?;
    if !before.is_file() || before.len() > MAX_FILE as u64 {
        return Err("File exceeds 1 MB or is not regular".into());
    }
    // Read the measured length directly into the decoder's buffer. The
    // metadata check below rejects growth, so an exact fit needs no EOF probe.
    let len = before.len() as usize;
    if len > *budget {
        return Err("Cumulative search read limit reached".into());
    }
    let mut data = vec![0; len];
    for chunk in data.chunks_mut(65536) {
        let mut rest = chunk;
        while !rest.is_empty() {
            check(cancel)?;
            let n = file.read(rest).map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("File changed during search".into());
            }
            *budget -= n;
            rest = &mut rest[n..];
        }
    }
    check(cancel)?;
    descendant(root, path)?;
    let after = file.metadata().map_err(|e| e.to_string())?;
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return Err("File changed during search".into());
    }
    // Decode exactly as Open does (`files::read_script`), so every script the
    // editor can show is searched and hit offsets index the opened text.
    // ASCII never changes in the decoder. For other files, retain the
    // original digest before BOM removal or Windows-1252 conversion.
    let raw_digest = (!data.is_ascii()).then(|| blake3::hash(&data));
    let mut text = matrust::files::decode_script_source(path, data)
        .map_err(|_| "Not script text".to_owned())?;
    if text.len() > MAX_FILE {
        return Err("Decoded text exceeds 1 MB".into());
    }
    let bom = text.len() - text.trim_start_matches('\u{feff}').len();
    if bom != 0 {
        text.drain(..bom);
    }
    // Windows-1252 fallback always expands invalid UTF-8 and cannot
    // produce a BOM. Only unchanged UTF-8 can retain its original length.
    Ok(Text {
        unchanged: bom == 0 && text.len() == len,
        raw_digest,
        text,
    })
}
fn matcher(query: &Query) -> Result<regex::Regex> {
    if query.text.is_empty()
        || query.text.len() > 1024
        || query.text.chars().count() > 256
        || query.text.chars().any(|c| c.is_control())
    {
        return Err("Enter a literal query of 1–256 characters (at most 1024 UTF-8 bytes), without line breaks".into());
    }
    regex::RegexBuilder::new(&regex::escape(&query.text))
        .case_insensitive(!query.match_case)
        .size_limit(2 * 1024 * 1024)
        .dfa_size_limit(2 * 1024 * 1024)
        .build()
        .map_err(|e| format!("Search query cannot be compiled within its limit: {e}"))
}
fn context(line: &str, at: usize) -> String {
    let start = line[..at]
        .char_indices()
        .rev()
        .nth(48)
        .map_or(0, |(i, _)| i);
    let mut output = String::new();
    if start != 0 {
        output.push('…');
    }
    let mut chars = line[start..].chars();
    for ch in chars.by_ref().take(160) {
        // Page breaks and other controls have no glyph in the result row.
        output.push(if ch.is_control() && ch != '\t' {
            ' '
        } else {
            ch
        });
    }
    if chars.next().is_some() {
        output.push('…');
    }
    output
}
pub fn perform(request: Request, cancel: &AtomicBool) -> Finished {
    let result = scan(&request.query, cancel);
    Finished {
        generation: request.generation,
        query: request.query,
        result,
    }
}
pub fn scan(query: &Query, cancel: &AtomicBool) -> Result<Results> {
    scan_limited(query, cancel, Limits::default())
}
fn scan_limited(query: &Query, cancel: &AtomicBool, limits: Limits) -> Result<Results> {
    check(cancel)?;
    let matcher = matcher(query)?;
    let folded_query =
        (!query.match_case && query.text.is_ascii()).then(|| query.text.to_ascii_lowercase());
    let finder = folded_query.as_deref().map(memchr::memmem::Finder::new);
    let check_unicode = folded_query
        .as_deref()
        .is_some_and(|q| q.contains(['k', 's']));
    let mut folded = Vec::new();
    let root = Arc::new(fs::canonicalize(&query.folder).map_err(|e| e.to_string())?);
    if !root.is_dir() {
        return Err("Current Folder is not a directory".into());
    }
    if root.as_os_str().as_encoded_bytes().len() > MAX_PATH {
        return Err("Current Folder path exceeds the search path limit".into());
    }
    let mut result = Results {
        hits: Vec::new(),
        counts: Counts::default(),
        truncated: None,
    };
    let mut stack = vec![(root.as_ref().clone(), 0usize)];
    let mut stack_bytes = root.as_os_str().as_encoded_bytes().len();
    let mut budget = limits.read;
    let mut output_bytes = 0usize;
    'directories: while let Some((folder, depth)) = stack.pop() {
        stack_bytes = stack_bytes.saturating_sub(folder.as_os_str().as_encoded_bytes().len());
        check(cancel)?;
        if folder != *root
            && let Err(error) = descendant(&root, &folder)
        {
            if error == "Linked search descendants are skipped" {
                result.counts.linked += 1;
            } else {
                result.counts.unreadable += 1;
            }
            continue;
        }
        let entries = match fs::read_dir(&folder) {
            Ok(e) => e,
            Err(_) => {
                result.counts.unreadable += 1;
                continue;
            }
        };
        // Read directory order is platform-dependent. Visit files in a
        // stable order before applying result, file and read limits. Buffer
        // names only, bounded independently of the hit and directory stacks.
        let mut names = Vec::new();
        let mut name_bytes = 0;
        let mut incomplete = None;
        for entry in entries {
            check(cancel)?;
            if result.counts.visited == limits.entries {
                incomplete = Some("directory-entry limit");
                break;
            }
            result.counts.visited += 1;
            let Ok(entry) = entry else {
                result.counts.unreadable += 1;
                continue;
            };
            let name = entry.file_name();
            name_bytes += name.len();
            if name_bytes > MAX_OUTPUT {
                incomplete = Some("directory name memory limit");
                break;
            }
            names.push(name);
        }
        names.sort_unstable();
        let children = stack.len();
        for name in names {
            check(cancel)?;
            let path = folder.join(name);
            let cost = path.as_os_str().as_encoded_bytes().len();
            if cost > MAX_PATH {
                result.counts.unreadable += 1;
                continue;
            }
            let metadata = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => {
                    result.counts.unreadable += 1;
                    continue;
                }
            };
            if linked(&metadata) {
                result.counts.linked += 1;
                continue;
            }
            if metadata.is_dir() {
                if query.subfolders {
                    if depth == limits.depth {
                        result.counts.depth += 1;
                        result.truncated = Some("subfolder depth limit");
                    } else if stack_bytes + cost > limits.output {
                        result.truncated = Some("pending-directory memory limit");
                        break 'directories;
                    } else {
                        stack_bytes += cost;
                        stack.push((path, depth + 1));
                    }
                }
                continue;
            }
            if !metadata.is_file() || !supported(&path) {
                result.counts.unsupported += 1;
                continue;
            }
            if metadata.len() > MAX_FILE as u64 {
                result.counts.oversized += 1;
                continue;
            }
            if result.counts.files == limits.files {
                result.truncated = Some("file limit");
                break 'directories;
            }
            if metadata.len() as usize > budget {
                result.truncated = Some("cumulative read limit");
                break 'directories;
            }
            result.counts.files += 1;
            let file = match read_text(&root, &path, cancel, &mut budget) {
                Ok(file) => file,
                Err(error) => {
                    check(cancel)?;
                    if error == "Cumulative search read limit reached" {
                        result.truncated = Some("cumulative read limit");
                        break 'directories;
                    }
                    if error == "Not script text" {
                        result.counts.binary += 1;
                    } else {
                        result.counts.unreadable += 1;
                    }
                    continue;
                }
            };
            let text = file.text.as_str();
            let bytes = text.as_bytes();
            let path = Arc::new(path);
            let mut digests = None;
            let mut start = 0;
            let mut scanned = 0;
            let mut line_number = 1;
            let mut line_end = None;
            // Queries hold no line breaks, so a match never spans lines: scan
            // the whole text and locate lines only up to each match.
            // Only Kelvin sign and long s fold to ASCII under Unicode simple
            // folding. Other UTF-8 bytes can stay in place during ASCII folding.
            let mut ascii;
            let mut unicode;
            let matches: &mut dyn Iterator<Item = Range<usize>> = if let Some(finder) = &finder
                && (!check_unicode
                    || text.is_ascii()
                    || (memchr::memmem::find(bytes, "K".as_bytes()).is_none()
                        && memchr::memmem::find(bytes, "ſ".as_bytes()).is_none()))
            {
                folded.clear();
                // Reuse one bounded buffer across files. Hits, digests and
                // previews always use the original decoded text.
                folded
                    .try_reserve_exact(bytes.len())
                    .map_err(|_| "Cannot allocate text search buffer")?;
                for chunk in bytes.chunks(65536) {
                    check(cancel)?;
                    folded.extend(chunk.iter().map(u8::to_ascii_lowercase));
                }
                ascii = finder
                    .find_iter(&folded)
                    .map(|at| at..at + query.text.len());
                &mut ascii
            } else {
                unicode = matcher.find_iter(text).map(|m| m.range());
                &mut unicode
            };
            for found in matches {
                check(cancel)?;
                let gap = &bytes[scanned..found.start];
                // Count line feeds in bulk. Only bare CRs add another
                // line, including the last byte of a gap before a match.
                if gap.len() >= 1024 {
                    if let Some(last) = memchr::memrchr2(b'\r', b'\n', gap) {
                        start = scanned + last + 1;
                        line_number += memchr::memchr_iter(b'\n', gap).count();
                        line_number += memchr::memchr_iter(b'\r', gap)
                            .filter(|&pos| gap.get(pos + 1) != Some(&b'\n'))
                            .count();
                        line_end = None;
                    }
                } else {
                    for n in memchr::memchr2_iter(b'\r', b'\n', gap) {
                        let end = scanned + n;
                        start = end + 1;
                        if bytes[end] == b'\n' && end > 0 && bytes[end - 1] == b'\r' {
                            continue;
                        }
                        line_number += 1;
                        line_end = None;
                    }
                }
                // Kept across hits: one long line must not be rescanned per hit.
                scanned = found.end;
                let end = *line_end.get_or_insert_with(|| {
                    memchr::memchr2(b'\r', b'\n', &bytes[found.end..])
                        .map_or(text.len(), |n| found.end + n)
                });
                let context = context(&text[start..end], found.start - start);
                let cost = std::mem::size_of::<Hit>()
                    + context.len()
                    + path.as_os_str().as_encoded_bytes().len();
                if result.hits.len() == limits.results || output_bytes + cost > limits.output {
                    result.truncated = Some("result limit");
                    break 'directories;
                }
                output_bytes += cost;
                let (raw_digest, text_digest) = *digests.get_or_insert_with(|| file.digests());
                result.hits.push(Hit {
                    path: path.clone(),
                    root: root.clone(),
                    raw_digest,
                    text_digest,
                    text_len: text.len(),
                    bytes: found,
                    line: line_number,
                    context,
                });
            }
        }
        if incomplete.is_some() {
            result.truncated = incomplete;
            break;
        }
        // Pop the first child first, preserving the order of older siblings.
        stack[children..].reverse();
    }
    check(cancel)?;
    result.counts.read_bytes = limits.read - budget;
    result
        .hits
        .sort_by(|a, b| a.path.cmp(&b.path).then(a.bytes.start.cmp(&b.bytes.start)));
    Ok(result)
}
/// Revalidate on the worker immediately before the existing asynchronous Open.
pub fn verify(hit: &Hit, cancel: &AtomicBool) -> Result<()> {
    let mut budget = MAX_FILE;
    let text = read_text(&hit.root, &hit.path, cancel, &mut budget)?;
    if text.text.len() != hit.text_len
        || text.digests() != (hit.raw_digest, hit.text_digest)
        || hit.bytes.start >= hit.bytes.end
        || text.text.get(hit.bytes.clone()).is_none()
    {
        return Err("Search result changed on disk; search again".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "text_search_tests.rs"]
mod tests;
