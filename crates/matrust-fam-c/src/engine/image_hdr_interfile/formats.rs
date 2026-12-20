//! imformats: the session-scoped image format registry (public MathWorks imformats page).
//! The factory list names only the formats imread, imfinfo and imwrite really handle here;
//! imread/imwrite do not consult the registry, so added formats are listed but not used.
use std::sync::Arc;

use super::super::image_basic as basic;
use super::super::{Engine, Execution, Value};
use crate::{Array, CellArray, CharacterRow, FunctionHandle, Matrix, Result, StructArray};

pub(super) const FIELDS: [&str; 7] = [
    "ext",
    "isa",
    "info",
    "read",
    "write",
    "alpha",
    "description",
];
/// Upper bound on registry entries (each is a handful of small values).
const MAX_ENTRIES: usize = 4096;

#[derive(Clone)]
pub(in crate::engine) struct Entry {
    exts: Vec<String>,
    /// Field values in FIELDS order.
    slots: Vec<Arc<Array>>,
}

/// `None`: the factory registry (rebuilt on demand).
#[derive(Clone, Default)]
pub struct Registry(Option<Vec<Entry>>);

struct Factory {
    exts: &'static [&'static str],
    /// imfinfo/imread format name used by the isa test.
    fmt: &'static str,
    read: bool,
    write: bool,
    /// Needs the image codecs of the desktop (plot-export) build.
    codec: bool,
    alpha: bool,
    description: &'static str,
}

const fn f(
    exts: &'static [&'static str],
    fmt: &'static str,
    read: bool,
    codec: bool,
    alpha: bool,
    description: &'static str,
) -> Factory {
    Factory {
        exts,
        fmt,
        read,
        write: true,
        codec,
        alpha,
        description,
    }
}

const FACTORY: &[Factory] = &[
    f(&["bmp"], "bmp", true, true, false, "Windows Bitmap"),
    f(
        &["gif"],
        "gif",
        false,
        false,
        false,
        "Graphics Interchange Format",
    ),
    f(
        &["jp2", "j2c", "j2k"],
        "jp2",
        true,
        false,
        false,
        "JPEG 2000",
    ),
    f(
        &["jpg", "jpeg"],
        "jpg",
        true,
        true,
        false,
        "Joint Photographic Experts Group",
    ),
    f(&["pbm"], "pbm", true, false, false, "Portable Bitmap"),
    f(&["pcx"], "pcx", true, false, false, "Windows Paintbrush"),
    f(&["pgm"], "pgm", true, false, false, "Portable Graymap"),
    f(
        &["png"],
        "png",
        true,
        false,
        true,
        "Portable Network Graphics",
    ),
    f(&["pnm"], "pnm", true, false, false, "Portable Any Map"),
    f(&["ppm"], "ppm", true, false, false, "Portable Pixmap"),
    f(&["ras"], "ras", true, false, false, "Sun Raster"),
    f(
        &["tif", "tiff"],
        "tif",
        true,
        true,
        false,
        "Tagged Image File Format",
    ),
    f(&["xwd"], "xwd", true, false, false, "X Window Dump"),
];

fn text(e: &Engine, s: &str) -> Result<Arc<Array>> {
    Ok(Arc::new(Array::Character(CharacterRow::from_text(
        s, &e.cancel,
    )?)))
}

fn empty() -> Result<Arc<Array>> {
    Ok(Arc::new(Array::Numeric(Matrix::from_column_vec(
        0,
        0,
        Vec::new(),
    )?)))
}

fn handle(name: &str) -> Arc<Array> {
    Arc::new(Array::Handle(FunctionHandle::global(name)))
}

fn anonymous(source: &str) -> Result<Arc<Array>> {
    match crate::syntax::parse_expression(source)? {
        crate::syntax::Expr::Anonymous(function) => Ok(Arc::new(Array::Handle(
            FunctionHandle::anonymous(function, Vec::new()),
        ))),
        _ => Err("imformats: internal handle text is not an anonymous function".into()),
    }
}

fn ext_cell(e: &Engine, exts: &[String]) -> Result<Arc<Array>> {
    let items = exts
        .iter()
        .map(|x| text(e, x))
        .collect::<Result<Vec<_>>>()?;
    Ok(Arc::new(Array::Cell(CellArray::from_shared(
        1,
        items.len(),
        items,
        &e.cancel,
    )?)))
}

fn factory(e: &Engine) -> Result<Vec<Entry>> {
    let codecs = cfg!(feature = "plot-export");
    let mut list = Vec::with_capacity(FACTORY.len());
    for x in FACTORY {
        let exts: Vec<String> = x.exts.iter().map(|s| (*s).to_owned()).collect();
        let usable = codecs || !x.codec;
        let slots = vec![
            ext_cell(e, &exts)?,
            anonymous(&format!(
                "@(filename) isstruct(imfinfo(filename, '{}'))",
                x.fmt
            ))?,
            handle("imfinfo"),
            if x.read && usable {
                handle("imread")
            } else {
                empty()?
            },
            if x.write && usable {
                handle("imwrite")
            } else {
                empty()?
            },
            Arc::new(Array::Numeric(Matrix::scalar(f64::from(u8::from(x.alpha))))),
            text(e, x.description)?,
        ];
        list.push(Entry { exts, slots });
    }
    Ok(list)
}

fn current(e: &Engine) -> Result<Vec<Entry>> {
    match &e.ext_ref::<Registry>().0 {
        Some(list) => Ok(list.clone()),
        None => factory(e),
    }
}

fn to_value(e: &Engine, list: &[Entry], rows: usize) -> Result<Value> {
    let mut slots = Vec::with_capacity(list.len() * FIELDS.len());
    for entry in list {
        slots.extend(entry.slots.iter().cloned());
    }
    let cols = if rows == 0 { 0 } else { list.len() };
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        rows,
        cols,
        FIELDS.iter().map(|s| (*s).to_owned()).collect(),
        slots,
        &e.cancel,
    )?)))
}

fn registry(e: &Engine, list: &[Entry]) -> Result<Value> {
    to_value(e, list, 1)
}

/// Extension as written by the user: trimmed, without a leading dot.
fn ext_key(s: &str) -> String {
    s.trim().trim_start_matches('.').to_owned()
}

fn find(list: &[Entry], fmt: &str) -> Option<usize> {
    let fmt = ext_key(fmt);
    list.iter()
        .position(|x| x.exts.iter().any(|y| y.eq_ignore_ascii_case(&fmt)))
}

const STRUCT_ERR: &str = "imformats: FORMATSTRUCT must be a struct with the fields ext, isa, info, read, write, alpha and description";

/// Entries from a user struct array (each element one format).
fn entries(e: &Engine, v: &Value) -> Result<Vec<Entry>> {
    let Value::Container(Array::Struct(s)) = v else {
        return Err(STRUCT_ERR.into());
    };
    let names = s.field_names();
    if names.len() != FIELDS.len() || FIELDS.iter().any(|f| s.field_index(f).is_none()) {
        return Err(STRUCT_ERR.into());
    }
    if s.len() > MAX_ENTRIES {
        return Err(format!(
            "imformats: at most {MAX_ENTRIES} formats are allowed"
        ));
    }
    let mut list = Vec::with_capacity(s.len());
    for i in 0..s.len() {
        let field = |name: &str| -> Result<&Arc<Array>> {
            s.get(s.field_index(name).ok_or(STRUCT_ERR)?, i)
        };
        let ext = Value::Container(field("ext")?.as_ref().clone());
        let exts: Vec<String> = basic::text_list(e, &ext)
            .unwrap_or_default()
            .iter()
            .map(|x| ext_key(x))
            .collect();
        if exts.is_empty() || exts.iter().any(String::is_empty) {
            return Err("imformats: the ext field must be a nonempty character vector, string array or cell array of character vectors".into());
        }
        let mut slots = vec![ext_cell(e, &exts)?];
        for name in ["isa", "info", "read", "write"] {
            let value = field(name)?;
            let ok = match value.as_ref() {
                Array::Handle(_) => true,
                Array::Character(c) => c.is_text_row() || c.is_empty(),
                Array::Str(t) => t.len() == 1,
                Array::Numeric(m) => m.is_empty(),
                _ => false,
            };
            if !ok {
                return Err(format!(
                    "imformats: the {name} field must be a function handle, a function name or empty"
                ));
            }
            slots.push(value.clone());
        }
        let alpha = match field("alpha")?.as_ref() {
            Array::Numeric(m) if m.len() == 1 => Some(m.data()[0]),
            Array::Logical(l) if l.len() == 1 => Some(f64::from(l.data()[0])),
            Array::Typed(t) if t.len() == 1 => Some(t.real(0)),
            _ => None,
        }
        .filter(|x| *x == 0. || *x == 1.)
        .ok_or("imformats: the alpha field must be 0 or 1")?;
        slots.push(Arc::new(Array::Numeric(Matrix::scalar(alpha))));
        let description = basic::text(e, &Value::Container(field("description")?.as_ref().clone()))
            .ok_or(
                "imformats: the description field must be a character vector or string scalar",
            )?;
        slots.push(text(e, &description)?);
        list.push(Entry { exts, slots });
    }
    Ok(list)
}

fn check_unique(list: &[Entry]) -> Result<()> {
    for (i, a) in list.iter().enumerate() {
        for x in &a.exts {
            if list[..i]
                .iter()
                .any(|b| b.exts.iter().any(|y| y.eq_ignore_ascii_case(x)))
            {
                return Err(format!(
                    "imformats: format '{x}' is already in the registry; use imformats('update', '{x}', formatStruct)"
                ));
            }
        }
    }
    Ok(())
}

fn keyword(e: &Engine, v: &Value) -> Option<String> {
    basic::text(e, v).map(|s| s.to_ascii_lowercase())
}

fn fmt_arg(e: &Engine, v: &Value) -> Result<String> {
    basic::text(e, v)
        .map(|s| ext_key(&s))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "imformats: FMT must be a nonempty character vector or string scalar".into())
}

fn missing(fmt: &str) -> String {
    format!("imformats: format '{fmt}' is not in the format registry")
}

fn set(e: &mut Engine, list: Vec<Entry>) -> Result<Value> {
    if list.len() > MAX_ENTRIES {
        return Err(format!(
            "imformats: at most {MAX_ENTRIES} formats are allowed"
        ));
    }
    let value = registry(e, &list)?;
    e.ext_or_default::<Registry>().0 = Some(list);
    Ok(value)
}

pub(super) fn call(
    e: &mut Engine,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Value> {
    match a {
        [] if count == 0 => {
            let list = current(e)?;
            let table = table(e, &list);
            e.emit(out, table)?;
            Ok(Value::Void)
        }
        [] => registry(e, &current(e)?),
        [v] if matches!(v, Value::Container(Array::Struct(_))) => {
            let list = entries(e, v)?;
            check_unique(&list)?;
            set(e, list)
        }
        [v] => match keyword(e, v).as_deref() {
            Some("factory") => {
                e.ext_or_default::<Registry>().0 = None;
                registry(e, &factory(e)?)
            }
            Some(k @ ("add" | "remove" | "update")) => Err(format!(
                "imformats: '{k}' needs more input arguments: imformats('add', formatStruct), imformats('remove', fmt) or imformats('update', fmt, formatStruct)"
            )),
            _ => {
                let fmt = fmt_arg(e, v)?;
                let list = current(e)?;
                match find(&list, &fmt) {
                    Some(i) => to_value(e, std::slice::from_ref(&list[i]), 1),
                    None => to_value(e, &[], 0),
                }
            }
        },
        [k, v] if keyword(e, k).as_deref() == Some("add") => {
            let mut list = current(e)?;
            list.extend(entries(e, v)?);
            check_unique(&list)?;
            set(e, list)
        }
        [k, v] if keyword(e, k).as_deref() == Some("remove") => {
            let fmt = fmt_arg(e, v)?;
            let mut list = current(e)?;
            let i = find(&list, &fmt).ok_or_else(|| missing(&fmt))?;
            list.remove(i);
            set(e, list)
        }
        [k, v, s] if keyword(e, k).as_deref() == Some("update") => {
            let fmt = fmt_arg(e, v)?;
            let mut list = current(e)?;
            let i = find(&list, &fmt).ok_or_else(|| missing(&fmt))?;
            let mut new = entries(e, s)?;
            if new.len() != 1 {
                return Err("imformats: 'update' takes a 1-by-1 FORMATSTRUCT".into());
            }
            list[i] = new.remove(0);
            check_unique(&list)?;
            set(e, list)
        }
        _ => Err("imformats: expected imformats, imformats(fmt), imformats(formatStruct), imformats('add', formatStruct), imformats('remove', fmt), imformats('update', fmt, formatStruct) or imformats('factory')".into()),
    }
}

fn cell_text(e: &Engine, a: &Array) -> String {
    match a {
        Array::Handle(h) => h.func2str().to_owned(),
        Array::Character(c) => c.to_utf8(&e.cancel).unwrap_or_default(),
        Array::Str(s) => s
            .data()
            .first()
            .and_then(|x| x.as_deref())
            .unwrap_or("")
            .to_owned(),
        Array::Numeric(m) if m.len() == 1 => format!("{}", m.data()[0]),
        _ => String::new(),
    }
}

/// The registry as a plain-text table (this implementation's own layout).
fn table(e: &Engine, list: &[Entry]) -> String {
    let heads = [
        "EXT",
        "ISA",
        "INFO",
        "READ",
        "WRITE",
        "ALPHA",
        "DESCRIPTION",
    ];
    let rows: Vec<Vec<String>> = list
        .iter()
        .map(|x| {
            let mut row = vec![x.exts.join(" ")];
            row.extend(x.slots[1..].iter().map(|s| cell_text(e, s)));
            row
        })
        .collect();
    let mut widths: Vec<usize> = heads.iter().map(|h| h.len()).collect();
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let line = |cells: Vec<String>| -> String {
        let last = cells.len() - 1;
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if i == last {
                    c.clone()
                } else {
                    format!("{c:<w$}", w = widths[i])
                }
            })
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_owned()
    };
    let mut text = line(heads.iter().map(|s| (*s).to_owned()).collect());
    let total = text
        .chars()
        .count()
        .max(widths.iter().sum::<usize>() + 2 * (widths.len() - 1));
    text.push('\n');
    text.push_str(&"-".repeat(total));
    for row in rows {
        text.push('\n');
        text.push_str(&line(row));
    }
    text
}
