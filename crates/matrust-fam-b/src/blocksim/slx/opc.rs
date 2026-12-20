//! Bounded Open Packaging Conventions (ISO/IEC 29500-2) ZIP and XML helpers
//! shared by the `blocksim::slx` writer (`s4b`) and reader (`s4c`/`s4d`).
use crate::Result;
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use zip::{
    CompressionMethod, DateTime, ZipArchive, ZipWriter,
    read::{ArchiveOffset, Config},
    write::SimpleFileOptions,
};

/// Upper bound on raw `.slx` archive bytes (matches `blocksim::file::MAX_FILE_BYTES`).
pub const MAX_ARCHIVE_BYTES: usize = 64 << 20;
/// Upper bound on a single inflated OPC part (32 MiB).
pub const MAX_PART_BYTES: usize = 32 << 20;
/// Upper bound on total inflated bytes across all parts of one archive (128 MiB).
pub const MAX_TOTAL_BYTES: u64 = 128 << 20;
/// Upper bound on directory entries in a single archive.
pub const MAX_PARTS: usize = 4096;
/// Upper bound on ZIP central directory bytes (enough for 4096 max-length part names).
const MAX_CENTRAL_DIR_BYTES: usize = 2 << 20;

/// Upper bound on XML element nesting depth.
pub const MAX_XML_DEPTH: usize = 64;
/// Upper bound on XML attributes per element.
pub const MAX_XML_ATTRS: usize = 64;
/// Upper bound on XML parameter text length (matches `blocksim::diagram::MAX_VALUE`).
pub const MAX_XML_VALUE_BYTES: usize = 65_536;
/// Upper bound on XML parser events per part.
pub const MAX_XML_EVENTS: usize = 2_000_000;

/// OPC Content Types XML namespace.
pub const CONTENT_TYPES_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
/// OPC Relationships XML namespace.
pub const RELS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

/// Relationship type for `simulink/blockdiagram.xml`.
pub const REL_BLOCK_DIAGRAM: &str =
    "http://schemas.mathworks.com/simulink/2010/relationships/blockDiagram";
/// Relationship type for `simulink/configSetInfo.xml`.
pub const REL_CONFIG_SET_INFO: &str =
    "http://schemas.mathworks.com/simulink/2014/relationships/configSetInfo";
/// MatRust relationship type for optional `simulink/modelworkspace.xml`.
pub const REL_MODEL_WORKSPACE: &str =
    "http://schemas.matrust.org/simulink/2026/relationships/modelWorkspace";

/// Content type for `.rels` parts.
pub const CT_RELS: &str = "application/vnd.openxmlformats-package.relationships+xml";
/// Default content type for `.xml` parts.
pub const CT_XML: &str = "application/xml";
/// Content type for `simulink/blockdiagram.xml`.
pub const CT_BLOCK_DIAGRAM: &str = "application/vnd.mathworks.simulink.blockDiagram+xml";
/// Content type for `simulink/configSetInfo.xml`.
pub const CT_CONFIG_SET_INFO: &str = "application/vnd.mathworks.simulink.configSetInfo+xml";
/// Content type for `simulink/configSet0.xml`.
pub const CT_CONFIG_SET: &str = "application/vnd.mathworks.simulink.configSet+xml";
/// Content type for `simulink/modelworkspace.xml`.
pub const CT_MODEL_WORKSPACE: &str = "application/vnd.matrust.simulink.modelWorkspace+xml";

/// Cancellation check used across ZIP I/O and XML parsing.
pub fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("SLX: cancelled".into())
    } else {
        Ok(())
    }
}

/// Validates a canonical OPC package part name (relative POSIX path without
/// leading `/`, backslashes, colons, percent escapes, control characters, or
/// `.` / `..` / empty segments).
pub fn part_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 256
        || !name.is_ascii()
        || name.bytes().any(|b| !(0x20..0x7f).contains(&b))
        || name.contains(['\\', ':', '%', '\0'])
        || name
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(format!("SLX: noncanonical package part name '{name}'"));
    }
    Ok(())
}

/// Reads an `.slx` archive from disk with size bounds, cancellation checks,
/// and concurrent-modification detection.
pub fn read_archive_file(path: &Path, cancel: &AtomicBool) -> Result<Vec<u8>> {
    check_cancel(cancel)?;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let before = file.metadata().map_err(|e| e.to_string())?;
    if !before.is_file() || before.len() > MAX_ARCHIVE_BYTES as u64 {
        return Err("SLX: regular archive at most 64 MiB required".into());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(before.len() as usize)
        .map_err(|_| "SLX: archive allocation failed")?;
    let mut chunk = [0u8; 32768];
    loop {
        check_cancel(cancel)?;
        let n = file.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if bytes.len().saturating_add(n) > MAX_ARCHIVE_BYTES {
            return Err("SLX: archive grew beyond 64 MiB".into());
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    let after = file.metadata().map_err(|e| e.to_string())?;
    if before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
        || bytes.len() as u64 != before.len()
    {
        return Err("SLX: source changed while opening; retry explicitly".into());
    }
    check_cancel(cancel)?;
    Ok(bytes)
}

/// Admission check capping the classic single-disk ZIP EOCD directory before
/// `ZipArchive` allocates from its entry count.
fn directory_limit(bytes: &[u8], cancel: &AtomicBool) -> Result<usize> {
    if bytes.len() < 22 || bytes.len() > MAX_ARCHIVE_BYTES {
        return Err("SLX: invalid or oversized archive".into());
    }
    let mut candidate = None;
    for i in 0..=bytes.len() - 22 {
        if i.is_multiple_of(32768) {
            check_cancel(cancel)?;
        }
        if &bytes[i..i + 4] != b"PK\x05\x06" {
            continue;
        }
        let u16_at = |n| u16::from_le_bytes([bytes[i + n], bytes[i + n + 1]]) as usize;
        if i + 22 + u16_at(20) > bytes.len() {
            continue;
        }
        if candidate.is_some() {
            return Err("SLX: ambiguous ZIP directory footer".into());
        }
        candidate = Some(i);
    }
    let i = candidate.ok_or("SLX: classic single-disk ZIP required (ZIP64 unsupported)")?;
    let u16_at = |n| u16::from_le_bytes([bytes[i + n], bytes[i + n + 1]]) as usize;
    let u32_at = |n| u32::from_le_bytes(bytes[i + n..i + n + 4].try_into().unwrap()) as usize;
    if i + 22 + u16_at(20) != bytes.len() {
        return Err("SLX: trailing bytes after ZIP directory footer".into());
    }
    let count = u16_at(10);
    if u16_at(4) != 0
        || u16_at(6) != 0
        || u16_at(8) != count
        || !(1..=MAX_PARTS).contains(&count)
        || u32_at(12) > MAX_CENTRAL_DIR_BYTES
        || u32_at(16).checked_add(u32_at(12)) != Some(i)
        || i >= 20 && &bytes[i - 20..i - 16] == b"PK\x06\x07"
    {
        return Err("SLX: ZIP64/multipart or directory resource limit unsupported".into());
    }
    Ok(count)
}

/// Bounded classic single-disk OPC ZIP reader.
pub struct Package<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    names: Vec<String>,
    cancel: &'a AtomicBool,
    consumed: u64,
}

impl<'a> Package<'a> {
    pub fn new(bytes: &'a [u8], cancel: &'a AtomicBool) -> Result<Self> {
        let expected = directory_limit(bytes, cancel)?;
        check_cancel(cancel)?;
        let mut archive = ZipArchive::with_config(
            Config {
                archive_offset: ArchiveOffset::Known(0),
            },
            Cursor::new(bytes),
        )
        .map_err(|e| format!("SLX ZIP: {e}"))?;
        if archive.len() != expected {
            return Err("SLX: duplicate archive member names".into());
        }
        let mut total = 0u64;
        let mut seen = BTreeSet::new();
        let mut names = Vec::with_capacity(archive.len());
        for i in 0..archive.len() {
            check_cancel(cancel)?;
            let entry = archive
                .by_index_raw(i)
                .map_err(|e| format!("SLX ZIP: {e}"))?;
            let name =
                std::str::from_utf8(entry.name_raw()).map_err(|_| "SLX: non-UTF8 member name")?;
            part_name(name)?;
            if !seen.insert(name.to_ascii_lowercase())
                || entry.encrypted()
                || !matches!(
                    entry.compression(),
                    CompressionMethod::Stored | CompressionMethod::Deflated
                )
                || entry
                    .unix_mode()
                    .is_some_and(|m| m & 0o170000 != 0 && m & 0o170000 != 0o100000)
            {
                return Err(
                    "SLX: ambiguous, encrypted, nonregular or unsupported compressed member".into(),
                );
            }
            total = total
                .checked_add(entry.size())
                .ok_or("SLX: expanded size overflow")?;
            if total > MAX_TOTAL_BYTES || entry.size() > MAX_PART_BYTES as u64 {
                return Err("SLX: declared expanded metadata exceeds bounds".into());
            }
            names.push(name.to_owned());
        }
        Ok(Self {
            archive,
            names,
            cancel,
            consumed: 0,
        })
    }

    /// Canonical names of all parts in directory order.
    pub fn part_names(&self) -> &[String] {
        &self.names
    }

    /// Whether a part with exact canonical name `name` exists in the package.
    pub fn has_part(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }

    /// Reads and inflates part `name` within strict size and cancellation bounds.
    pub fn part(&mut self, name: &str) -> Result<Vec<u8>> {
        part_name(name)?;
        check_cancel(self.cancel)?;
        let mut file = self
            .archive
            .by_name(name)
            .map_err(|e| format!("SLX part {name}: {e}"))?;
        let declared = file.size();
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(declared as usize)
            .map_err(|_| "SLX: metadata allocation failed")?;
        let mut chunk = [0u8; 32768];
        loop {
            check_cancel(self.cancel)?;
            let n = file
                .read(&mut chunk)
                .map_err(|e| format!("SLX part {name}: {e}"))?;
            if n == 0 {
                break;
            }
            self.consumed = self
                .consumed
                .checked_add(n as u64)
                .ok_or("SLX: expanded byte overflow")?;
            if bytes.len().saturating_add(n) > MAX_PART_BYTES
                || bytes.len() as u64 + n as u64 > declared
                || self.consumed > MAX_TOTAL_BYTES
            {
                return Err("SLX: actual inflated metadata exceeds bounds".into());
            }
            bytes.extend_from_slice(&chunk[..n]);
        }
        if bytes.len() as u64 != declared {
            return Err("SLX: truncated metadata part".into());
        }
        Ok(bytes)
    }
}

/// Writes an OPC classic single-disk ZIP archive with deterministic entry
/// order, fixed timestamp, `Deflated` compression, canonical part-name
/// validation, case-insensitive duplicate rejection, and size bounds.
pub fn write_opc_zip(parts: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    if parts.is_empty() || parts.len() > MAX_PARTS {
        return Err(format!(
            "SLX: archive must contain between 1 and {MAX_PARTS} parts"
        ));
    }
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for &(name, data) in parts {
        part_name(name)?;
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(format!("SLX: duplicate archive member '{name}'"));
        }
        if data.len() > MAX_PART_BYTES {
            return Err(format!(
                "SLX: part '{name}' exceeds {MAX_PART_BYTES} byte limit"
            ));
        }
        total = total
            .checked_add(data.len() as u64)
            .ok_or("SLX: total archive size overflow")?;
        if total > MAX_TOTAL_BYTES {
            return Err(format!(
                "SLX: total uncompressed parts exceed {MAX_TOTAL_BYTES} bytes"
            ));
        }
    }

    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default())
        .large_file(false);

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, data) in parts {
        zip.start_file(name, options)
            .map_err(|e| format!("SLX ZIP write '{name}': {e}"))?;
        zip.write_all(data)
            .map_err(|e| format!("SLX ZIP write '{name}': {e}"))?;
    }
    let bytes = zip
        .finish()
        .map_err(|e| format!("SLX ZIP finish: {e}"))?
        .into_inner();
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err(format!(
            "SLX: archive exceeds {} MiB size limit",
            MAX_ARCHIVE_BYTES >> 20
        ));
    }
    Ok(bytes)
}

/// Writes `bytes` atomically to `path` via an exclusively created unique
/// sibling temporary file, fsync, and atomic rename.
pub fn write_atomic_file(path: &Path, bytes: &[u8], context: &str) -> Result<()> {
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err(format!(
            "Model file exceeds its {} MiB size limit.",
            MAX_ARCHIVE_BYTES >> 20
        ));
    }
    crate::files::atomic_write(path, bytes).map_err(|e| format!("{context}: {e}."))
}

/// Parsed XML element tree node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub attrs: BTreeMap<String, String>,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }

    pub fn required_attr(&self, name: &str) -> Result<&str> {
        self.attr(name)
            .ok_or_else(|| format!("SLX XML {}: missing {name}", self.name))
    }

    pub fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|n| n.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children.iter().filter(move |n| n.name == name)
    }

    pub fn one(&self, name: &str) -> Result<&Self> {
        let mut found = self.children.iter().filter(|n| n.name == name);
        let first = found
            .next()
            .ok_or_else(|| format!("SLX XML {}: missing {name}", self.name))?;
        if found.next().is_some() {
            return Err(format!("SLX XML: duplicate {name}"));
        }
        Ok(first)
    }

    /// Direct `<P Name="...">value</P>` properties, preserving exact text.
    pub fn properties(&self) -> Result<BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        for p in self.children.iter().filter(|p| p.name == "P") {
            if !p.children.is_empty() {
                return Err("SLX: structured parameter unsupported".into());
            }
            let name = p.required_attr("Name")?;
            if out.insert(name.to_owned(), p.text.clone()).is_some() {
                return Err(format!("SLX: duplicate parameter {name}"));
            }
        }
        Ok(out)
    }
}

fn start_element(e: &BytesStart<'_>, reader: &Reader<&[u8]>, max_text: usize) -> Result<Element> {
    let name = std::str::from_utf8(e.name().as_ref())
        .map_err(|_| "SLX: non-UTF8 XML element")?
        .to_owned();
    if name.len() > 128 || name.contains(':') {
        return Err("SLX: unsupported XML element namespace/name".into());
    }
    let mut attrs = BTreeMap::new();
    for attr in e.attributes() {
        if attrs.len() >= MAX_XML_ATTRS {
            return Err("SLX: XML attribute limit".into());
        }
        let a = attr.map_err(|e| e.to_string())?;
        let key = std::str::from_utf8(a.key.as_ref()).map_err(|_| "SLX: non-UTF8 XML attribute")?;
        let value = a
            .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, reader.decoder())
            .map_err(|e| e.to_string())?;
        if key.len() > 128
            || value.len() > max_text
            || attrs.insert(key.to_owned(), value.into_owned()).is_some()
        {
            return Err("SLX: duplicate or oversized XML attribute".into());
        }
    }
    Ok(Element {
        name,
        attrs,
        text: String::new(),
        children: Vec::new(),
    })
}

/// Bounded, cancellable UTF-8 XML tree parser (depth <= 64, text <= 65_536,
/// events <= 2_000_000; rejects DTD, CDATA, PIs, and custom entities).
pub fn parse_xml(bytes: &[u8], cancel: &AtomicBool) -> Result<Element> {
    parse_xml_with_text_limit(bytes, MAX_XML_VALUE_BYTES, cancel)
}

/// Same as [`parse_xml`] with a caller-chosen per-element text limit (capped
/// at [`MAX_PART_BYTES`]), e.g. for `simulink/modelworkspace.xml`.
pub fn parse_xml_with_text_limit(
    bytes: &[u8],
    max_text: usize,
    cancel: &AtomicBool,
) -> Result<Element> {
    let max_text = max_text.min(MAX_PART_BYTES);
    std::str::from_utf8(bytes).map_err(|_| "SLX: UTF8 XML required")?;
    let mut reader = Reader::from_reader(bytes);
    let mut stack: Vec<Element> = Vec::new();
    let mut root = None;
    let mut events = 0usize;
    let mut declaration_seen = false;
    loop {
        if events.is_multiple_of(256) {
            check_cancel(cancel)?;
        }
        events += 1;
        if events > MAX_XML_EVENTS {
            return Err("SLX: XML event limit".into());
        }
        let event = reader.read_event().map_err(|e| format!("SLX XML: {e}"))?;
        let closed = match event {
            Event::Start(e) => {
                if stack.len() >= MAX_XML_DEPTH {
                    return Err("SLX: XML depth limit".into());
                }
                stack.push(start_element(&e, &reader, max_text)?);
                None
            }
            Event::Empty(e) => {
                if stack.len() >= MAX_XML_DEPTH {
                    return Err("SLX: XML depth limit".into());
                }
                Some(start_element(&e, &reader, max_text)?)
            }
            Event::End(_) => Some(stack.pop().ok_or("SLX: unmatched XML end")?),
            Event::Text(e) => {
                let value = e.decode().map_err(|e| e.to_string())?;
                if let Some(n) = stack.last_mut() {
                    if n.text.len().saturating_add(value.len()) > max_text {
                        return Err(format!("SLX: parameter text exceeds {max_text} bytes"));
                    }
                    n.text.push_str(&value);
                } else if !value.trim().is_empty() {
                    return Err("SLX: text outside XML root".into());
                }
                None
            }
            Event::GeneralRef(e) => {
                let raw = e.decode().map_err(|e| e.to_string())?;
                let encoded = format!("&{raw};");
                let value = quick_xml::escape::unescape(&encoded)
                    .map_err(|_| "SLX: custom XML entities unsupported")?;
                let n = stack.last_mut().ok_or("SLX: reference outside XML root")?;
                if n.text.len().saturating_add(value.len()) > max_text {
                    return Err(format!("SLX: parameter text exceeds {max_text} bytes"));
                }
                n.text.push_str(&value);
                None
            }
            Event::Decl(e) => {
                if declaration_seen || root.is_some() || !stack.is_empty() {
                    return Err("SLX: misplaced or duplicate XML declaration".into());
                }
                declaration_seen = true;
                if e.encoding()
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .is_some_and(|v| !v.eq_ignore_ascii_case(b"utf-8"))
                {
                    return Err("SLX: UTF8 XML declaration required".into());
                }
                None
            }
            Event::Comment(_) => None,
            Event::Eof => break,
            _ => return Err("SLX: DTD, CDATA and processing instructions unsupported".into()),
        };
        if let Some(n) = closed {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(n);
            } else if root.replace(n).is_some() {
                return Err("SLX: multiple XML roots".into());
            }
        }
    }
    if !stack.is_empty() {
        return Err("SLX: truncated XML tree".into());
    }
    check_cancel(cancel)?;
    root.ok_or_else(|| "SLX: empty XML".into())
}

/// Checks that `text` contains only legal XML 1.0 characters (no control chars
/// below 0x20 except `\t`, `\n`, `\r`).
fn check_xml_chars(text: &str) -> Result<()> {
    for ch in text.chars() {
        let code = ch as u32;
        if (code < 0x20 && !matches!(ch, '\t' | '\n' | '\r')) || matches!(code, 0xFFFE | 0xFFFF) {
            return Err(format!(
                "SLX: illegal XML 1.0 control character U+{code:04X} cannot be written"
            ));
        }
    }
    Ok(())
}

fn push_escaped_attr(out: &mut String, text: &str) -> Result<()> {
    check_xml_chars(text)?;
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            '\n' => out.push_str("&#10;"),
            '\t' => out.push_str("&#9;"),
            _ => out.push(ch),
        }
    }
    Ok(())
}

fn push_escaped_text(out: &mut String, text: &str) -> Result<()> {
    check_xml_chars(text)?;
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(ch),
        }
    }
    Ok(())
}

fn count_text_events(text: &str) -> usize {
    let mut events = 0usize;
    let mut in_plain = false;
    for ch in text.chars() {
        if matches!(ch, '&' | '<' | '>' | '\r') {
            in_plain = false;
            events += 1;
        } else if !in_plain {
            in_plain = true;
            events += 1;
        }
    }
    events
}

/// Strict UTF-8 XML 1.0 emitter with `<?xml version="1.0" encoding="utf-8"?>`
/// declaration, deterministic indentation, lossless escaping, and reader-matching
/// event/depth/attribute/text/part-size bounds.
pub struct XmlWriter {
    buf: String,
    indent: usize,
    events: usize,
    max_events: usize,
    max_text: usize,
    max_part_bytes: usize,
}

impl Default for XmlWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl XmlWriter {
    pub fn new() -> Self {
        Self::with_limits(MAX_XML_EVENTS, MAX_XML_VALUE_BYTES, MAX_PART_BYTES)
    }

    pub fn with_limits(max_events: usize, max_text: usize, max_part_bytes: usize) -> Self {
        Self {
            buf: String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n"),
            indent: 0,
            // Reserve 3 events for `Event::Decl`, its trailing `\n` `Event::Text`,
            // and the final `Event::Eof` read by `parse_xml_with_text_limit`.
            events: 3,
            max_events,
            max_text: max_text.min(MAX_PART_BYTES),
            max_part_bytes: max_part_bytes.min(MAX_PART_BYTES),
        }
    }

    /// Number of `quick_xml` reader events budgeted for the document so far
    /// (including matching close tags for currently open elements and EOF).
    pub fn events(&self) -> usize {
        self.events
    }

    fn check_event_budget(&mut self, add: usize) -> Result<()> {
        let next = self.events.saturating_add(add);
        if next > self.max_events {
            return Err(format!(
                "SLX: XML part exceeds {} event limit",
                self.max_events
            ));
        }
        self.events = next;
        Ok(())
    }

    fn check_part_size(&self) -> Result<()> {
        if self.buf.len() > self.max_part_bytes {
            return Err(format!(
                "SLX: XML part exceeds {} byte limit",
                self.max_part_bytes
            ));
        }
        Ok(())
    }

    fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.buf.push_str("  ");
        }
    }

    fn write_attrs(&mut self, attrs: &[(&str, &str)]) -> Result<()> {
        if attrs.len() > MAX_XML_ATTRS {
            return Err("SLX: XML attribute limit".into());
        }
        for &(k, v) in attrs {
            if k.len() > 128 || v.len() > self.max_text {
                return Err("SLX: oversized XML attribute".into());
            }
            self.buf.push(' ');
            self.buf.push_str(k);
            self.buf.push_str("=\"");
            push_escaped_attr(&mut self.buf, v)?;
            self.buf.push('"');
        }
        Ok(())
    }

    pub fn open_tag(&mut self, name: &str, attrs: &[(&str, &str)]) -> Result<()> {
        if self.indent >= MAX_XML_DEPTH {
            return Err("SLX: XML depth limit".into());
        }
        // Start + trailing '\n' Text + matching close_tag End + its trailing '\n' Text.
        self.check_event_budget(4)?;
        self.write_indent();
        self.buf.push('<');
        self.buf.push_str(name);
        self.write_attrs(attrs)?;
        self.buf.push_str(">\n");
        self.indent += 1;
        self.check_part_size()
    }

    pub fn close_tag(&mut self, name: &str) {
        self.indent = self.indent.saturating_sub(1);
        self.write_indent();
        self.buf.push_str("</");
        self.buf.push_str(name);
        self.buf.push_str(">\n");
    }

    pub fn empty_tag(&mut self, name: &str, attrs: &[(&str, &str)]) -> Result<()> {
        if self.indent >= MAX_XML_DEPTH {
            return Err("SLX: XML depth limit".into());
        }
        // Empty + trailing '\n' Text.
        self.check_event_budget(2)?;
        self.write_indent();
        self.buf.push('<');
        self.buf.push_str(name);
        self.write_attrs(attrs)?;
        self.buf.push_str("/>\n");
        self.check_part_size()
    }

    pub fn text_tag(&mut self, name: &str, attrs: &[(&str, &str)], text: &str) -> Result<()> {
        if self.indent >= MAX_XML_DEPTH {
            return Err("SLX: XML depth limit".into());
        }
        if text.len() > self.max_text {
            return Err(format!(
                "SLX: parameter text exceeds {} bytes",
                self.max_text
            ));
        }
        // Start + text/ref events + End + trailing '\n' Text.
        self.check_event_budget(3usize.saturating_add(count_text_events(text)))?;
        self.write_indent();
        self.buf.push('<');
        self.buf.push_str(name);
        self.write_attrs(attrs)?;
        self.buf.push('>');
        push_escaped_text(&mut self.buf, text)?;
        self.buf.push_str("</");
        self.buf.push_str(name);
        self.buf.push_str(">\n");
        self.check_part_size()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_name_validation_enforces_opc_rules() {
        assert!(part_name("[Content_Types].xml").is_ok());
        assert!(part_name("_rels/.rels").is_ok());
        assert!(part_name("simulink/blockdiagram.xml").is_ok());
        assert!(part_name("").is_err());
        assert!(part_name("/simulink/blockdiagram.xml").is_err());
        assert!(part_name("simulink//blockdiagram.xml").is_err());
        assert!(part_name("simulink/../evil.xml").is_err());
        assert!(part_name("simulink/./a.xml").is_err());
        assert!(part_name("simulink\\a.xml").is_err());
        assert!(part_name("simulink/a%20b.xml").is_err());
        assert!(part_name("simulink/a:b.xml").is_err());
        assert!(part_name("simulink/\u{00e9}.xml").is_err());
        assert!(part_name(&"a".repeat(257)).is_err());
    }

    #[test]
    fn opc_zip_and_xml_roundtrip_and_bounds() {
        let mut w = XmlWriter::new();
        w.open_tag("Root", &[("Name", "a/b \"c\" <d> & e\nf")])
            .unwrap();
        w.text_tag(
            "P",
            &[("Name", "Script")],
            "function y = f(u)\nif u < 1 && u > 0\n  y = u;\nend\n",
        )
        .unwrap();
        w.empty_tag("Empty", &[]).unwrap();
        w.close_tag("Root");
        let xml_bytes = w.into_bytes();

        let zip_bytes = write_opc_zip(&[
            ("[Content_Types].xml", b"<Types/>"),
            ("simulink/test.xml", &xml_bytes),
        ])
        .unwrap();
        // Writing the exact same parts twice produces identical bytes (deterministic).
        let zip_bytes2 = write_opc_zip(&[
            ("[Content_Types].xml", b"<Types/>"),
            ("simulink/test.xml", &xml_bytes),
        ])
        .unwrap();
        assert_eq!(zip_bytes, zip_bytes2);

        let cancel = AtomicBool::new(false);
        let mut pkg = Package::new(&zip_bytes, &cancel).unwrap();
        assert_eq!(
            pkg.part_names(),
            &["[Content_Types].xml", "simulink/test.xml"]
        );
        assert!(pkg.has_part("simulink/test.xml"));
        let part = pkg.part("simulink/test.xml").unwrap();
        let tree = parse_xml(&part, &cancel).unwrap();
        assert_eq!(tree.name, "Root");
        assert_eq!(tree.attr("Name"), Some("a/b \"c\" <d> & e\nf"));
        let props = tree.properties().unwrap();
        assert_eq!(
            props.get("Script").map(String::as_str),
            Some("function y = f(u)\nif u < 1 && u > 0\n  y = u;\nend\n")
        );

        // Duplicate part names (case-insensitive) are refused.
        assert!(write_opc_zip(&[("a.xml", b"<A/>"), ("A.xml", b"<A/>")]).is_err());
        // DTD / CDATA are refused by parse_xml.
        assert!(parse_xml(b"<!DOCTYPE x><x/>", &cancel).is_err());
        assert!(parse_xml(b"<x><![CDATA[hi]]></x>", &cancel).is_err());
        // Cancellation stops parsing.
        let cancelled = AtomicBool::new(true);
        assert!(parse_xml(&part, &cancelled).is_err());
    }

    #[test]
    fn xml_writer_event_count_matches_reader_and_enforces_limit() {
        let count_reader_events = |bytes: &[u8]| -> usize {
            let mut r = Reader::from_reader(bytes);
            let mut n = 0usize;
            loop {
                n += 1;
                if matches!(r.read_event().unwrap(), Event::Eof) {
                    break;
                }
            }
            n
        };

        let mut w = XmlWriter::new();
        w.open_tag("Root", &[("Name", "a&b")]).unwrap();
        w.open_tag("EmptyNested", &[]).unwrap();
        w.close_tag("EmptyNested");
        w.empty_tag("Leaf", &[]).unwrap();
        for sample in [
            "",
            "plain",
            "&",
            "&&&&",
            "&<>\r",
            "a&b<c>d\re\nf",
            "&lead_and_trail&",
        ] {
            w.text_tag("P", &[("Name", "v")], sample).unwrap();
        }
        w.close_tag("Root");
        let predicted = w.events();
        let bytes = w.into_bytes();
        assert_eq!(predicted, count_reader_events(&bytes));

        // Exceeding a custom event limit fails immediately before completing.
        let mut small = XmlWriter::with_limits(20, MAX_XML_VALUE_BYTES, MAX_PART_BYTES);
        small.open_tag("Root", &[]).unwrap();
        let err = small
            .text_tag("P", &[("Name", "x")], "&&&&&&&&&&&&&&&&")
            .unwrap_err();
        assert!(err.contains("event limit"), "{err}");
    }
}
