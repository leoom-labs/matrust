//! dicomuid, dicomdisp and dicomfind. dicomdisp walks the Part 10 bytes itself
//! (PS3.5 7.1 element headers, 7.5 items and delimiters, A.4 encapsulation) so it
//! can print byte offsets; values are read only up to a small display window.
use super::custom_dict::Dictionary;
use crate::{Array, Result, StructArray};
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

const ITEM: u32 = 0xFFFE_E000;
const ITEM_END: u32 = 0xFFFE_E00D;
const SEQUENCE_END: u32 = 0xFFFE_E0DD;
const UNDEFINED: u32 = u32::MAX;
const MAX_DEPTH: usize = 32;
const MAX_LINES: usize = 200_000;
/// Bytes read per value for its display text (text keeps 64 characters).
const DISPLAY_BYTES: u32 = 65_536;
const TEXT_VRS: &[&[u8; 2]] = &[
    b"AE", b"AS", b"CS", b"DA", b"DS", b"DT", b"IS", b"LO", b"LT", b"PN", b"SH", b"ST", b"TM",
    b"UC", b"UI", b"UR", b"UT",
];
const LONG_VRS: &[&[u8; 2]] = &[
    b"OB", b"OD", b"OF", b"OL", b"OV", b"OW", b"SQ", b"UC", b"UN", b"UR", b"UT", b"SV", b"UV",
];
const SHORT_VRS: &[&[u8; 2]] = &[
    b"AE", b"AS", b"AT", b"CS", b"DA", b"DS", b"DT", b"FL", b"FD", b"IS", b"LO", b"LT", b"PN",
    b"SH", b"SL", b"SS", b"ST", b"TM", b"UI", b"UL", b"US",
];

/// PS3.5 9.2 / ISO/IEC 9834-8: "2.25." + a random UUID as one decimal integer.
/// At most 44 characters, digits and dots, no leading zero in a component.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn dicomuid() -> String {
    loop {
        let value = uuid::Uuid::new_v4().as_u128();
        if value != 0 {
            return format!("2.25.{value}");
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn dicomuid() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("2.25.{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

#[derive(Clone, Copy)]
struct Syntax {
    implicit: bool,
    little: bool,
}

struct Walker<'a, R> {
    reader: R,
    size: u64,
    dictionary: &'a Dictionary,
    heuristic: bool,
    cancel: &'a AtomicBool,
    lines: Vec<String>,
}

struct Header {
    tag: u32,
    vr: Option<[u8; 2]>,
    length: u32,
    header: u64,
}

fn line(
    location: u64,
    level: usize,
    tag: u32,
    vr: &str,
    length: u32,
    name: &str,
    data: &str,
) -> String {
    let size = if length == UNDEFINED {
        "undefined".to_owned()
    } else {
        format!("{length} bytes")
    };
    let text = format!(
        "{location:07} {level:<5} ({:04X},{:04X}) {vr:<3} {size:>15} - {name:<40} {data}",
        tag >> 16,
        tag & 0xFFFF
    );
    text.trim_end().to_owned()
}

fn valid_vr(vr: [u8; 2]) -> bool {
    LONG_VRS.contains(&&vr) || SHORT_VRS.contains(&&vr)
}

/// Debug text of an f64: shortest round trip, `1e100`, `Inf`, `NaN`.
fn float_text(value: f64) -> String {
    if value.is_nan() {
        "NaN".into()
    } else if value.is_infinite() {
        let text = if value > 0. { "Inf" } else { "-Inf" };
        text.into()
    } else {
        format!("{value:?}")
    }
}

fn data_text(vr: [u8; 2], bytes: &[u8], full_length: u32, little: bool) -> String {
    if full_length == 0 {
        return "[]".into();
    }
    if TEXT_VRS.contains(&&vr) {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end_matches([' ', '\0']);
        let count = text.chars().count();
        return if count > 64 {
            format!("[{}...]", text.chars().take(61).collect::<String>())
        } else {
            format!("[{text}]")
        };
    }
    let width = match &vr {
        b"US" | b"SS" => 2,
        b"UL" | b"SL" | b"FL" | b"AT" => 4,
        b"FD" | b"UV" | b"SV" => 8,
        _ => return "*Binary*".into(),
    };
    let u16_at = |b: &[u8]| {
        let a = [b[0], b[1]];
        if little {
            u16::from_le_bytes(a)
        } else {
            u16::from_be_bytes(a)
        }
    };
    let u32_at = |b: &[u8]| {
        let a = [b[0], b[1], b[2], b[3]];
        if little {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        }
    };
    let u64_at = |b: &[u8]| {
        let a: [u8; 8] = b[..8].try_into().expect("8 bytes");
        if little {
            u64::from_le_bytes(a)
        } else {
            u64::from_be_bytes(a)
        }
    };
    let count = full_length as usize / width;
    let parts: Vec<String> = bytes
        .chunks_exact(width)
        .take(8)
        .map(|b| match &vr {
            b"US" => u16_at(b).to_string(),
            b"SS" => (u16_at(b) as i16).to_string(),
            b"UL" => u32_at(b).to_string(),
            b"SL" => (u32_at(b) as i32).to_string(),
            b"FL" => float_text(f64::from(f32::from_bits(u32_at(b)))),
            b"AT" => ((u32::from(u16_at(&b[..2])) << 16) | u32::from(u16_at(&b[2..]))).to_string(),
            b"FD" => float_text(f64::from_bits(u64_at(b))),
            b"UV" => u64_at(b).to_string(),
            _ => (u64_at(b) as i64).to_string(),
        })
        .collect();
    let more = if count > 8 { " ..." } else { "" };
    format!("[{}{more}]", parts.join(" "))
}

fn name_for(dictionary: &Dictionary, tag: u32) -> String {
    match tag {
        ITEM => return "Item".into(),
        ITEM_END => return "ItemDelimitationItem".into(),
        SEQUENCE_END => return "SequenceDelimitationItem".into(),
        _ => {}
    }
    let (group, element) = (tag >> 16, tag & 0xFFFF);
    if group & 1 == 1 {
        return format!("Private_{group:04X}_{element:04X}");
    }
    dictionary
        .lookup(tag)
        .map(|d| d.field_name(tag))
        .unwrap_or_else(|| format!("Unknown_{group:04X}_{element:04X}"))
}

impl<R: Read + Seek> Walker<'_, R> {
    fn bytes<const N: usize>(&mut self, at: u64) -> Result<[u8; N]> {
        if at.checked_add(N as u64).is_none_or(|end| end > self.size) {
            return Err("dicomdisp: truncated DICOM element".into());
        }
        self.reader
            .seek(SeekFrom::Start(at))
            .map_err(|_| "dicomdisp: unable to read the file")?;
        let mut buffer = [0; N];
        self.reader
            .read_exact(&mut buffer)
            .map_err(|_| "dicomdisp: truncated DICOM element")?;
        Ok(buffer)
    }
    fn value(&mut self, at: u64, length: u32) -> Result<Vec<u8>> {
        let take = length.min(DISPLAY_BYTES) as u64;
        if at
            .checked_add(u64::from(length))
            .is_none_or(|end| end > self.size)
        {
            return Err("dicomdisp: element value runs past the end of the file".into());
        }
        self.reader
            .seek(SeekFrom::Start(at))
            .map_err(|_| "dicomdisp: unable to read the file")?;
        let mut buffer = vec![0; take as usize];
        self.reader
            .read_exact(&mut buffer)
            .map_err(|_| "dicomdisp: truncated DICOM value")?;
        Ok(buffer)
    }
    fn push(&mut self, text: String) -> Result<()> {
        if self.lines.len() >= MAX_LINES {
            return Err(format!("dicomdisp: more than {MAX_LINES} lines"));
        }
        if self.lines.len().is_multiple_of(1024) {
            crate::dsp::check_cancel(self.cancel)?;
        }
        self.lines.push(text);
        Ok(())
    }
    fn header(&mut self, at: u64, syntax: Syntax) -> Result<Header> {
        let b: [u8; 8] = self.bytes(at)?;
        let u16_at = |i: usize| {
            let a = [b[i], b[i + 1]];
            if syntax.little {
                u16::from_le_bytes(a)
            } else {
                u16::from_be_bytes(a)
            }
        };
        let u32_at = |i: usize| {
            let a = [b[i], b[i + 1], b[i + 2], b[i + 3]];
            if syntax.little {
                u32::from_le_bytes(a)
            } else {
                u32::from_be_bytes(a)
            }
        };
        let tag = (u32::from(u16_at(0)) << 16) | u32::from(u16_at(2));
        if tag >> 16 == 0xFFFE || syntax.implicit {
            return Ok(Header {
                tag,
                vr: None,
                length: u32_at(4),
                header: 8,
            });
        }
        let vr = [b[4], b[5]];
        if !valid_vr(vr) {
            if !self.heuristic {
                return Err(format!(
                    "dicomdisp: invalid VR at byte {at}; set UseVRHeuristic to true to read it as implicit VR"
                ));
            }
            // UseVRHeuristic: an explicit-VR file whose element carries no VR is read as implicit.
            return Ok(Header {
                tag,
                vr: None,
                length: u32_at(4),
                header: 8,
            });
        }
        if LONG_VRS.contains(&&vr) {
            let extra: [u8; 4] = self.bytes(at + 8)?;
            let length = if syntax.little {
                u32::from_le_bytes(extra)
            } else {
                u32::from_be_bytes(extra)
            };
            return Ok(Header {
                tag,
                vr: Some(vr),
                length,
                header: 12,
            });
        }
        Ok(Header {
            tag,
            vr: Some(vr),
            length: u32::from(u16_at(6)),
            header: 8,
        })
    }
    fn implicit_vr(&self, tag: u32, representation: u16) -> [u8; 2] {
        if tag >> 16 & 1 == 1 && (0x10..=0xFF).contains(&(tag & 0xFFFF)) {
            return *b"LO";
        }
        self.dictionary
            .lookup(tag)
            .map_or(*b"UN", |d| d.implicit_vr(tag, representation))
    }

    /// Elements from `at` to `end` (or to an item delimiter when `end` is None).
    /// Returns the offset after the last element (after the delimiter, if any).
    fn dataset(
        &mut self,
        mut at: u64,
        end: Option<u64>,
        level: usize,
        syntax: Syntax,
        mut representation: u16,
        stop_group: Option<u16>,
    ) -> Result<u64> {
        if level > MAX_DEPTH {
            return Err(format!(
                "dicomdisp: sequences nested deeper than {MAX_DEPTH} levels"
            ));
        }
        loop {
            let limit = end.unwrap_or(self.size);
            if at >= limit {
                if end.is_some_and(|e| at > e) {
                    return Err("dicomdisp: element runs past the end of its item".into());
                }
                if end.is_none() && level > 0 {
                    return Err("dicomdisp: missing item delimiter".into());
                }
                return Ok(at);
            }
            if let Some(group) = stop_group {
                let b: [u8; 2] = self.bytes(at)?;
                let found = if syntax.little {
                    u16::from_le_bytes(b)
                } else {
                    u16::from_be_bytes(b)
                };
                if found != group {
                    return Ok(at);
                }
            }
            let h = self.header(at, syntax)?;
            if h.tag == ITEM_END {
                if end.is_some() || level == 0 {
                    return Err(format!("dicomdisp: unexpected item delimiter at byte {at}"));
                }
                self.push(line(
                    at,
                    level,
                    h.tag,
                    "",
                    h.length,
                    "ItemDelimitationItem",
                    "",
                ))?;
                return Ok(at + 8);
            }
            if h.tag >> 16 == 0xFFFE {
                return Err(format!("dicomdisp: unexpected item tag at byte {at}"));
            }
            let vr =
                h.vr.unwrap_or_else(|| self.implicit_vr(h.tag, representation));
            let name = name_for(self.dictionary, h.tag);
            let vr_text = String::from_utf8_lossy(&vr).into_owned();
            let value_at = at + h.header;
            let sequence = vr == *b"SQ" || (vr == *b"UN" && h.length == UNDEFINED);
            if sequence {
                self.push(line(at, level, h.tag, &vr_text, h.length, &name, ""))?;
                // PS3.5 6.2.2: undefined-length UN content is implicit VR little endian.
                let inner = if vr == *b"UN" {
                    Syntax {
                        implicit: true,
                        little: true,
                    }
                } else {
                    syntax
                };
                at = self.sequence(value_at, h.length, level, inner, representation)?;
                continue;
            }
            if h.length == UNDEFINED {
                if h.tag == 0x7FE0_0010 {
                    self.push(line(
                        at, level, h.tag, &vr_text, h.length, &name, "*Binary*",
                    ))?;
                    at = self.fragments(value_at, level, syntax)?;
                    continue;
                }
                return Err(format!(
                    "dicomdisp: undefined length for non-sequence at byte {at}"
                ));
            }
            let bytes = self.value(value_at, h.length)?;
            if h.tag == 0x0028_0103 && bytes.len() == 2 {
                let b = [bytes[0], bytes[1]];
                representation = if syntax.little {
                    u16::from_le_bytes(b)
                } else {
                    u16::from_be_bytes(b)
                };
            }
            let data = data_text(vr, &bytes, h.length, syntax.little);
            self.push(line(at, level, h.tag, &vr_text, h.length, &name, &data))?;
            at = value_at + u64::from(h.length);
        }
    }

    fn sequence(
        &mut self,
        start: u64,
        length: u32,
        level: usize,
        syntax: Syntax,
        representation: u16,
    ) -> Result<u64> {
        let end = (length != UNDEFINED).then(|| start + u64::from(length));
        if end.is_some_and(|e| e > self.size) {
            return Err("dicomdisp: sequence runs past the end of the file".into());
        }
        let mut at = start;
        loop {
            if let Some(end) = end {
                if at == end {
                    return Ok(at);
                }
                if at > end {
                    return Err("dicomdisp: item runs past the end of its sequence".into());
                }
            }
            let h = self.header(
                at,
                Syntax {
                    implicit: true,
                    ..syntax
                },
            )?;
            if h.tag == SEQUENCE_END && end.is_none() {
                self.push(line(
                    at,
                    level,
                    h.tag,
                    "",
                    h.length,
                    "SequenceDelimitationItem",
                    "",
                ))?;
                return Ok(at + 8);
            }
            if h.tag != ITEM {
                return Err(format!("dicomdisp: expected a sequence item at byte {at}"));
            }
            self.push(line(at, level + 1, h.tag, "", h.length, "Item", ""))?;
            if h.length == UNDEFINED {
                at = self.dataset(at + 8, None, level + 1, syntax, representation, None)?;
            } else {
                let item_end = at + 8 + u64::from(h.length);
                if item_end > self.size {
                    return Err("dicomdisp: item runs past the end of the file".into());
                }
                at = self.dataset(
                    at + 8,
                    Some(item_end),
                    level + 1,
                    syntax,
                    representation,
                    None,
                )?;
            }
        }
    }

    /// PS3.5 A.4: Basic Offset Table and fragment items up to the sequence delimiter.
    fn fragments(&mut self, mut at: u64, level: usize, syntax: Syntax) -> Result<u64> {
        loop {
            let h = self.header(
                at,
                Syntax {
                    implicit: true,
                    ..syntax
                },
            )?;
            match h.tag {
                SEQUENCE_END => {
                    self.push(line(
                        at,
                        level,
                        h.tag,
                        "",
                        h.length,
                        "SequenceDelimitationItem",
                        "",
                    ))?;
                    return Ok(at + 8);
                }
                ITEM if h.length != UNDEFINED => {
                    self.push(line(at, level + 1, h.tag, "", h.length, "Item", "*Binary*"))?;
                    at = at
                        .checked_add(8 + u64::from(h.length))
                        .filter(|e| *e <= self.size)
                        .ok_or("dicomdisp: fragment runs past the end of the file")?;
                }
                _ => {
                    return Err(format!(
                        "dicomdisp: invalid encapsulated pixel item at byte {at}"
                    ));
                }
            }
        }
    }
}

fn syntax_name(uid: &str) -> Option<(Syntax, &'static str)> {
    let explicit_le = Syntax {
        implicit: false,
        little: true,
    };
    Some(match uid {
        "1.2.840.10008.1.2" => (
            Syntax {
                implicit: true,
                little: true,
            },
            "Implicit VR Little Endian",
        ),
        "1.2.840.10008.1.2.1" => (explicit_le, "Explicit VR Little Endian"),
        "1.2.840.10008.1.2.2" => (
            Syntax {
                implicit: false,
                little: false,
            },
            "Explicit VR Big Endian",
        ),
        "1.2.840.10008.1.2.1.99" => return None,
        "1.2.840.10008.1.2.5" => (explicit_le, "RLE Lossless"),
        "1.2.840.10008.1.2.4.50" => (explicit_le, "JPEG Baseline"),
        "1.2.840.10008.1.2.4.57" => (explicit_le, "JPEG Lossless"),
        "1.2.840.10008.1.2.4.70" => (explicit_le, "JPEG Lossless, First-Order Prediction"),
        "1.2.840.10008.1.2.4.90" => (explicit_le, "JPEG 2000 Lossless"),
        "1.2.840.10008.1.2.4.91" => (explicit_le, "JPEG 2000"),
        _ => (explicit_le, "encapsulated, explicit VR little endian"),
    })
}

/// Lines dicomdisp prints: a short header, then one row per element, item and
/// delimiter with location (byte offset of the tag), level, tag, VR, size,
/// name and value text.
pub(crate) fn dicomdisp(
    path: &Path,
    shown_name: &str,
    file_limit: u64,
    dictionary: &Dictionary,
    heuristic: bool,
    cancel: &AtomicBool,
) -> Result<Vec<String>> {
    let file = File::open(path).map_err(|e| format!("dicomdisp: {e}"))?;
    let stat = file.metadata().map_err(|e| e.to_string())?;
    if !stat.is_file() {
        return Err("dicomdisp: input must be a regular file".into());
    }
    if stat.len() > file_limit {
        return Err(format!("File exceeds the {file_limit}-byte limit"));
    }
    let mut walker = Walker {
        reader: BufReader::new(file),
        size: stat.len(),
        dictionary,
        heuristic,
        cancel,
        lines: Vec::new(),
    };
    let prefix: [u8; 4] = walker
        .bytes(128)
        .map_err(|_| "dicomdisp: not a DICOM Part 10 file (no DICM prefix at byte 128)")?;
    if &prefix != b"DICM" {
        return Err("dicomdisp: not a DICOM Part 10 file (no DICM prefix at byte 128)".into());
    }
    let meta = Syntax {
        implicit: false,
        little: true,
    };
    let dataset_start = walker.dataset(132, None, 0, meta, 0, Some(0x0002))?;
    // Transfer syntax from the meta rows already read (value text in brackets).
    let uid = walker
        .lines
        .iter()
        .find(|l| l.contains("(0002,0010)"))
        .and_then(|l| {
            l.rsplit_once('[')
                .map(|(_, v)| v.trim_end_matches(']').to_owned())
        })
        .ok_or("dicomdisp: file meta information has no TransferSyntaxUID")?;
    let (syntax, label) = syntax_name(&uid).ok_or(
        "dicomdisp: deflated explicit VR little endian (1.2.840.10008.1.2.1.99) is not supported yet",
    )?;
    walker.dataset(dataset_start, None, 0, syntax, 0, None)?;
    let rows = std::mem::take(&mut walker.lines);
    let header = format!(
        "{:<7} {:<5} {:<11} {:<3} {:>15}   {:<40} {}",
        "Location", "Level", "Tag", "VR", "Size", "Name", "Data"
    );
    let mut lines = vec![
        format!("File: {shown_name} ({} bytes)", stat.len()),
        "File begins with group 0002 metadata at byte 132.".to_owned(),
        format!("Transfer syntax: {uid} ({label})."),
        format!(
            "DICOM information object: {} bytes long.",
            stat.len() - dataset_start
        ),
        String::new(),
        header.trim_end().to_owned(),
        "-".repeat(100),
    ];
    lines.extend(rows);
    Ok(lines)
}

/// Every field named `name` at any depth of a scalar dicominfo-style struct, in
/// field order, depth first. Locations join field names with '.'.
pub(crate) fn dicomfind(
    info: &StructArray,
    name: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<String>, Vec<Arc<Array>>)> {
    fn walk(
        s: &StructArray,
        prefix: &str,
        name: &str,
        depth: usize,
        cancel: &AtomicBool,
        found: &mut (Vec<String>, Vec<Arc<Array>>),
    ) -> Result<()> {
        crate::dsp::check_cancel(cancel)?;
        if depth > MAX_DEPTH * 2 {
            return Err("dicomfind: metadata nested too deeply".into());
        }
        if s.len() != 1 {
            return Ok(());
        }
        for (index, field) in s.field_names().iter().enumerate() {
            let value = s.get(index, 0)?;
            let location = format!("{prefix}{field}");
            if field == name {
                if found.0.len() >= 65_536 {
                    return Err("dicomfind: more than 65536 matches".into());
                }
                found.0.push(location.clone());
                found.1.push(value.clone());
            }
            if let Array::Struct(inner) = value.as_ref() {
                walk(
                    inner,
                    &format!("{location}."),
                    name,
                    depth + 1,
                    cancel,
                    found,
                )?;
            }
        }
        Ok(())
    }
    if info.len() != 1 {
        return Err("dicomfind: metadata must be a scalar struct returned by dicominfo".into());
    }
    let mut found = (Vec::new(), Vec::new());
    walk(info, "", name, 0, cancel, &mut found)?;
    Ok(found)
}
