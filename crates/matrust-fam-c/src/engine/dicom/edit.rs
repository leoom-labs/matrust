//! Bounded updates to the nested scalar structs produced by dicominfo.
use super::super::{Engine, Value};
use crate::{Array, Result, StructArray};
use std::sync::atomic::AtomicBool;

/// Every field `name` at any depth (doc: "updates all instances"); also
/// reports whether one existed.
fn update_named(
    s: &StructArray,
    name: &str,
    value: &Array,
    cancel: &AtomicBool,
) -> Result<(StructArray, bool)> {
    crate::dsp::check_cancel(cancel)?;
    if s.len() != 1 {
        return Err("dicomupdate: metadata must contain scalar structures".into());
    }
    let mut result = s.clone();
    let mut found = false;
    for (i, field) in s.field_names().iter().enumerate() {
        let old = s.get(i, 0)?;
        if field == name {
            result = result.with_field(field, value.clone(), cancel)?;
            found = true;
        } else if let Array::Struct(child) = old.as_ref() {
            let (child, hit) = update_named(child, name, value, cancel)?;
            if hit {
                result = result.with_field(field, Array::Struct(child), cancel)?;
                found = true;
            }
        }
    }
    Ok((result, found))
}

/// A field name the active or factory dictionary defines (absent attributes
/// may be added, as pydicom's `ds.Keyword = value` adds them).
fn dictionary_name(engine: &Engine, name: &str) -> bool {
    engine
        .ext_ref::<super::custom_dict::Dictionary>()
        .tag_by_name(name)
        .is_some()
        || super::custom_dict::Dictionary::Factory
            .tag_by_name(name)
            .is_some()
}

fn update_path(
    engine: &Engine,
    s: &StructArray,
    path: &[&str],
    value: &Array,
) -> Result<StructArray> {
    let cancel = &engine.cancel;
    crate::dsp::check_cancel(cancel)?;
    if s.len() != 1 || path.is_empty() || path.iter().any(|s| s.is_empty()) {
        return Err("dicomupdate: invalid Location".into());
    }
    let Some(index) = s.field_index(path[0]) else {
        // The last component may name a new attribute of an existing item.
        if path.len() == 1
            && crate::struct_array::valid_field_name(path[0])
            && dictionary_name(engine, path[0])
        {
            return s.with_field(path[0], value.clone(), cancel);
        }
        return Err(format!(
            "dicomupdate: Location does not exist ('{}' is not a field)",
            path[0]
        ));
    };
    if path.len() == 1 {
        return s.with_field(path[0], value.clone(), cancel);
    }
    let Array::Struct(child) = s.get(index, 0)?.as_ref() else {
        return Err("dicomupdate: Location traverses a non-struct value".into());
    };
    s.with_field(
        path[0],
        Array::Struct(update_path(engine, child, &path[1..], value)?),
        cancel,
    )
}

pub(in crate::engine) fn update(engine: &Engine, args: &[Value]) -> Result<Value> {
    if args.len() != 2 && args.len() != 3 {
        return Err(
            "dicomupdate: expected info and attributeInfo, or info, attribute and value".into(),
        );
    }
    let Value::Container(Array::Struct(info)) = &args[0] else {
        return Err("dicomupdate: info must be a scalar struct".into());
    };
    if info.len() != 1 {
        return Err("dicomupdate: info must be a scalar struct".into());
    }
    let result = if args.len() == 3 {
        let name = super::super::files_more::fl2_dicom_text(
            engine,
            &args[1],
            "dicomupdate",
            "attribute",
            63,
        )?;
        if !crate::struct_array::valid_field_name(&name) {
            return Err("dicomupdate: attribute must be a field name".into());
        }
        let value = args[2].clone().array(&engine.cancel)?;
        let (result, found) = update_named(info, &name, &value, &engine.cancel)?;
        if found {
            result
        } else if dictionary_name(engine, &name) {
            // Absent everywhere: added at the top level (pydicom semantics).
            result.with_field(&name, value, &engine.cancel)?
        } else {
            return Err(format!(
                "dicomupdate: '{name}' is not in info and is not a DICOM attribute name"
            ));
        }
    } else {
        let Value::Container(Array::Table(table)) = &args[1] else {
            return Err(
                "dicomupdate: attributeInfo must be a table with Location and Value cell columns"
                    .into(),
            );
        };
        let location = table
            .names()
            .iter()
            .position(|s| s == "Location")
            .ok_or("dicomupdate: table must contain Location and Value columns")?;
        let value = table
            .names()
            .iter()
            .position(|s| s == "Value")
            .ok_or("dicomupdate: table must contain Location and Value columns")?;
        let Array::Cell(values) = table.column(value) else {
            return Err("dicomupdate: Location and Value must be cell columns".into());
        };
        if values.cols() != 1 {
            return Err("dicomupdate: Location and Value must be cell columns".into());
        }
        // Location: a cell column of text (dicomfind) or a string column.
        let location_at = |row: usize| -> Result<Value> {
            match table.column(location) {
                Array::Cell(c) if c.cols() == 1 => {
                    Ok(Value::Container((**c.get_linear(row)?).clone()))
                }
                Array::Str(c) if c.cols() == 1 => Ok(c.data()[row]
                    .as_ref()
                    .map(|s| Value::QuotedString(s.to_string()))
                    .ok_or("dicomupdate: Location must not be missing")?),
                _ => Err("dicomupdate: Location must be a cell or string column".into()),
            }
        };
        // Rows apply in order; a later row for the same Location wins.
        let mut result = info.clone();
        for row in 0..table.height() {
            let path = super::super::files_more::fl2_dicom_text(
                engine,
                &location_at(row)?,
                "dicomupdate",
                "Location",
                4096,
            )?;
            let parts: Vec<_> = path.split('.').collect();
            if parts.len() > 64 {
                return Err("dicomupdate: Location exceeds nesting limit".into());
            }
            result = update_path(engine, &result, &parts, values.get_linear(row)?.as_ref())?;
        }
        result
    };
    Ok(Value::Container(Array::Struct(result)))
}
/// Pixel-preserving Part 10 anonymisation. This module rewrites metadata and
/// streams checked pixel ranges; no pixel decoder or image encoder is involved.
#[cfg(not(target_arch = "wasm32"))]
mod anonymizer {
    use super::super::{
        anon_table::{self, Action},
        custom_dict::Dictionary,
        deflated,
        parser::{
            self, Backing, Dataset, Element, ElementValue, PixelLocation, TransferSyntax,
            ValueRange,
        },
        writer,
    };
    use super::*;
    use crate::engine::Execution;
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs::File,
        io::{Read, Seek, SeekFrom, Write},
        path::Path,
    };

    type Attribute = (u32, [u8; 2], Vec<u8>);
    const CAP: u64 = 256 * 1024 * 1024;
    const CHUNK: usize = 32 * 1024;
    const IMPLEMENTATION: &str = "2.25.96426248368486820571789363904423688279";

    fn text(engine: &Engine, value: &Value, name: &str, cap: usize) -> Result<String> {
        crate::engine::files_more::fl2_dicom_text(engine, value, "dicomanon", name, cap)
    }
    fn logical(value: &Value, name: &str) -> Result<bool> {
        match value {
            Value::Logical(a) if a.len() == 1 => Ok(a.data()[0] != 0),
            Value::Matrix(a) if a.len() == 1 && matches!(a.data()[0], 0. | 1.) => {
                Ok(a.data()[0] == 1.)
            }
            _ => Err(format!("dicomanon: {name} must be a logical scalar")),
        }
    }
    fn tag(dictionary: &Dictionary, name: &str) -> Result<u32> {
        dictionary
            .tag_by_name(name)
            .or_else(|| Dictionary::Factory.tag_by_name(name))
            .or_else(|| {
                name.strip_prefix("Private_").and_then(|v| {
                    let (g, e) = v.split_once('_')?;
                    if g.len() != 4 || e.len() != 4 {
                        return None;
                    }
                    Some(
                        (u32::from_str_radix(g, 16).ok()? << 16)
                            | u32::from_str_radix(e, 16).ok()?,
                    )
                })
            })
            .ok_or_else(|| format!("dicomanon: unknown DICOM attribute '{name}'"))
    }
    fn keep_tags(engine: &Engine, value: &Value, dictionary: &Dictionary) -> Result<BTreeSet<u32>> {
        let mut names = Vec::new();
        match value {
            Value::QuotedString(name) if name.len() <= 63 => names.push(name.clone()),
            Value::Container(Array::Str(a)) if a.rows() <= 1 || a.cols() <= 1 => {
                if a.len() > crate::struct_array::MAX_FIELDS
                    || a.data().iter().flatten().any(|name| name.len() > 63)
                {
                    return Err("dicomanon: keep exceeds the field count/name limit".into());
                }
                for name in a.data() {
                    names.push(
                        name.as_deref()
                            .ok_or("dicomanon: keep must not contain missing strings")?
                            .to_owned(),
                    );
                }
            }
            Value::Container(Array::Cell(a)) if a.rows() <= 1 || a.cols() <= 1 => {
                if a.len() > crate::struct_array::MAX_FIELDS {
                    return Err("dicomanon: keep exceeds 1024 fields".into());
                }
                for i in 0..a.len() {
                    let value = Value::Container((**a.get_linear(i)?).clone());
                    names.push(text(engine, &value, "keep field", 63)?);
                }
            }
            _ => {
                return Err(
                    "dicomanon: keep must be a string vector or cell vector of character vectors"
                        .into(),
                );
            }
        }
        if names.len() > crate::struct_array::MAX_FIELDS {
            return Err("dicomanon: keep exceeds 1024 fields".into());
        }
        names
            .into_iter()
            .map(|name| tag(dictionary, &name))
            .collect()
    }
    fn bytes<R: Read + Seek>(
        reader: &mut R,
        data: &Dataset,
        tag: u32,
        backing: Backing,
        cancel: &AtomicBool,
    ) -> Result<Option<Vec<u8>>> {
        match data.elements.iter().find(|e| e.tag == tag) {
            Some(Element {
                value: ElementValue::Primitive(range),
                ..
            }) => parser::read_value(reader, *range, backing, cancel).map(Some),
            Some(_) => Err("dicomanon: expected a primitive SOP or UID attribute".into()),
            None => Ok(None),
        }
    }
    fn uid_text(value: &[u8]) -> Result<&str> {
        let value = std::str::from_utf8(value)
            .map_err(|_| "dicomanon: UID must be ASCII")?
            .trim_end_matches(['\0', ' ']);
        if value.len() > 64
            || value.is_empty()
            || !value.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        {
            return Err("dicomanon: invalid UID value".into());
        }
        Ok(value)
    }
    fn new_uid() -> String {
        format!("2.25.{}", uuid::Uuid::new_v4().as_u128())
    }
    fn long(vr: [u8; 2]) -> bool {
        matches!(
            &vr,
            b"OB"
                | b"OD"
                | b"OF"
                | b"OL"
                | b"OV"
                | b"OW"
                | b"SQ"
                | b"SV"
                | b"UC"
                | b"UN"
                | b"UR"
                | b"UT"
                | b"UV"
        )
    }
    struct Output<'a, W> {
        writer: W,
        count: u64,
        cancel: &'a AtomicBool,
    }
    impl<W: Write> Output<'_, W> {
        fn put(&mut self, bytes: &[u8]) -> Result<()> {
            crate::dsp::check_cancel(self.cancel)?;
            self.count = self
                .count
                .checked_add(bytes.len() as u64)
                .filter(|n| *n <= CAP)
                .ok_or("dicomanon: output exceeds the 256 MiB limit")?;
            self.writer
                .write_all(bytes)
                .map_err(|e| format!("dicomanon: {e}"))
        }
        fn header(
            &mut self,
            tag: u32,
            vr: [u8; 2],
            length: u32,
            syntax: TransferSyntax,
        ) -> Result<()> {
            let mut h = [0u8; 12];
            let little = syntax.little();
            h[..2].copy_from_slice(&if little {
                ((tag >> 16) as u16).to_le_bytes()
            } else {
                ((tag >> 16) as u16).to_be_bytes()
            });
            h[2..4].copy_from_slice(&if little {
                (tag as u16).to_le_bytes()
            } else {
                (tag as u16).to_be_bytes()
            });
            let len = if tag >> 16 == 0xFFFE || syntax == TransferSyntax::ImplicitLittle {
                h[4..8].copy_from_slice(&if little {
                    length.to_le_bytes()
                } else {
                    length.to_be_bytes()
                });
                8
            } else {
                h[4..6].copy_from_slice(&vr);
                if long(vr) {
                    h[8..12].copy_from_slice(&if little {
                        length.to_le_bytes()
                    } else {
                        length.to_be_bytes()
                    });
                    12
                } else {
                    let n = u16::try_from(length)
                        .map_err(|_| "dicomanon: short VR value exceeds 65534 bytes")?;
                    if n == u16::MAX {
                        return Err("dicomanon: invalid short VR value length".into());
                    }
                    h[6..8].copy_from_slice(&if little {
                        n.to_le_bytes()
                    } else {
                        n.to_be_bytes()
                    });
                    8
                }
            };
            self.put(&h[..len])
        }
        fn value(
            &mut self,
            tag: u32,
            vr: [u8; 2],
            bytes: &[u8],
            syntax: TransferSyntax,
        ) -> Result<()> {
            let len = bytes
                .len()
                .checked_add(bytes.len() % 2)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("dicomanon: value length overflow")?;
            self.header(tag, vr, len, syntax)?;
            self.put(bytes)?;
            if !bytes.len().is_multiple_of(2) {
                self.put(&[if matches!(&vr, b"UI" | b"OB" | b"OW" | b"UN") {
                    0
                } else {
                    b' '
                }])?;
            }
            Ok(())
        }
        fn copy<R: Read + Seek>(
            &mut self,
            reader: &mut R,
            range: ValueRange,
            backing: Backing,
        ) -> Result<()> {
            if range.backing != backing {
                return Err("dicomanon: invalid backing range".into());
            }
            reader
                .seek(SeekFrom::Start(range.offset))
                .map_err(|e| e.to_string())?;
            let mut left = range.length;
            let mut chunk = [0u8; CHUNK];
            while left != 0 {
                crate::dsp::check_cancel(self.cancel)?;
                let n = left.min(CHUNK as u64) as usize;
                reader
                    .read_exact(&mut chunk[..n])
                    .map_err(|e| format!("dicomanon: {e}"))?;
                self.put(&chunk[..n])?;
                left -= n as u64;
            }
            Ok(())
        }
    }
    fn meta<W: Write>(
        out: &mut Output<W>,
        class: &[u8],
        instance: &[u8],
        transfer: &[u8],
    ) -> Result<()> {
        let syntax = TransferSyntax::ExplicitLittle;
        let mut data = Output {
            writer: Vec::new(),
            count: 0,
            cancel: out.cancel,
        };
        for (tag, vr, value) in [
            (0x0002_0001, *b"OB", &b"\0\x01"[..]),
            (0x0002_0002, *b"UI", class),
            (0x0002_0003, *b"UI", instance),
            (0x0002_0010, *b"UI", transfer),
            (0x0002_0012, *b"UI", IMPLEMENTATION.as_bytes()),
            (0x0002_0013, *b"SH", &b"MATRUST_ANON_1"[..]),
        ] {
            data.value(tag, vr, value, syntax)?;
        }
        out.put(&[0u8; 128])?;
        out.put(b"DICM")?;
        out.value(
            0x0002_0000,
            *b"UL",
            &(data.count as u32).to_le_bytes(),
            syntax,
        )?;
        out.put(&data.writer)
    }
    struct Policy<'a> {
        keep: &'a BTreeSet<u32>,
        private: bool,
        uids: BTreeMap<String, String>,
        syntax: TransferSyntax,
        backing: Backing,
        cancel: &'a AtomicBool,
    }
    impl Policy<'_> {
        fn uid(&mut self, original: &[u8]) -> Result<Vec<u8>> {
            let text = std::str::from_utf8(original)
                .map_err(|_| "dicomanon: invalid UID text")?
                .trim_end_matches(['\0', ' ']);
            let mut values = Vec::new();
            for uid in text.split('\\') {
                if !uid.is_empty() {
                    uid_text(uid.as_bytes())?;
                }
                if !self.uids.contains_key(uid) && self.uids.len() >= parser::MAX_NODES {
                    return Err("dicomanon: UID map exceeds 10000 values".into());
                }
                let replacement = self.uids.entry(uid.to_owned()).or_insert_with(new_uid);
                if !values.is_empty() {
                    values.push(b'\\');
                }
                values.extend_from_slice(replacement.as_bytes());
            }
            Ok(values)
        }
        fn seeds<R: Read + Seek>(&mut self, reader: &mut R, ds: &Dataset) -> Result<()> {
            for e in &ds.elements {
                crate::dsp::check_cancel(self.cancel)?;
                if e.vr == *b"UI"
                    && self.keep.contains(&e.tag)
                    && let ElementValue::Primitive(range) = e.value
                {
                    let b = parser::read_value(reader, range, self.backing, self.cancel)?;
                    for uid in std::str::from_utf8(&b)
                        .map_err(|_| "dicomanon: invalid UID text")?
                        .trim_end_matches(['\0', ' '])
                        .split('\\')
                    {
                        uid_text(uid.as_bytes())?;
                        if !self.uids.contains_key(uid) && self.uids.len() >= parser::MAX_NODES {
                            return Err("dicomanon: UID map exceeds 10000 values".into());
                        }
                        self.uids.insert(uid.to_owned(), uid.to_owned());
                    }
                }
                if let ElementValue::Sequence(items) = &e.value {
                    for item in items {
                        self.seeds(reader, item)?;
                    }
                }
            }
            Ok(())
        }
        fn dataset<R: Read + Seek, W: Write>(
            &mut self,
            reader: &mut R,
            data: &Dataset,
            updates: &[Attribute],
            clean: bool,
            out: &mut Output<W>,
        ) -> Result<()> {
            let mut fields: BTreeMap<u32, &Element> =
                data.elements.iter().map(|e| (e.tag, e)).collect();
            let mut replacements: BTreeMap<u32, (&[u8; 2], &[u8])> = updates
                .iter()
                .map(|(t, v, b)| (*t, (v, b.as_slice())))
                .collect();
            let tags: BTreeSet<u32> = fields.keys().chain(replacements.keys()).copied().collect();
            for tag in tags {
                crate::dsp::check_cancel(self.cancel)?;
                if let Some((vr, value)) = replacements.remove(&tag) {
                    out.value(tag, *vr, value, self.syntax)?;
                    continue;
                }
                let e = fields.remove(&tag).unwrap();
                let private = tag & 0x0001_0000 != 0;
                let vr = if private && (0x10..=0xFF).contains(&(tag & 0xFFFF)) {
                    *b"LO"
                } else {
                    e.vr
                };
                let action = if !clean
                    || self.keep.contains(&tag)
                    || (private && self.private)
                    || parser::is_pixel(tag)
                {
                    Action::K
                } else {
                    anon_table::action(tag)
                };
                if clean
                    && ((private && !self.private)
                        || matches!(tag >> 16, 2 | 4)
                        || tag & 0xFFFF == 0
                        || tag == 0x0012_0064)
                {
                    continue;
                }
                if action == Action::X {
                    continue;
                }
                if matches!(action, Action::Z | Action::XZ) {
                    out.value(tag, vr, &[], self.syntax)?;
                    continue;
                }
                match &e.value {
                    ElementValue::Sequence(items) => {
                        out.header(tag, *b"SQ", u32::MAX, self.syntax)?;
                        for item in items {
                            out.header(0xFFFE_E000, *b"UN", u32::MAX, self.syntax)?;
                            self.dataset(
                                reader,
                                item,
                                &[],
                                clean && !self.keep.contains(&tag),
                                out,
                            )?;
                            out.header(0xFFFE_E00D, *b"UN", 0, self.syntax)?;
                        }
                        if items.is_empty()
                            && matches!(action, Action::D | Action::ZD | Action::XD | Action::Xzd)
                        {
                            out.header(0xFFFE_E000, *b"UN", 0, self.syntax)?;
                        }
                        out.header(0xFFFE_E0DD, *b"UN", 0, self.syntax)?;
                    }
                    ElementValue::Primitive(range) => {
                        if action == Action::U
                            || (e.vr == *b"UI"
                                && matches!(
                                    action,
                                    Action::D | Action::ZD | Action::XD | Action::Xzd | Action::C
                                ))
                        {
                            let b = parser::read_value(reader, *range, self.backing, self.cancel)?;
                            out.value(tag, vr, &self.uid(&b)?, self.syntax)?;
                        } else if matches!(
                            action,
                            Action::D | Action::ZD | Action::XD | Action::Xzd | Action::C
                        ) {
                            let b = dummy(e.vr);
                            out.value(tag, vr, &b, self.syntax)?;
                        } else {
                            out.header(
                                tag,
                                vr,
                                u32::try_from(range.length)
                                    .map_err(|_| "dicomanon: value too large")?,
                                self.syntax,
                            )?;
                            out.copy(reader, *range, self.backing)?;
                        }
                    }
                    ElementValue::Encapsulated => {
                        let Some(PixelLocation::Encapsulated {
                            offset_table,
                            fragments,
                        }) = &data.pixels
                        else {
                            return Err("dicomanon: missing pixel fragments".into());
                        };
                        out.header(tag, *b"OB", u32::MAX, self.syntax)?;
                        for range in
                            std::iter::once(offset_table).chain(fragments.iter().map(|f| &f.value))
                        {
                            out.header(
                                0xFFFE_E000,
                                *b"UN",
                                u32::try_from(range.length)
                                    .map_err(|_| "dicomanon: fragment too large")?,
                                self.syntax,
                            )?;
                            out.copy(reader, *range, self.backing)?;
                        }
                        out.header(0xFFFE_E0DD, *b"UN", 0, self.syntax)?;
                    }
                }
            }
            Ok(())
        }
    }
    fn dummy(vr: [u8; 2]) -> Vec<u8> {
        match &vr {
            b"DA" => b"19000101".to_vec(),
            b"DT" => b"19000101000000".to_vec(),
            b"TM" => b"000000".to_vec(),
            b"AS" => b"000Y".to_vec(),
            b"DS" | b"IS" => b"0".to_vec(),
            b"UR" => b"https://anonymous.invalid".to_vec(),
            b"US" | b"SS" | b"OW" => vec![0; 2],
            b"UL" | b"SL" | b"FL" | b"OF" | b"OL" | b"AT" => vec![0; 4],
            b"UV" | b"SV" | b"FD" | b"OD" | b"OV" => vec![0; 8],
            b"OB" | b"UN" => vec![0; 2],
            _ => b"ANONYMIZED".to_vec(),
        }
    }

    pub(super) fn run(
        engine: &mut Engine,
        args: &[Value],
        execution: &mut Execution,
    ) -> Result<()> {
        if args.len() < 2 || !(args.len() - 2).is_multiple_of(2) {
            return Err(
                "dicomanon: expected input filename, output filename and name/value pairs".into(),
            );
        }
        let input = engine.file_path(&text(engine, &args[0], "input filename", 32768)?, "")?;
        let output = engine.file_path(&text(engine, &args[1], "output filename", 32768)?, "")?;
        let mut seen = BTreeSet::new();
        let mut private = false;
        let mut heuristic = true;
        let mut dictionary = engine
            .ext_ref::<super::super::custom_dict::Dictionary>()
            .clone();
        let mut keep_value = None;
        let mut updates = None;
        for pair in args[2..].as_chunks::<2>().0 {
            let name = text(engine, &pair[0], "option name", 128)?;
            let key = name.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                return Err(format!("dicomanon: duplicate {name} option"));
            }
            match key.as_str() {
                "keep" => keep_value = Some(&pair[1]),
                "update" => {
                    let Value::Container(Array::Struct(s)) = &pair[1] else {
                        return Err("dicomanon: update must be a scalar struct".into());
                    };
                    if s.len() != 1 {
                        return Err("dicomanon: update must be a scalar struct".into());
                    }
                    updates = Some(s);
                }
                "writeprivate" => private = logical(&pair[1], "WritePrivate")?,
                "usevrheuristic" => heuristic = logical(&pair[1], "UseVRHeuristic")?,
                "dictionary" => {
                    let name = text(engine, &pair[1], "Dictionary filename", 32768)?;
                    let path = engine.file_path(&name, "")?;
                    let available = crate::engine::limits::memory_bytes(&engine.limits)
                        .saturating_sub(engine.workspace_bytes());
                    dictionary = super::super::custom_dict::load(&path, available, &engine.cancel)
                        .map_err(|e| format!("dicomanon: Dictionary: {e}"))?;
                }
                _ => return Err(format!("dicomanon: unsupported option '{name}'")),
            }
        }
        let keep = keep_value
            .map(|v| keep_tags(engine, v, &dictionary))
            .transpose()?
            .unwrap_or_default();
        let stat = std::fs::metadata(&input).map_err(|e| format!("dicomanon: {e}"))?;
        if !stat.is_file() {
            return Err("dicomanon: input must be a regular file".into());
        }
        if stat.len() > CAP {
            return Err("dicomanon: input exceeds the 256 MiB limit".into());
        }
        let available = crate::engine::limits::memory_bytes(&engine.limits)
            .saturating_sub(engine.workspace_bytes())
            .saturating_sub(dictionary.memory_bytes());
        let update_bytes = updates.map_or(0, StructArray::bytes).saturating_mul(8);
        let fixed = (CHUNK * 4 + 4 * 1024 * 1024)
            .saturating_add(update_bytes)
            .saturating_add(
                (input.as_os_str().len() + output.as_os_str().len()).saturating_mul(16),
            );
        let budget = available
            .checked_sub(fixed)
            .ok_or("dicomanon: insufficient memory budget")?;
        engine.charge(
            (stat.len() as usize)
                .saturating_mul(4)
                .div_ceil(8)
                .saturating_add(update_bytes.div_ceil(8)),
        )?;
        let structural_dictionary = dictionary.with_standard_vrs();
        let file = File::open(&input).map_err(|e| format!("dicomanon: {e}"))?;
        let result = deflated::prepare(
            file,
            stat.len(),
            budget,
            super::super::inflate_work_bytes(engine),
            &engine.cancel,
            &structural_dictionary,
        );
        let mut temporary_input = None;
        let mut prepared = match result {
            Ok(prepared) => prepared,
            Err(error) if heuristic && !error.contains("budget") && !error.contains("cancel") => {
                let normalized = normalize(&input, budget, &structural_dictionary, &engine.cancel)
                    .map_err(|_| format!("dicomanon: {error}"))?;
                let file = normalized.reopen().map_err(|e| e.to_string())?;
                let len = file.metadata().map_err(|e| e.to_string())?.len();
                let prepared = deflated::prepare(
                    file,
                    len,
                    budget,
                    super::super::inflate_work_bytes(engine),
                    &engine.cancel,
                    &structural_dictionary,
                )
                .map_err(|e| format!("dicomanon: {e}"))?;
                temporary_input = Some(normalized);
                prepared
            }
            Err(error) => return Err(format!("dicomanon: {error}")),
        };
        if temporary_input.is_some() {
            engine.call(
                "warning",
                vec![
                    Value::Text("dicomanon:VRHeuristic".into()),
                    Value::Text(
                        "Repaired mixed explicit/implicit VR headers while reading the DICOM file."
                            .into(),
                    ),
                ],
                execution,
            )?;
        }
        let cancel = &engine.cancel;
        let parsed = &prepared.parsed;
        let original_transfer = bytes(
            &mut prepared.original,
            &parsed.meta,
            0x0002_0010,
            Backing::Original,
            cancel,
        )?
        .ok_or("dicomanon: missing TransferSyntaxUID")?;
        let transfer = uid_text(&original_transfer)?;
        let syntax = if parsed.syntax == TransferSyntax::ExplicitBig {
            TransferSyntax::ExplicitBig
        } else {
            TransferSyntax::ExplicitLittle
        };
        let transfer = if matches!(transfer, "1.2.840.10008.1.2" | "1.2.840.10008.1.2.1.99") {
            "1.2.840.10008.1.2.1"
        } else {
            transfer
        };
        let representation = bytes(
            &mut prepared.dataset.reader(&mut prepared.original),
            &parsed.dataset,
            0x0028_0103,
            parsed.dataset_backing,
            cancel,
        )?
        .filter(|b| b.len() == 2)
        .map_or(0, |b| parsed.syntax.u16([b[0], b[1]]));
        let mut encoded = if let Some(s) = updates {
            for name in s.field_names() {
                let tag = tag(&dictionary, name)?;
                if matches!(tag >> 16, 2 | 4)
                    || tag & 0xFFFF == 0
                    || parser::is_pixel(tag)
                    || matches!(
                        tag,
                        0x0028_0002
                            | 0x0028_0004
                            | 0x0028_0006
                            | 0x0028_0008
                            | 0x0028_0010
                            | 0x0028_0011
                            | 0x0028_0100..=0x0028_0103
                    )
                {
                    return Err(format!(
                        "dicomanon: update cannot change pixel geometry, pixel data or file meta ({name})"
                    ));
                }
            }
            writer::edit_attributes(s, syntax, private, &dictionary, representation, cancel)
                .map_err(|e| e.replacen("dicomwrite:", "dicomanon:", 1))?
        } else {
            (Vec::new(), false)
        };
        let mut reader = prepared.dataset.reader(&mut prepared.original);
        if encoded.1 {
            let charset = bytes(
                &mut reader,
                &parsed.dataset,
                parser::SPECIFIC_CHARACTER_SET,
                parsed.dataset_backing,
                cancel,
            )?
            .unwrap_or_default();
            let charset = std::str::from_utf8(&charset)
                .map_err(|_| "dicomanon: invalid character set")?
                .trim_end();
            let replacement = encoded
                .0
                .iter()
                .find(|a| a.0 == parser::SPECIFIC_CHARACTER_SET)
                .map(|a| a.2.as_slice());
            if charset != "ISO_IR 192" && replacement != Some(b"ISO_IR 192".as_slice()) {
                return Err(
                    "dicomanon: non-ASCII update text requires SpecificCharacterSet ISO_IR 192"
                        .into(),
                );
            }
            if !matches!(charset, "" | "ISO_IR 6" | "ISO_IR 192") {
                return Err("dicomanon: cannot recode existing text to UTF-8".into());
            }
        }
        let mut policy = Policy {
            keep: &keep,
            private,
            uids: BTreeMap::new(),
            syntax,
            backing: parsed.dataset_backing,
            cancel,
        };
        policy.seeds(&mut reader, &parsed.dataset)?;
        for (tag, vr, value) in &encoded.0 {
            if *vr == *b"UI" {
                let new = uid_text(value)?;
                if let Some(old) = bytes(
                    &mut reader,
                    &parsed.dataset,
                    *tag,
                    parsed.dataset_backing,
                    cancel,
                )? {
                    let old = uid_text(&old)?;
                    if let Some(previous) = policy.uids.insert(old.to_owned(), new.to_owned())
                        && previous != new
                        && previous != old
                    {
                        return Err(
                            "dicomanon: conflicting UID updates for the same original UID".into(),
                        );
                    }
                }
            }
        }
        let class = if let Some((_, _, value)) = encoded.0.iter().find(|a| a.0 == 0x0008_0016) {
            value.clone()
        } else {
            bytes(
                &mut reader,
                &parsed.dataset,
                0x0008_0016,
                parsed.dataset_backing,
                cancel,
            )?
            .ok_or("dicomanon: missing SOPClassUID")?
        };
        uid_text(&class)?;
        let original = bytes(
            &mut reader,
            &parsed.dataset,
            0x0008_0018,
            parsed.dataset_backing,
            cancel,
        )?
        .ok_or("dicomanon: missing SOPInstanceUID")?;
        let instance = if let Some((_, _, value)) = encoded.0.iter().find(|a| a.0 == 0x0008_0018) {
            value.clone()
        } else if keep.contains(&0x0008_0018) {
            original.clone()
        } else {
            policy.uid(&original)?
        };
        uid_text(&instance)?;
        for (tag, vr, value) in [
            (0x0012_0062, *b"CS", "YES"),
            (
                0x0012_0063,
                *b"LO",
                if keep.is_empty() && updates.is_none() && !private {
                    "DICOM PS3.15 Basic Profile"
                } else {
                    "DICOM PS3.15 Basic Profile with caller overrides"
                },
            ),
            (0x0028_0303, *b"CS", "REMOVED"),
        ] {
            encoded.0.retain(|a| a.0 != tag);
            encoded.0.push((tag, vr, value.as_bytes().to_vec()));
        }
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temporary =
            tempfile::NamedTempFile::new_in(parent).map_err(|e| format!("dicomanon: {e}"))?;
        {
            let mut out = Output {
                writer: temporary.as_file_mut(),
                count: 0,
                cancel,
            };
            meta(&mut out, &class, &instance, transfer.as_bytes())?;
            policy.dataset(&mut reader, &parsed.dataset, &encoded.0, true, &mut out)?;
        }
        drop(prepared);
        drop(temporary_input);
        temporary
            .as_file()
            .sync_all()
            .map_err(|e| format!("dicomanon: {e}"))?;
        crate::dsp::check_cancel(cancel)?;
        temporary
            .persist(&output)
            .map_err(|e| format!("dicomanon: {}", e.error))?;
        Ok(())
    }

    // Compatibility framing pass, attempted only after strict parsing fails.
    // It accepts native files mixing explicit/implicit headers, reconstructs
    // sequence delimiters, and preserves all value bytes. The strict parser
    // then validates the result. Pixel codecs and their readers are untouched.
    fn normalize(
        path: &Path,
        budget: usize,
        dictionary: &Dictionary,
        cancel: &AtomicBool,
    ) -> Result<tempfile::NamedTempFile> {
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        let envelope =
            parser::envelope_with_dictionary(&mut file, len, budget, cancel, dictionary)?;
        if envelope.deflated || envelope.encoding != parser::PixelEncoding::Native {
            return Err("dicomanon: VR heuristic requires a native dataset".into());
        }
        let class = bytes(
            &mut file,
            &envelope.meta,
            0x0002_0002,
            Backing::Original,
            cancel,
        )?
        .ok_or("dicomanon: missing media class")?;
        let instance = bytes(
            &mut file,
            &envelope.meta,
            0x0002_0003,
            Backing::Original,
            cancel,
        )?
        .ok_or("dicomanon: missing media instance")?;
        let syntax = if envelope.syntax == TransferSyntax::ExplicitBig {
            TransferSyntax::ExplicitBig
        } else {
            TransferSyntax::ExplicitLittle
        };
        let mut temporary = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        let mut out = Output {
            writer: temporary.as_file_mut(),
            count: 0,
            cancel,
        };
        meta(
            &mut out,
            &class,
            &instance,
            if syntax.little() {
                b"1.2.840.10008.1.2.1"
            } else {
                b"1.2.840.10008.1.2.2"
            },
        )?;
        file.seek(SeekFrom::Start(envelope.dataset_start))
            .map_err(|e| e.to_string())?;
        let mut nodes = 0;
        normalize_dataset(
            &mut file,
            len,
            false,
            0,
            &NormalizeCtx { syntax, dictionary },
            &mut nodes,
            &mut out,
        )?;
        Ok(temporary)
    }
    fn normalize_header(
        reader: &mut File,
        syntax: TransferSyntax,
        dictionary: &Dictionary,
        end: u64,
    ) -> Result<(u32, [u8; 2], u32)> {
        let pos = reader.stream_position().map_err(|e| e.to_string())?;
        if pos.checked_add(8).is_none_or(|n| n > end) {
            return Err("dicomanon: truncated VR header".into());
        }
        let mut h = [0u8; 8];
        reader.read_exact(&mut h).map_err(|e| e.to_string())?;
        let tag = ((syntax.u16(h[..2].try_into().unwrap()) as u32) << 16)
            | syntax.u16(h[2..4].try_into().unwrap()) as u32;
        let vr = [h[4], h[5]];
        let explicit = matches!(
            &vr,
            b"AE"
                | b"AS"
                | b"AT"
                | b"CS"
                | b"DA"
                | b"DS"
                | b"DT"
                | b"FD"
                | b"FL"
                | b"IS"
                | b"LO"
                | b"LT"
                | b"OB"
                | b"OD"
                | b"OF"
                | b"OL"
                | b"OV"
                | b"OW"
                | b"PN"
                | b"SH"
                | b"SL"
                | b"SQ"
                | b"SS"
                | b"ST"
                | b"SV"
                | b"TM"
                | b"UC"
                | b"UI"
                | b"UL"
                | b"UN"
                | b"UR"
                | b"US"
                | b"UT"
                | b"UV"
        );
        if tag >> 16 == 0xFFFE {
            return Ok((tag, *b"UN", syntax.u32(h[4..8].try_into().unwrap())));
        }
        if explicit {
            let length = if long(vr) {
                if h[6..8] != [0, 0] {
                    return Err("dicomanon: nonzero reserved VR bytes".into());
                }
                if pos.checked_add(12).is_none_or(|n| n > end) {
                    return Err("dicomanon: truncated long VR header".into());
                }
                let mut n = [0u8; 4];
                reader.read_exact(&mut n).map_err(|e| e.to_string())?;
                syntax.u32(n)
            } else {
                syntax.u16(h[6..8].try_into().unwrap()) as u32
            };
            Ok((tag, vr, length))
        } else {
            let vr = dictionary
                .lookup(tag)
                .map_or(*b"UN", |e| e.implicit_vr(tag, 0));
            Ok((tag, vr, syntax.u32(h[4..8].try_into().unwrap())))
        }
    }
    /// Transfer syntax and dictionary shared by every `normalize_dataset` level.
    struct NormalizeCtx<'a> {
        syntax: TransferSyntax,
        dictionary: &'a Dictionary,
    }
    fn normalize_dataset<W: Write>(
        reader: &mut File,
        end: u64,
        undefined: bool,
        depth: usize,
        ctx: &NormalizeCtx<'_>,
        nodes: &mut usize,
        out: &mut Output<W>,
    ) -> Result<()> {
        let (syntax, dictionary) = (ctx.syntax, ctx.dictionary);
        if depth > parser::MAX_DEPTH {
            return Err("dicomanon: sequence nesting limit".into());
        }
        while reader.stream_position().map_err(|e| e.to_string())? < end {
            crate::dsp::check_cancel(out.cancel)?;
            *nodes += 1;
            if *nodes > parser::MAX_NODES {
                return Err("dicomanon: element/item count limit".into());
            }
            let (tag, vr, length) = normalize_header(reader, syntax, dictionary, end)?;
            if tag == 0xFFFE_E00D && undefined && length == 0 {
                return Ok(());
            }
            if tag >> 16 == 0xFFFE {
                return Err("dicomanon: invalid item delimiter".into());
            }
            let start = reader.stream_position().map_err(|e| e.to_string())?;
            let stop = if length == u32::MAX {
                end
            } else {
                start
                    .checked_add(length as u64)
                    .filter(|n| *n <= end)
                    .ok_or("dicomanon: invalid value length")?
            };
            if vr == *b"SQ" {
                out.header(tag, vr, u32::MAX, syntax)?;
                let mut ended = length != u32::MAX;
                while reader.stream_position().map_err(|e| e.to_string())? < stop {
                    let (item, _, size) = normalize_header(reader, syntax, dictionary, stop)?;
                    *nodes += 1;
                    if *nodes > parser::MAX_NODES {
                        return Err("dicomanon: element/item count limit".into());
                    }
                    if item == 0xFFFE_E0DD && size == 0 && length == u32::MAX {
                        ended = true;
                        break;
                    }
                    if item != 0xFFFE_E000 {
                        return Err("dicomanon: invalid sequence item".into());
                    }
                    let pos = reader.stream_position().map_err(|e| e.to_string())?;
                    let item_end = if size == u32::MAX {
                        stop
                    } else {
                        pos.checked_add(size as u64)
                            .filter(|n| *n <= stop)
                            .ok_or("dicomanon: invalid item length")?
                    };
                    out.header(item, *b"UN", u32::MAX, syntax)?;
                    normalize_dataset(
                        reader,
                        item_end,
                        size == u32::MAX,
                        depth + 1,
                        ctx,
                        nodes,
                        out,
                    )?;
                    out.header(0xFFFE_E00D, *b"UN", 0, syntax)?;
                }
                if !ended {
                    return Err("dicomanon: unterminated sequence".into());
                }
                out.header(0xFFFE_E0DD, *b"UN", 0, syntax)?;
            } else {
                if length == u32::MAX {
                    return Err("dicomanon: invalid primitive length".into());
                }
                out.header(tag, vr, length, syntax)?;
                out.copy(
                    reader,
                    ValueRange {
                        backing: Backing::Original,
                        offset: start,
                        length: length as u64,
                    },
                    Backing::Original,
                )?;
            }
        }
        if undefined {
            return Err("dicomanon: unterminated item".into());
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::engine) fn anon(
    engine: &mut Engine,
    args: &[Value],
    out: &mut crate::engine::Execution,
) -> Result<()> {
    anonymizer::run(engine, args, out)
}
#[cfg(target_arch = "wasm32")]
pub(in crate::engine) fn anon(
    _engine: &mut Engine,
    _args: &[Value],
    _out: &mut crate::engine::Execution,
) -> Result<()> {
    Err(crate::engine::browser::NO_FILES.into())
}
