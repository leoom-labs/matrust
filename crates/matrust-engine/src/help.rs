//! Function help: embedded pages, user-file help comments and honest messages
//! for names MatRust does not support. The engine and the editor share this API.
use std::{
    borrow::Cow,
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
pub mod functions_table;
mod index;
pub mod overview;
pub use functions_table::FUNCTIONS;

const PAGES: &str = include_str!("../../../assets/help/functions.md");
const MATLAB_NAMES: &str = include_str!("../../../assets/help/matlab-names.txt");
/// Help reads at most this many bytes of a user file; help text sits at the top.
const MAX_USER_SOURCE: u64 = 1_000_000;
/// Initial stack buffer read for a user file; ordinary H1 blocks finish inside it.
const HEAD_READ_BYTES: usize = 4096;
/// Directory entries one path folder is scanned for `@Class` method files.
/// The class loader uses the same bound.
const MAX_DIR_ENTRIES: usize = 4096;

/// Where help looks for user functions and scripts: the Current Folder,
/// then the user search path folders, in the order calls resolve names.
#[derive(Clone, Debug, Default)]
pub struct PathContext {
    pub directory: Option<PathBuf>,
    pub path: Vec<PathBuf>,
}

/// The root of a lookup, kept even when descending into packages and classes.
#[derive(Clone, Copy)]
pub(crate) struct LookupFolder<'a> {
    pub root: &'a Path,
    pub added: bool,
}
impl LookupFolder<'_> {
    pub(crate) fn existing_file(self, relative: &Path) -> Option<PathBuf> {
        if self.added {
            crate::files::read_fallback::contained_file(self.root, relative)
        } else {
            let file = self.root.join(relative);
            crate::files::read_fallback::note_lookup_stat();
            file.is_file().then_some(file)
        }
    }
}
impl PathContext {
    #[inline]
    fn is_empty(&self) -> bool {
        self.directory.is_none() && self.path.is_empty()
    }

    pub(crate) fn folders(&self) -> impl Iterator<Item = LookupFolder<'_>> {
        self.directory
            .iter()
            .map(|root| LookupFolder { root, added: false })
            .chain(
                self.path
                    .iter()
                    .map(|root| LookupFolder { root, added: true }),
            )
    }
}

/// Split help markdown into `name -> page` without copying. A page runs from
/// its `## name` heading to the next `## ` heading; text before the first
/// heading is ignored, surrounding blank lines are dropped and the first
/// heading of a repeated name wins.
pub fn parse_pages(text: &str) -> BTreeMap<&str, &str> {
    let mut pages = BTreeMap::new();
    index::visit_pages(text, |name, raw_body| {
        pages
            .entry(name)
            .or_insert_with(|| index::page_body(raw_body));
    });
    pages
}

#[inline]
fn page_index() -> &'static index::PageIndex {
    index::page_index(PAGES)
}

/// The help page of a built-in function, as written (line endings normalized).
pub fn page(name: &str) -> Option<String> {
    page_index().page(name)
}

// Owners of Type.member pages in functions.md (kept sorted for binary search).
// A page for the prefix alone is insufficient: parallel is both a function and a package.
const MEMBER_PAGE_CLASSES: &[&str] = &[
    "ClassificationKNN",
    "ClassificationTree",
    "Figure",
    "GeneralizedLinearModel",
    "Image",
    "LinearModel",
    "Patch",
    "Rectangle",
    "RegressionTree",
    "Root",
    "Text",
    "TiledChartLayout",
    "VideoReader",
    "VideoWriter",
    "affinetform2d",
    "arima",
    "audioplayer",
    "audiorecorder",
    "cameraCalibrationErrors",
    "cameraIntrinsics",
    "cameraParameters",
    "cfit",
    "cvpartition",
    "cwtfilterbank",
    "datetime",
    "decomposition",
    "delaunayTriangulation",
    "digitalFilter",
    "duration",
    "garch",
    "imref2d",
    "matlab.apps.AppBase",
    "mpc",
    "parallel.FevalFuture",
    "pde.AnalyticGeometry",
    "pde.EigenResults",
    "pde.FEMesh",
    "pde.PDEModel",
    "pde.StationaryResults",
    "pde.TimeDependentResults",
    "prob.NormalDistribution",
    "ss",
    "table",
    "tf",
];

#[inline]
fn is_member_page_class(class: &str) -> bool {
    MEMBER_PAGE_CLASSES.binary_search(&class).is_ok()
}

// Canonical App Designer classes whose help is stored under the short name.
fn ui_page_name(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some(("matlab.ui", class @ "Figure"))
        | Some((
            "matlab.ui.container",
            class @ ("GridLayout" | "Panel" | "TabGroup" | "Tab" | "ButtonGroup"),
        ))
        | Some((
            "matlab.ui.control",
            class @ ("Button" | "StateButton" | "Label" | "EditField" | "NumericEditField"
            | "TextArea" | "DropDown" | "ListBox" | "CheckBox" | "RadioButton" | "Slider"
            | "Spinner" | "Switch" | "Table" | "UIAxes"),
        )) => class,
        _ => name,
    }
}

/// Help pages are prose: lines wider than the console wrap at spaces (MATLAB
/// prints help pre-wrapped), so they read without side-scrolling. Indented
/// lines (code, tables) keep their layout.
pub fn wrap_prose(text: &str, width: usize) -> String {
    let width = width.max(40);
    let mut result = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            result.push('\n');
        }
        if line.chars().count() <= width || line.starts_with(char::is_whitespace) {
            result.push_str(line);
            continue;
        }
        let mut column = 0;
        for word in line.split(' ') {
            let len = word.chars().count();
            if column > 0 && column + 1 + len > width {
                result.push_str("\n    ");
                column = 4;
            } else if column > 0 {
                result.push(' ');
                column += 1;
            }
            result.push_str(word);
            column += len;
        }
    }
    result
}

/// The first line of a built-in function's help page.
pub fn summary(name: &str) -> Option<&'static str> {
    page_index().summary(name)
}

/// MatRust implements `name` (case-sensitive).
pub fn is_supported(name: &str) -> bool {
    index::is_supported(name)
}

/// Whether `name` is in the MATLAB function-name list (case-sensitive).
pub fn is_matlab_name(name: &str) -> bool {
    index::is_matlab_name(name, MATLAB_NAMES)
}

/// Error text for a call that no user function or built-in handles.
pub fn unknown_function(name: &str) -> String {
    if is_supported(name) {
        format!("{name}: this call form is not supported yet")
    } else if is_matlab_name(name) {
        format!("'{name}' is a MATLAB function that MatRust does not support yet.")
    } else {
        format!("Undefined function or variable '{name}'.")
    }
}

/// The help comment block of MATLAB source: consecutive `%` lines at the top
/// of the file or after the `function` line (blank lines before the block
/// skipped). As in MATLAB, each line prints as one space plus the text after `%`.
pub fn h1_text(source: &str) -> Option<String> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut lines = source
        .lines()
        .skip_while(|l| l.trim().is_empty())
        .peekable();
    let top = comment_block(&mut lines);
    if !top.is_empty() {
        return Some(top);
    }
    let mut line = lines.next()?.trim_start();
    if !is_function_header(line) {
        return None;
    }
    // A signature continued with ... ends on its first line without one.
    while continues(line) {
        line = lines.next()?;
    }
    while lines.next_if(|l| l.trim().is_empty()).is_some() {}
    let after = comment_block(&mut lines);
    (!after.is_empty()).then_some(after)
}

#[inline]
fn is_function_header(trimmed_start: &str) -> bool {
    trimmed_start
        .strip_prefix("function")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '[']))
}

#[inline]
fn help_comment_line(line: &str) -> Option<&str> {
    line.trim_start()
        .strip_prefix('%')
        // A %{ block comment is not help text.
        .filter(|text| text.trim_end() != "{")
}

/// Whether the line ends in a `...` continuation: one before any `%` comment
/// and outside quotes.
fn continues(line: &str) -> bool {
    if !line.contains("...") {
        return false;
    }
    let mut quoted = None;
    let mut dots = 0;
    for c in line.chars() {
        match (quoted, c) {
            (Some(q), c) if c == q => quoted = None,
            (Some(_), _) => {}
            (None, '"') => quoted = Some('"'),
            (None, '\'') => quoted = Some('\''),
            (None, '%') => return false,
            (None, '.') => {
                dots += 1;
                if dots == 3 {
                    return true;
                }
                continue;
            }
            _ => {}
        }
        dots = 0;
    }
    false
}

fn comment_block<'a>(lines: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>) -> String {
    let mut block = String::new();
    while let Some(text) = lines.peek().and_then(|line| help_comment_line(line)) {
        if !block.is_empty() {
            block.push('\n');
        }
        block.push(' ');
        block.push_str(text.trim_end());
        lines.next();
    }
    block
}

#[derive(Debug, PartialEq, Eq)]
enum PrefixH1 {
    Done(Option<String>),
    NeedMore,
}

/// Extract H1 help from a byte prefix of a user file. When `eof` is false, only
/// `\n`-terminated lines are inspected and `NeedMore` is returned unless a
/// terminating non-comment line proves the H1 block is complete.
fn h1_from_bytes(mut bytes: &[u8], eof: bool) -> PrefixH1 {
    if let Some(rest) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        bytes = rest;
    } else if !eof && bytes.len() < 3 {
        return PrefixH1::NeedMore;
    }

    let mut pos = 0;
    let mut next_line = || -> Option<Cow<'_, str>> {
        if pos >= bytes.len() {
            return None;
        }
        let rem = &bytes[pos..];
        let (line_bytes, next_pos) = match rem.iter().position(|&b| b == b'\n') {
            Some(nl) => {
                let raw = &rem[..nl];
                let line = raw.strip_suffix(b"\r").unwrap_or(raw);
                (line, pos + nl + 1)
            }
            None if eof => (rem, bytes.len()),
            None => return None,
        };
        pos = next_pos;
        Some(String::from_utf8_lossy(line_bytes))
    };

    // 1. Skip leading blank lines.
    let first = loop {
        let Some(line) = next_line() else {
            return if eof {
                PrefixH1::Done(None)
            } else {
                PrefixH1::NeedMore
            };
        };
        if !line.trim().is_empty() {
            break line;
        }
    };

    // 2. Top-of-file comment block.
    if let Some(text) = help_comment_line(&first) {
        let mut block = String::with_capacity(text.len() + 1);
        block.push(' ');
        block.push_str(text.trim_end());
        loop {
            let Some(line) = next_line() else {
                return if eof {
                    PrefixH1::Done(Some(block))
                } else {
                    PrefixH1::NeedMore
                };
            };
            if let Some(text) = help_comment_line(&line) {
                block.push('\n');
                block.push(' ');
                block.push_str(text.trim_end());
            } else {
                return PrefixH1::Done(Some(block));
            }
        }
    }

    // 3. `function` header (possibly continued with `...`).
    if !is_function_header(first.trim_start()) {
        return PrefixH1::Done(None);
    }
    let mut header = first;
    while continues(&header) {
        let Some(next) = next_line() else {
            return if eof {
                PrefixH1::Done(None)
            } else {
                PrefixH1::NeedMore
            };
        };
        header = next;
    }

    // 4. Blank lines after the signature, then the comment block.
    let after_first = loop {
        let Some(line) = next_line() else {
            return if eof {
                PrefixH1::Done(None)
            } else {
                PrefixH1::NeedMore
            };
        };
        if !line.trim().is_empty() {
            break line;
        }
    };
    let Some(text) = help_comment_line(&after_first) else {
        return PrefixH1::Done(None);
    };
    let mut block = String::with_capacity(text.len() + 1);
    block.push(' ');
    block.push_str(text.trim_end());
    loop {
        let Some(line) = next_line() else {
            return if eof {
                PrefixH1::Done(Some(block))
            } else {
                PrefixH1::NeedMore
            };
        };
        if let Some(text) = help_comment_line(&line) {
            block.push('\n');
            block.push(' ');
            block.push_str(text.trim_end());
        } else {
            return PrefixH1::Done(Some(block));
        }
    }
}

#[inline]
fn is_identifier(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Stack-allocated `<valid_name>.<ext>` path (at most 63 + 1 + 2 = 66 ASCII bytes).
struct FileWithExt {
    buf: [u8; 66],
    len: usize,
}

impl FileWithExt {
    fn new(stem: &str, ext: &str) -> Self {
        let mut buf = [0u8; 66];
        let slen = stem.len();
        let elen = ext.len();
        buf[..slen].copy_from_slice(stem.as_bytes());
        buf[slen] = b'.';
        buf[slen + 1..slen + 1 + elen].copy_from_slice(ext.as_bytes());
        Self {
            buf,
            len: slen + 1 + elen,
        }
    }

    fn as_path(&self) -> &Path {
        Path::new(std::str::from_utf8(&self.buf[..self.len]).expect("ascii"))
    }
}

/// The text `help name` prints. User files (.mr, then .m) in the path context
/// come first, as for calls; then built-in pages and MATLAB name knowledge.
/// Unsupported name forms and unreadable user files become the returned text.
pub fn help_text(name: &str, path: &PathContext) -> String {
    help(name, path).unwrap_or_else(|error| error)
}

/// Like [`help_text`], but unsupported name forms and unreadable user files
/// are errors. `Cls.method` and `Cls/method` (and `pkg.Cls.method`) print the
/// leading comment of that method file in an `@` folder. `doc` does not.
pub fn help(name: &str, path: &PathContext) -> crate::Result<String> {
    topic(name, path, true)
}

/// `doc name`: the same text as [`help`] for a function, script or package
/// file. Class-folder method forms are left unresolved.
pub fn doc(name: &str, path: &PathContext) -> crate::Result<String> {
    topic(name, path, false)
}

fn topic(name: &str, path: &PathContext, search_methods: bool) -> crate::Result<String> {
    if let Some(text) = user_help(name, path)? {
        return Ok(text);
    }
    let index = page_index();
    if !is_identifier(name) {
        let key = ui_page_name(name);
        if search_methods {
            let has_slash = name.as_bytes().iter().any(|&b| b == b'/' || b == b'\\');
            if (has_slash || !path.is_empty())
                && let Some((class, method)) = help_method_borrowed(name, has_slash)
            {
                let member_class = is_member_page_class(class.as_ref());
                // Package functions and constructors take precedence over @ files.
                if !path.is_empty()
                    && (member_class || !index.contains(key))
                    && let Some(text) = method_help(name, path, class.as_ref(), method)?
                {
                    return Ok(text);
                }
                if member_class
                    && has_slash
                    && let Some(text) = index.member_page(class.as_ref(), method)
                {
                    return Ok(text);
                }
            }
        }
        if let Some(page) = index.page(key) {
            return Ok(page);
        }
        return Err(format!(
            "help: '{name}' is not a function name; help for folders, packages, methods and operators is not supported yet"
        ));
    }
    if let Some(page) = index.page(name) {
        return Ok(page);
    }
    if is_supported(name) {
        return Ok(format!("{name} is supported. No help page yet."));
    }
    if let Some(page) = index.package_class_page(name) {
        return Ok(page);
    }
    if is_matlab_name(name) {
        return Ok(format!(
            "{name} is a MATLAB function that MatRust does not support yet."
        ));
    }
    // The final line points to MatRust help; no help browser is available.
    let mut text = format!("\n{name} not found.\n\nType help to list the supported functions.");
    if let Some(similar) = index::similar_supported(name) {
        text.push_str("\nDid you mean ");
        text.push_str(similar);
        text.push('?');
    }
    Ok(text)
}

fn user_help(name: &str, path: &PathContext) -> crate::Result<Option<String>> {
    if path.is_empty() {
        return Ok(None);
    }
    // Fast path for ordinary identifiers: no `.`, zero Vec/String allocations.
    if !name.contains('.') {
        if !crate::files::valid_name(name) {
            return Ok(None);
        }
        let mr = FileWithExt::new(name, "mr");
        let m = FileWithExt::new(name, "m");
        return user_help_in_path(name, path, mr.as_path(), m.as_path());
    }
    // `a.b.name`: the file `name` in the package folders `+a/+b` of a folder.
    let mut parts = [""; 9];
    let mut count = 0;
    for part in name.split('.') {
        if count == parts.len() || !crate::files::valid_name(part) {
            return Ok(None);
        }
        parts[count] = part;
        count += 1;
    }
    let file_name = parts[count - 1];
    let mut mr_rel = PathBuf::new();
    for package in &parts[..count - 1] {
        let mut seg = [0u8; 64];
        seg[0] = b'+';
        seg[1..1 + package.len()].copy_from_slice(package.as_bytes());
        mr_rel.push(std::str::from_utf8(&seg[..1 + package.len()]).expect("ascii"));
    }
    let mut m_rel = mr_rel.clone();
    mr_rel.push(FileWithExt::new(file_name, "mr").as_path());
    m_rel.push(FileWithExt::new(file_name, "m").as_path());
    user_help_in_path(name, path, &mr_rel, &m_rel)
}

fn user_help_in_path(
    name: &str,
    path: &PathContext,
    mr_rel: &Path,
    m_rel: &Path,
) -> crate::Result<Option<String>> {
    let mut joined = PathBuf::new();
    for directory in path.folders() {
        for (extension, rel) in [("mr", mr_rel), ("m", m_rel)] {
            let found = if !directory.added {
                joined.clear();
                joined.push(directory.root);
                joined.push(rel);
                read_user_help(&joined, name, extension)?
            } else if let Some(file) = directory.existing_file(rel) {
                read_user_help(&file, name, extension)?
            } else {
                None
            };
            if let Some(text) = found {
                return Ok(Some(text));
            }
        }
    }
    Ok(None)
}

/// One method file in an `@Class` folder on the path.
pub(crate) struct MethodHit {
    pub path: PathBuf,
    /// Class name as `which` prints it (`Mk`, or `box.Bk` for `+box/@Bk`).
    pub class: String,
}

/// Method files named `name` in `@Class` folders that sit directly in `folders`.
///
/// Package folders are not walked: MATLAB's `which`, when the class is not
/// loaded, finds a method only as a separate file in an `@` folder that is
/// not inside a namespace. The class file `@Class/Class.m` is not a method.
/// `.mr` wins over `.m`; `all` keeps both. Class folders in one directory are
/// taken in name order. A directory that cannot be read is skipped, and a
/// directory is not read past [`MAX_DIR_ENTRIES`] entries.
pub(crate) fn method_files(folders: &PathContext, name: &str, all: bool) -> Vec<MethodHit> {
    if folders.is_empty() || !crate::files::valid_name(name) {
        return Vec::new();
    }
    let mr = FileWithExt::new(name, "mr");
    let m = FileWithExt::new(name, "m");
    let mut rel = PathBuf::new();
    let mut found = Vec::new();
    for folder in folders.folders() {
        let mut classes = Vec::new();
        let Ok(entries) = std::fs::read_dir(folder.root) else {
            continue;
        };
        for (count, entry) in entries.enumerate() {
            if count >= MAX_DIR_ENTRIES {
                break;
            }
            let Ok(entry) = entry else {
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() {
                continue;
            }
            let file_name = entry.file_name();
            let Some(class) = file_name.to_str().and_then(|n| n.strip_prefix('@')) else {
                continue;
            };
            if class == name || !crate::files::valid_name(class) {
                continue;
            }
            classes.push(class.to_owned());
        }
        classes.sort();
        for class in classes {
            let mut seg = [0u8; 64];
            seg[0] = b'@';
            seg[1..1 + class.len()].copy_from_slice(class.as_bytes());
            let class_dir = std::str::from_utf8(&seg[..1 + class.len()]).expect("ascii");
            for file in [mr.as_path(), m.as_path()] {
                rel.clear();
                rel.push(class_dir);
                rel.push(file);
                if let Some(path) = folder.existing_file(&rel) {
                    found.push(MethodHit {
                        path,
                        class: class.clone(),
                    });
                    if !all {
                        return found;
                    }
                }
            }
        }
    }
    found
}

/// Method files of the class `class` (`Mk` or `pkg.Sub.Cls`) named `method`:
/// `folder/@Mk/method.m`, or `folder/+pkg/+Sub/@Cls/method.m`. The class file
/// itself (`method` equal to the last part of `class`) is not a method.
pub(crate) fn class_method_files(
    folders: &PathContext,
    class: &str,
    method: &str,
    all: bool,
) -> Vec<MethodHit> {
    if folders.is_empty() || !crate::files::valid_name(method) {
        return Vec::new();
    }
    let mut parts = [""; 8];
    let mut count = 0;
    for part in class.split('.') {
        if count == parts.len() || !crate::files::valid_name(part) {
            return Vec::new();
        }
        parts[count] = part;
        count += 1;
    }
    let simple = parts[count - 1];
    if method == simple {
        return Vec::new();
    }
    let mut mr_rel = PathBuf::new();
    for part in &parts[..count - 1] {
        let mut seg = [0u8; 64];
        seg[0] = b'+';
        seg[1..1 + part.len()].copy_from_slice(part.as_bytes());
        mr_rel.push(std::str::from_utf8(&seg[..1 + part.len()]).expect("ascii"));
    }
    let mut class_seg = [0u8; 64];
    class_seg[0] = b'@';
    class_seg[1..1 + simple.len()].copy_from_slice(simple.as_bytes());
    mr_rel.push(std::str::from_utf8(&class_seg[..1 + simple.len()]).expect("ascii"));
    let mut m_rel = mr_rel.clone();
    mr_rel.push(FileWithExt::new(method, "mr").as_path());
    m_rel.push(FileWithExt::new(method, "m").as_path());

    let mut found = Vec::new();
    for folder in folders.folders() {
        for rel in [&mr_rel, &m_rel] {
            if let Some(path) = folder.existing_file(rel) {
                found.push(MethodHit {
                    path,
                    class: class.to_owned(),
                });
                if !all {
                    return found;
                }
            }
        }
    }
    found
}

/// `Cls.method` / `pkg.Cls.method`, or a slash form `Cls/method`, `@Cls/method`,
/// `+pkg/@Cls/method` (and `\` the same way). The method part may end in `.m`
/// or `.mr` only in a slash form: `Cls.m` is the method `m` of class `Cls`.
pub(crate) fn qualified_method(name: &str) -> Option<(String, String)> {
    let has_slash = name.contains(['/', '\\']);
    let (class, method) = qualified_method_borrowed(name, has_slash)?;
    Some((class.into_owned(), method.to_owned()))
}

fn qualified_method_borrowed<'a>(
    name: &'a str,
    has_slash: bool,
) -> Option<(Cow<'a, str>, &'a str)> {
    if has_slash {
        return slash_method_borrowed(name);
    }
    let mut count = 0usize;
    for part in name.split('.') {
        count += 1;
        if count > 8 || !crate::files::valid_name(part) {
            return None;
        }
    }
    if count < 2 {
        return None;
    }
    let (class, method) = name.rsplit_once('.')?;
    Some((Cow::Borrowed(class), method))
}

fn slash_method_borrowed(name: &str) -> Option<(Cow<'_, str>, &str)> {
    // A partial path (`toolbox/sin`, `C:\...`) is left to the caller.
    if name.starts_with(['/', '\\']) || name.contains(':') {
        return None;
    }
    let mut parts = [""; 9];
    let mut count = 0usize;
    for part in name.split(['/', '\\']).filter(|part| !part.is_empty()) {
        if count == parts.len() {
            return None;
        }
        parts[count] = part;
        count += 1;
    }
    if count < 2 {
        return None;
    }
    let last = parts[count - 1];
    let method = match last.rsplit_once('.') {
        Some((stem, "m" | "mr")) => stem,
        Some(_) => return None,
        None => last,
    };
    if !crate::files::valid_name(method) {
        return None;
    }
    let folders = &parts[..count - 1];
    let class_seg = folders[folders.len() - 1];
    let class_name = class_seg.strip_prefix('@').unwrap_or(class_seg);
    if !crate::files::valid_name(class_name) {
        return None;
    }
    if folders.len() == 1 {
        return Some((Cow::Borrowed(class_name), method));
    }
    let mut class = String::new();
    for pkg in &folders[..folders.len() - 1] {
        let pkg = pkg.strip_prefix('+')?;
        if !crate::files::valid_name(pkg) {
            return None;
        }
        if !class.is_empty() {
            class.push('.');
        }
        class.push_str(pkg);
    }
    class.push('.');
    class.push_str(class_name);
    Some((Cow::Owned(class), method))
}

/// Help also accepts a documented package class followed by a slash and member.
fn help_method_borrowed<'a>(name: &'a str, has_slash: bool) -> Option<(Cow<'a, str>, &'a str)> {
    if has_slash
        && let Some((class, member)) = name.split_once(['/', '\\'])
        && class.contains('.')
        && is_member_page_class(class)
    {
        let method = member
            .strip_suffix(".mr")
            .or_else(|| member.strip_suffix(".m"))
            .unwrap_or(member);
        return crate::files::valid_name(method).then_some((Cow::Borrowed(class), method));
    }
    qualified_method_borrowed(name, has_slash)
}

/// Help for `Cls.method`, `pkg.Cls.method`, `Cls/method` and `@Cls/method`
/// when that method file exists. Anything else is `None` (the caller's own
/// answer stands, including `help name` for a bare method-file name).
fn method_help(
    name: &str,
    path: &PathContext,
    class: &str,
    method: &str,
) -> crate::Result<Option<String>> {
    let Some(hit) = class_method_files(path, class, method, false)
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    let extension = hit
        .path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("m");
    read_user_help(&hit.path, name, extension)
}

fn read_user_help(file: &Path, name: &str, extension: &str) -> crate::Result<Option<String>> {
    let mut opened = match File::open(file) {
        Ok(f) => f,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let meta = match opened.metadata() {
        Ok(m) => m,
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    if !meta.is_file() {
        return Ok(None);
    }

    // Read an initial page on the stack. Almost all H1 help blocks terminate
    // well inside the first 4 KiB, avoiding full reads of large user files.
    let mut head = [0u8; HEAD_READ_BYTES];
    let mut filled = 0usize;
    let mut eof = false;
    while filled < head.len() {
        match opened.read(&mut head[filled..]) {
            Ok(0) => {
                eof = true;
                break;
            }
            Ok(n) => {
                filled += n;
                if let PrefixH1::Done(h1) = h1_from_bytes(&head[..filled], false) {
                    return Ok(Some(format_user_help(name, extension, h1)));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
    }
    if let PrefixH1::Done(h1) = h1_from_bytes(&head[..filled], eof) {
        return Ok(Some(format_user_help(name, extension, h1)));
    }

    // Fallback for headers extending past HEAD_READ_BYTES: read up to MAX_USER_SOURCE.
    let cap = (meta.len().min(MAX_USER_SOURCE) as usize).max(filled);
    let mut source = Vec::with_capacity(cap);
    source.extend_from_slice(&head[..filled]);
    let remaining = MAX_USER_SOURCE.saturating_sub(filled as u64);
    if let Err(e) = opened.take(remaining).read_to_end(&mut source) {
        return Err(format!("{}: {e}", file.display()));
    }
    let h1 = h1_text(&String::from_utf8_lossy(&source));
    Ok(Some(format_user_help(name, extension, h1)))
}

fn format_user_help(name: &str, extension: &str, h1: Option<String>) -> String {
    h1.unwrap_or_else(|| format!("\nNo help found for {name}.{extension}."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn reference_parse_pages(text: &str) -> BTreeMap<&str, &str> {
        let mut pages = BTreeMap::new();
        let mut current: Option<(&str, usize)> = None;
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            if let Some(heading) = line.strip_prefix("## ") {
                if let Some((name, start)) = current.take() {
                    pages
                        .entry(name)
                        .or_insert_with(|| reference_page_body(&text[start..at]));
                }
                current = heading
                    .split_whitespace()
                    .next()
                    .map(|name| (name, at + line.len()));
            }
            at += line.len();
        }
        if let Some((name, start)) = current {
            pages
                .entry(name)
                .or_insert_with(|| reference_page_body(&text[start..]));
        }
        pages
    }

    fn reference_page_body(mut body: &str) -> &str {
        while let Some((line, rest)) = body.split_once('\n')
            && line.trim().is_empty()
        {
            body = rest;
        }
        body.trim_end()
    }

    #[test]
    fn member_page_classes_remain_strictly_sorted() {
        assert!(MEMBER_PAGE_CLASSES.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn parse_pages_matches_reference_on_full_markdown_and_edge_cases() {
        assert_eq!(parse_pages(PAGES), reference_parse_pages(PAGES));

        let edge_cases = [
            "",
            "no headings at all\n",
            "## a",
            "## a\n",
            "## a\n## b\nbody",
            "## a\r\n## b\r\nbody\r\n",
            "## \nbody\n## b\nB",
            "## a\nfirst\n## \nignored\n## b\nB",
            "## a\n\n  \n\t\nA.\n### sub\nmore\n\n## a\ndup\n## c   trailing\nC",
            "preamble\nfoo ## not_heading\n## ok\n\u{00a0}\nBody.",
            "## ",
        ];
        for case in edge_cases {
            assert_eq!(
                parse_pages(case),
                reference_parse_pages(case),
                "mismatch on {case:?}"
            );
        }
    }

    #[test]
    fn page_index_matches_parsed_pages_and_package_classes() {
        let ref_pages = reference_parse_pages(PAGES);
        for (&name, &body) in &ref_pages {
            assert_eq!(page(name).as_deref(), Some(body.replace('\r', "").as_str()));
            assert_eq!(summary(name), body.lines().next());
        }
        assert_eq!(page("nonexistent_builtin_xyz"), None);
        assert_eq!(summary("nonexistent_builtin_xyz"), None);

        // Verify package_class_page against brute-force scan over all parsed keys.
        let mut candidates: BTreeSet<&str> = BTreeSet::new();
        for &key in ref_pages.keys() {
            if let Some((pkg, class)) = key.split_once('.')
                && class.starts_with(|c: char| c.is_ascii_uppercase())
                && pkg.chars().all(|c| c.is_ascii_lowercase())
            {
                candidates.insert(class);
            }
        }
        candidates.insert("NonExistentCap");
        candidates.insert("sin");
        candidates.insert("PDEModel");
        candidates.insert("NormalDistribution");
        for cand in candidates {
            let expected = if !cand.starts_with(|c: char| c.is_ascii_uppercase()) {
                None
            } else {
                let mut found = ref_pages.keys().filter(|key| {
                    key.split_once('.').is_some_and(|(pkg, class)| {
                        class == cand && pkg.chars().all(|c| c.is_ascii_lowercase())
                    })
                });
                match (found.next(), found.next()) {
                    (Some(k), None) => Some(ref_pages[k].replace('\r', "")),
                    _ => None,
                }
            };
            assert_eq!(page_index().package_class_page(cand), expected, "{cand}");
        }
    }

    #[test]
    fn supported_similar_and_matlab_names_match_reference() {
        for &f in FUNCTIONS {
            assert!(is_supported(f), "{f}");
            assert_eq!(
                index::similar_supported(f),
                FUNCTIONS
                    .iter()
                    .copied()
                    .find(|c| c.eq_ignore_ascii_case(f)),
                "exact {f}"
            );
        }
        for query in [
            "Sin",
            "LINSPACE",
            "inf",
            "INF",
            "nan",
            "NAN",
            "ESTIMATE",
            "nonexistentthing",
            "qqqzzz",
            "a_very_long_identifier_name_that_exceeds_sixty_four_bytes_by_a_lot_1234567890",
        ] {
            assert_eq!(is_supported(query), FUNCTIONS.contains(&query), "{query}");
            assert_eq!(
                index::similar_supported(query),
                FUNCTIONS
                    .iter()
                    .copied()
                    .find(|c| c.eq_ignore_ascii_case(query)),
                "similar {query}"
            );
        }

        let ref_matlab: BTreeSet<&str> = MATLAB_NAMES
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        for &name in &ref_matlab {
            assert!(is_matlab_name(name), "{name}");
        }
        for miss in ["", "#", "UiHtml", "qqqzzz", "nonexistent_var"] {
            assert_eq!(is_matlab_name(miss), ref_matlab.contains(miss), "{miss}");
        }
    }

    #[test]
    fn streaming_h1_reader_matches_h1_text_across_boundaries() {
        let long_blanks = format!(
            "{}{}",
            "\n".repeat(HEAD_READ_BYTES + 20),
            "% LATE\n% line2\nx=1;\n"
        );
        let long_comment = format!(
            "function y = big(x)\n% {}\n% tail\ny = x;\nend\n",
            "a".repeat(HEAD_READ_BYTES + 128)
        );
        let big_body = format!(
            "function y = bigbody(x)\n% BIGBODY  Summary.\n%   Detail.\n\n{}\nend\n",
            "y = x + 1;\n".repeat(20_000)
        );
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("empty", b"".to_vec()),
            ("bom_only", b"\xef\xbb\xbf".to_vec()),
            ("bom_comment", b"\xef\xbb\xbf  % indented\n%second".to_vec()),
            ("top_no_newline", b"%A\n%B".to_vec()),
            (
                "crlf",
                b"% LEGACY\r\n%   Two.\r\nfunction legacy()\r\nend\r\n".to_vec(),
            ),
            (
                "block_comment",
                b"function f\n%{\nblock\n%}\nend\n".to_vec(),
            ),
            (
                "continued",
                b"function y = f(x, ...\n  z)\n% Help.\ny = x;\nend\n".to_vec(),
            ),
            (
                "invalid_utf8_in_comment",
                b"% hi \xff there\nx = 1;\n".to_vec(),
            ),
            (
                "invalid_utf8_in_body",
                b"function f\n% OK.\nx = '\xff';\nend\n".to_vec(),
            ),
            ("long_blanks", long_blanks.into_bytes()),
            ("long_comment", long_comment.into_bytes()),
            ("big_body", big_body.into_bytes()),
        ];

        let dir = std::env::temp_dir().join(format!("matrust_help_unit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        for (label, bytes) in cases {
            let file = dir.join(format!("{label}.m"));
            std::fs::write(&file, &bytes).unwrap();
            let expected = format_user_help(label, "m", h1_text(&String::from_utf8_lossy(&bytes)));
            let actual = read_user_help(&file, label, "m").unwrap().unwrap();
            assert_eq!(actual, expected, "case {label}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn qualified_method_and_help_routing_preserve_semantics() {
        assert_eq!(
            qualified_method("Cls.meth"),
            Some(("Cls".into(), "meth".into()))
        );
        assert_eq!(
            qualified_method("pkg.Cls.meth"),
            Some(("pkg.Cls".into(), "meth".into()))
        );
        assert_eq!(
            qualified_method("@Cls/meth.m"),
            Some(("Cls".into(), "meth".into()))
        );
        assert_eq!(
            qualified_method("+pkg/@Cls/meth.mr"),
            Some(("pkg.Cls".into(), "meth".into()))
        );
        assert_eq!(qualified_method("/abs/path"), None);
        assert_eq!(qualified_method("C:\\cls\\meth"), None);
        assert_eq!(qualified_method("a.b.c.d.e.f.g.h.i"), None);

        let empty = PathContext::default();
        assert_eq!(
            help("VideoReader/readFrame", &empty).unwrap(),
            help("VideoReader.readFrame", &empty).unwrap()
        );
        assert_eq!(
            help("pde.PDEModel/generateMesh", &empty).unwrap(),
            help("pde.PDEModel.generateMesh", &empty).unwrap()
        );
        assert_eq!(
            help("matlab.ui.control.Button", &empty).unwrap(),
            page("Button").unwrap()
        );
        assert_eq!(
            doc("matlab.ui.control.Button", &empty).unwrap(),
            page("Button").unwrap()
        );
        assert_eq!(
            help("PDEModel", &empty).unwrap(),
            page("pde.PDEModel").unwrap()
        );
        assert!(
            help("Sin", &empty)
                .unwrap()
                .ends_with("\nDid you mean sin?")
        );
        assert!(help("matlab.ui.container.Button", &empty).is_err());
    }

    #[test]
    fn page_index_crlf_and_ambiguous_package_classes() {
        const SAMPLE: &str = "## a\r\nFirst.\r\nSecond.\r\n## p.Unique\r\nUnique.\r\n## p.Amb\r\nOne.\r\n## q.Amb\r\nTwo.\r\n## p.Unique\r\nDup ignored.\r\n";
        let idx = index::PageIndex::build(SAMPLE);
        assert_eq!(idx.page("a").as_deref(), Some("First.\nSecond."));
        assert_eq!(idx.summary("a"), Some("First."));
        assert_eq!(idx.package_class_page("Unique").as_deref(), Some("Unique."));
        assert_eq!(idx.package_class_page("Amb"), None);
        assert_eq!(idx.package_class_page("a"), None);
    }

    #[test]
    fn user_help_and_method_files_preserve_precedence() {
        let dir = std::env::temp_dir().join(format!("matrust_help_paths_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Added folders are canonical, as `addpath` stores them (`\\?\` on Windows).
        let dir = dir.canonicalize().unwrap();
        let cwd = dir.join("cwd");
        let added = dir.join("added");
        std::fs::create_dir_all(cwd.join("+pkg/+sub")).unwrap();
        std::fs::create_dir_all(cwd.join("@Mk")).unwrap();
        std::fs::create_dir_all(added.join("+ns/@Bk")).unwrap();

        std::fs::write(cwd.join("dup.mr"), "% MR wins\n").unwrap();
        std::fs::write(cwd.join("dup.m"), "% M loses\n").unwrap();
        std::fs::write(cwd.join("+pkg/+sub/deep.m"), "function deep\n% DEEP\nend\n").unwrap();
        std::fs::write(cwd.join("@Mk/Mk.m"), "% class file not method\n").unwrap();
        std::fs::write(cwd.join("@Mk/step.m"), "function step\n% MK STEP\nend\n").unwrap();
        std::fs::write(added.join("only_added.m"), "% FROM ADDED\n").unwrap();
        std::fs::write(added.join("+ns/@Bk/run.mr"), "% NS BK RUN\n").unwrap();

        let ctx = PathContext {
            directory: Some(cwd),
            path: vec![added],
        };
        assert_eq!(help("dup", &ctx).unwrap(), "  MR wins");
        assert_eq!(help("only_added", &ctx).unwrap(), "  FROM ADDED");
        assert_eq!(help("pkg.sub.deep", &ctx).unwrap(), "  DEEP");
        assert_eq!(doc("pkg.sub.deep", &ctx).unwrap(), "  DEEP");
        assert_eq!(help("Mk.step", &ctx).unwrap(), "  MK STEP");
        assert_eq!(help("@Mk/step.m", &ctx).unwrap(), "  MK STEP");
        assert!(doc("Mk.step", &ctx).is_err());
        assert_eq!(help("ns.Bk.run", &ctx).unwrap(), "  NS BK RUN");
        assert_eq!(help("+ns/@Bk/run.mr", &ctx).unwrap(), "  NS BK RUN");

        let hits = method_files(&ctx, "step", true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].class, "Mk");
        assert!(method_files(&ctx, "Mk", true).is_empty());

        let class_hits = class_method_files(&ctx, "ns.Bk", "run", false);
        assert_eq!(class_hits.len(), 1);
        assert_eq!(class_hits[0].class, "ns.Bk");
        assert!(class_method_files(&ctx, "Mk", "Mk", true).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
