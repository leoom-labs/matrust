//! Interfile 3.3 headers (`key := value` lines, Todd-Pokropek, Cradduck and Deconinck,
//! "A file format for the exchange of nuclear medicine image data", Nucl. Med. Commun. 13,
//! 1992) and the raw image data they point to. Static and Dynamic data only.
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::image_basic as basic;
use super::super::{Engine, Execution, Value};
use crate::{
    Array, CellArray, CharacterRow, Matrix, NumericClass, Result, StructArray, TypedArray,
};

/// Header files are small text files; refuse anything larger.
const MAX_HEADER: u64 = 4 * 1024 * 1024;
const MAX_LINES: usize = 65_536;
/// Interfile data blocks are 2048 bytes ("data starting block").
const BLOCK: u64 = 2048;

/// Parsed header: (normalized key, value) in file order.
pub(super) struct Header {
    entries: Vec<(String, String)>,
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(64) {
        Some((at, _)) => format!("{}...", &s[..at]),
        None => s.into(),
    }
}

/// Key without the leading '!' (required-key mark), lower case, single spaces.
fn normalize(key: &str) -> String {
    key.trim()
        .trim_start_matches('!')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

pub(super) fn parse(fname: &str, text: &str) -> Result<Header> {
    let mut entries = Vec::new();
    let mut started = false;
    for (number, raw) in text.lines().enumerate() {
        if number >= MAX_LINES {
            return Err(format!(
                "{fname}: the header has more than {MAX_LINES} lines"
            ));
        }
        // ';' starts a comment that runs to the end of the line.
        let line = raw.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once(":=") else {
            return Err(format!(
                "{fname}: line {} of the header has no ':=' separator: '{}'",
                number + 1,
                clip(line)
            ));
        };
        let key = normalize(key);
        if !started {
            if key != "interfile" {
                return Err(format!(
                    "{fname}: not an Interfile header; the first key must be '!INTERFILE :='"
                ));
            }
            started = true;
        }
        if key == "end of interfile" {
            break;
        }
        entries.push((key, value.trim().to_owned()));
    }
    if !started {
        return Err(format!(
            "{fname}: not an Interfile header; the first key must be '!INTERFILE :='"
        ));
    }
    Ok(Header { entries })
}

impl Header {
    fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.entries
            .iter()
            .filter(move |(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, v)| k == key && !v.is_empty())
            .map(|(_, v)| v.as_str())
    }
}

/// Field name for a key: its words in CamelCase ("matrix size [1]" -> "MatrixSize1").
pub(super) fn field_name(key: &str) -> Option<String> {
    let mut name = String::new();
    for word in key.split(|c: char| !c.is_ascii_alphanumeric()) {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            name.push(first.to_ascii_uppercase());
            name.extend(chars);
        }
    }
    if name.is_empty() {
        return None;
    }
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert(0, 'X');
    }
    name.truncate(63);
    Some(name)
}

/// Plain decimal numbers become doubles; everything else stays text.
fn number(value: &str) -> Option<f64> {
    let v = value.trim();
    let plain = !v.is_empty()
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c));
    plain.then(|| v.parse::<f64>().ok()).flatten()
}

fn field_value(e: &Engine, value: &str) -> Result<Array> {
    Ok(match number(value) {
        Some(x) => Array::Numeric(Matrix::scalar(x)),
        None => Array::Character(CharacterRow::from_text(value, &e.cancel)?),
    })
}

fn read_header(e: &Engine, fname: &str, a: &Value) -> Result<(PathBuf, Header)> {
    let name = basic::text(e, a)
        .ok_or_else(|| format!("{fname}: FILENAME must be a character vector or string scalar"))?;
    let path = e.files_read_path(&name, "")?;
    if !path.is_file() {
        return Err(format!("{fname}: file \"{}\" does not exist", clip(&name)));
    }
    let bytes = super::super::files_more::fl2_read_limited(&path, MAX_HEADER)
        .map_err(|err| format!("{fname}: {err}"))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok((path, parse(fname, &text)?))
}

/// info = interfileinfo(filename): Filename, FileModDate, FileSize, then one field per key.
pub(super) fn info(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let [file] = a else {
        return Err("interfileinfo: expected one input argument, interfileinfo(filename)".into());
    };
    let (path, header) = read_header(e, "interfileinfo", file)?;
    let text = super::super::env_files::envx_path_text(&path);
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0) as f64;
    let date = mod_date(e, &text, out)?;
    let mut names = vec![
        "Filename".to_owned(),
        "FileModDate".to_owned(),
        "FileSize".to_owned(),
    ];
    let mut groups: Vec<Vec<Array>> = vec![
        vec![Array::Character(CharacterRow::from_text(&text, &e.cancel)?)],
        vec![date],
        vec![Array::Numeric(Matrix::scalar(size))],
    ];
    let mut index: HashMap<String, usize> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), i))
        .collect();
    for (key, value) in &header.entries {
        // Section headers ("!GENERAL DATA :=") and unset keys carry no value.
        if value.is_empty() {
            continue;
        }
        let Some(field) = field_name(key) else {
            continue;
        };
        let item = field_value(e, value)?;
        match index.get(&field) {
            Some(&i) if i >= 3 => groups[i].push(item),
            Some(_) => {}
            None => {
                index.insert(field.clone(), names.len());
                names.push(field);
                groups.push(vec![item]);
            }
        }
    }
    let mut slots = Vec::with_capacity(names.len());
    for mut group in groups {
        // A key given more than once (frame groups, energy windows) gives a 1-by-K cell.
        slots.push(Arc::new(if group.len() == 1 {
            group.remove(0)
        } else {
            let n = group.len();
            Array::Cell(CellArray::from_shared(
                1,
                n,
                group.into_iter().map(Arc::new).collect(),
                &e.cancel,
            )?)
        }));
    }
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?)))
}

fn mod_date(e: &mut Engine, path: &str, out: &mut Execution) -> Result<Array> {
    let listing = e
        .envx_call("dir", &[Value::Text(path.to_owned())], out)?
        .ok_or("interfileinfo: dir is unavailable")?;
    if let Value::Container(Array::Struct(s)) = &listing
        && s.len() == 1
        && let Some(field) = s.field_index("date")
    {
        return Ok(s.get(field, 0)?.as_ref().clone());
    }
    Err("interfileinfo: unable to read the file date".into())
}

fn positive(fname: &str, header: &Header, key: &str) -> Result<Option<usize>> {
    let Some(v) = header.get(key) else {
        return Ok(None);
    };
    match number(v) {
        Some(x) if x >= 0. && x.fract() == 0. && x < 1e15 => Ok(Some(x as usize)),
        _ => Err(format!(
            "{fname}: key '{key}' must be a nonnegative integer, not '{}'",
            clip(v)
        )),
    }
}

/// One value shared by every frame group (keys repeated in Dynamic headers).
fn same(fname: &str, header: &Header, key: &str) -> Result<Option<String>> {
    let mut found: Option<String> = None;
    for v in header.all(key).filter(|v| !v.is_empty()) {
        let v = normalize(v);
        match &found {
            Some(f) if *f != v => {
                return Err(format!(
                    "{fname}: images in the energy window must have the same size and number format ('{key}' differs between frame groups)"
                ));
            }
            Some(_) => {}
            None => found = Some(v),
        }
    }
    Ok(found)
}

fn dimension(fname: &str, header: &Header, key: &str) -> Result<usize> {
    let v = same(fname, header, key)?
        .ok_or_else(|| format!("{fname}: the header has no '{key}' key"))?;
    match number(&v) {
        Some(x) if x >= 1. && x.fract() == 0. && x < 1e9 => Ok(x as usize),
        _ => Err(format!(
            "{fname}: key '{key}' must be a positive integer, not '{}'",
            clip(&v)
        )),
    }
}

/// X = interfileread(filename) / interfileread(filename, window).
pub(super) fn read(e: &Engine, a: &[Value]) -> Result<Value> {
    const F: &str = "interfileread";
    let (file, window) = match a {
        [file] => (file, None),
        [file, window] => (file, Some(window)),
        _ => {
            return Err(
                "interfileread: expected interfileread(filename) or interfileread(filename, window)"
                    .into(),
            );
        }
    };
    let (path, h) = read_header(e, F, file)?;
    let kind = h.get("type of data").map_or("static".into(), normalize);
    if !matches!(kind.as_str(), "static" | "dynamic") {
        return Err(format!(
            "{F}: type of data '{}' is not supported; only Static and Dynamic Interfile data can be read",
            clip(h.get("type of data").unwrap_or(""))
        ));
    }
    let format = same(F, &h, "number format")?.unwrap_or_else(|| "unsigned integer".into());
    let bytes = match same(F, &h, "number of bytes per pixel")? {
        Some(v) => match number(&v) {
            Some(x) if x >= 1. && x.fract() == 0. && x <= 8. => Some(x as usize),
            _ => {
                return Err(format!(
                    "{F}: number of bytes per pixel must be a positive integer, not '{}'",
                    clip(&v)
                ));
            }
        },
        None => None,
    };
    let (class, bytes) = match (format.as_str(), bytes) {
        ("unsigned integer", Some(1)) => (Some(NumericClass::Uint8), 1),
        ("unsigned integer", Some(2)) => (Some(NumericClass::Uint16), 2),
        ("unsigned integer", Some(4)) => (Some(NumericClass::Uint32), 4),
        ("signed integer", Some(1)) => (Some(NumericClass::Int8), 1),
        ("signed integer", Some(2)) => (Some(NumericClass::Int16), 2),
        ("signed integer", Some(4)) => (Some(NumericClass::Int32), 4),
        ("short float", Some(4) | None) => (Some(NumericClass::Single), 4),
        ("long float", Some(8) | None) => (None, 8),
        ("unsigned integer" | "signed integer", None) => {
            return Err(format!(
                "{F}: the header has no 'number of bytes per pixel' key"
            ));
        }
        (f @ ("unsigned integer" | "signed integer" | "short float" | "long float"), Some(b)) => {
            return Err(format!(
                "{F}: number format '{f}' with {b} bytes per pixel is not supported"
            ));
        }
        (f, _) => {
            return Err(format!(
                "{F}: number format '{}' is not supported; use unsigned integer, signed integer, short float or long float",
                clip(f)
            ));
        }
    };
    let big = match h.get("imagedata byte order").map(normalize) {
        None => true,
        Some(o) if o == "bigendian" => true,
        Some(o) if o == "littleendian" => false,
        Some(o) => {
            return Err(format!(
                "{F}: imagedata byte order must be BIGENDIAN or LITTLEENDIAN, not '{}'",
                clip(&o)
            ));
        }
    };
    let cols = dimension(F, &h, "matrix size [1]")?;
    let rows = dimension(F, &h, "matrix size [2]")?;
    let windows = positive(F, &h, "number of energy windows")?
        .unwrap_or(1)
        .max(1);
    let total = match positive(F, &h, "total number of images")? {
        Some(n) => n,
        None if kind == "dynamic" => {
            let mut sum = 0usize;
            for v in h.all("number of images this frame group") {
                sum = sum.saturating_add(number(v).filter(|x| *x >= 0.).unwrap_or(0.) as usize);
            }
            sum.max(1)
        }
        None => windows,
    };
    let per_window = match positive(F, &h, "number of images/energy window")? {
        Some(n) if n > 0 => n,
        _ => {
            if total % windows != 0 {
                return Err(format!(
                    "{F}: {total} images do not split evenly into {windows} energy windows"
                ));
            }
            total / windows
        }
    };
    if per_window == 0 {
        return Err(format!("{F}: the header lists no images"));
    }
    let window = match window {
        None => 1,
        Some(w) => match w {
            Value::Matrix(m) | Value::Container(Array::Numeric(m))
                if m.len() == 1
                    && m.data()[0] >= 1.
                    && m.data()[0].fract() == 0.
                    && m.data()[0] <= windows as f64 =>
            {
                m.data()[0] as usize
            }
            Value::Container(Array::Typed(t))
                if t.len() == 1
                    && t.real(0) >= 1.
                    && t.real(0).fract() == 0.
                    && t.real(0) <= windows as f64 =>
            {
                t.real(0) as usize
            }
            _ => {
                return Err(format!(
                    "{F}: WINDOW must be an integer energy window number from 1 to {windows}"
                ));
            }
        },
    };
    basic::admit(F, rows, cols, per_window)?;
    let n = rows * cols * per_window;
    super::super::image_color::bounded(e, F, n, 2)?;
    let image_bytes = (rows * cols * bytes) as u64;
    let offset = match positive(F, &h, "data offset in bytes")? {
        Some(o) => o as u64,
        None => positive(F, &h, "data starting block")?.unwrap_or(0) as u64 * BLOCK,
    };
    let start = offset + (window as u64 - 1) * per_window as u64 * image_bytes;
    let need = per_window as u64 * image_bytes;
    let data_name = h
        .get("name of data file")
        .ok_or_else(|| format!("{F}: the header has no 'name of data file' key"))?;
    let data_path = data_file(&path, data_name);
    let mut f = fs::File::open(&data_path).map_err(|err| {
        format!(
            "{F}: unable to open data file \"{}\": {err}",
            clip(&data_path.to_string_lossy())
        )
    })?;
    let length = f.metadata().map(|m| m.len()).unwrap_or(0);
    if start.checked_add(need).is_none_or(|end| end > length) {
        return Err(format!(
            "{F}: data file \"{}\" is too short: {need} bytes needed from byte {start}, file has {length}",
            clip(&data_path.to_string_lossy())
        ));
    }
    f.seek(SeekFrom::Start(start))
        .map_err(|err| format!("{F}: {err}"))?;
    let mut raw = Vec::new();
    raw.try_reserve_exact(need as usize)
        .map_err(|_| format!("{F}: unable to allocate the image buffer"))?;
    f.take(need)
        .read_to_end(&mut raw)
        .map_err(|err| format!("{F}: {err}"))?;
    e.check_cancel()?;
    // File order: x fastest within a row, rows top to bottom, then images.
    let mut values = vec![0f64; n];
    for p in 0..per_window {
        if p % 16 == 0 {
            e.check_cancel()?;
        }
        for r in 0..rows {
            for c in 0..cols {
                let at = ((p * rows + r) * cols + c) * bytes;
                values[(p * cols + c) * rows + r] = sample(&raw[at..at + bytes], class, big);
            }
        }
    }
    let dims: &[usize] = if per_window == 1 {
        &[rows, cols]
    } else {
        &[rows, cols, per_window]
    };
    Ok(match class {
        None => Value::Matrix(
            Matrix::from_column_vec(rows, cols * per_window, values)?.with_dims(dims)?,
        ),
        Some(c) => Value::Container(Array::Typed(
            TypedArray::from_reals(c, rows, cols * per_window, values.into_iter())?
                .with_dims(dims)?,
        )),
    })
}

/// The data file named by the header: relative names sit next to the header.
fn data_file(header: &Path, name: &str) -> PathBuf {
    let p = PathBuf::from(name.trim());
    if p.is_absolute() {
        return p;
    }
    header.parent().map_or(p.clone(), |dir| dir.join(&p))
}

fn sample(b: &[u8], class: Option<NumericClass>, big: bool) -> f64 {
    macro_rules! num {
        ($t:ty) => {{
            let a = b.try_into().unwrap_or_default();
            if big {
                <$t>::from_be_bytes(a) as f64
            } else {
                <$t>::from_le_bytes(a) as f64
            }
        }};
    }
    match class {
        Some(NumericClass::Uint8) => f64::from(b[0]),
        Some(NumericClass::Int8) => f64::from(b[0] as i8),
        Some(NumericClass::Uint16) => num!(u16),
        Some(NumericClass::Int16) => num!(i16),
        Some(NumericClass::Uint32) => num!(u32),
        Some(NumericClass::Int32) => num!(i32),
        Some(NumericClass::Single) => num!(f32),
        _ => num!(f64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_become_camel_case_fields() {
        assert_eq!(
            field_name("matrix size [1]").as_deref(),
            Some("MatrixSize1")
        );
        assert_eq!(
            field_name("number of images/energy window").as_deref(),
            Some("NumberOfImagesEnergyWindow")
        );
        assert_eq!(
            field_name("scaling factor (mm/pixel) [2]").as_deref(),
            Some("ScalingFactorMmPixel2")
        );
        assert_eq!(field_name("3d flag").as_deref(), Some("X3dFlag"));
        assert_eq!(field_name("[]"), None);
    }

    #[test]
    fn numbers_are_plain_decimals_only() {
        assert_eq!(number(" 3.3 "), Some(3.3));
        assert_eq!(number("-2e3"), Some(-2000.));
        assert_eq!(number("inf"), None);
        assert_eq!(number("1997:01:23"), None);
        assert_eq!(number("BIGENDIAN"), None);
    }
}
