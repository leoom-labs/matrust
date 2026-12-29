//! Tiff object: `t = Tiff(filename[, mode])`, tag queries, strip, tile and
//! whole-image reads, the RGBA interface and directory navigation, the
//! constant structures (`Tiff.TagID`, `Tiff.Compression`, ...), and the write
//! side (`setTag`, `write`, `writeEncodedStrip`, `writeEncodedTile`,
//! `writeDirectory`, `rewriteDirectory`; modes 'w', 'w8', 'a' and 'r+').
//!
//! Clean-room, from the public MathWorks reference pages of the Tiff class
//! (behaviour only) and open standards: TIFF 6.0, the BigTIFF layout, Adobe
//! Photoshop TIFF Technical Notes (Deflate, floating-point predictor) and the
//! LibTIFF man pages for the RGBA interface. No LibTIFF code; the container
//! reader and the decoders are this module's own (`file.rs`, `pixels.rs`),
//! and so are the container writer and the encoders (`write.rs`).
//! Expected values: tool/refs/image/image_tiffobj.py (tifffile, NumPy, Pillow).
//!
//! A Tiff object is a handle: copies share one open file and one current
//! directory. The value is a 1-by-1 structure with the field FileName whose
//! storage slot identifies the entry of the engine's `Table`; the state
//! (`State`) holds everything else and is the part the write side extends.
use std::{
    path::PathBuf,
    sync::{Arc, Weak},
};

use super::image_basic as basic;
use super::{Engine, Execution, Value};
use crate::syntax::Expr;
use crate::{
    Array, CellArray, CharacterRow, LogicalMatrix, Matrix, Result, StructArray, TypedArray,
    typed_array::TypedData,
};

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod file;
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod pixels;
mod tags;
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod write;

use file::{Ifd, Source, Val};
use pixels::{Data, Layout, Pixels};
use write::{Field, Geometry, Samples, Structure, Writer};

const CLASS: &str = "Tiff";
const FIELD: &str = "FileName";
/// Tiff objects alive at once (closed ones included until they are cleared).
#[cfg(not(target_arch = "wasm32"))]
const MAX_OBJECTS: usize = 512;
/// Directories followed along one chain.
const MAX_DIRECTORIES: usize = 1 << 16;

/// Reading, tag and directory methods.
const METHODS: [&str; 19] = [
    "close",
    "computeStrip",
    "computeTile",
    "currentDirectory",
    "getTag",
    "getTagNames",
    "isTiled",
    "lastDirectory",
    "nextDirectory",
    "numberOfStrips",
    "numberOfTiles",
    "read",
    "readEncodedStrip",
    "readEncodedTile",
    "readRGBAImage",
    "readRGBAStrip",
    "readRGBATile",
    "setDirectory",
    "setSubDirectory",
];
/// Write-side methods.
const WRITE_METHODS: [&str; 6] = [
    "rewriteDirectory",
    "setTag",
    "write",
    "writeDirectory",
    "writeEncodedStrip",
    "writeEncodedTile",
];
/// Generic queries answered for a Tiff object.
const QUERIES: [&str; 8] = [
    "class", "delete", "disp", "display", "isa", "isobject", "isstruct", "isvalid",
];
/// Method names other values share (figures, video readers, files).
const SHARED: [&str; 3] = ["close", "read", "write"];

#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
enum Mode {
    Read,
    Write,
    WriteBig,
    Append,
    ReadWrite,
}

impl Mode {
    #[cfg(not(target_arch = "wasm32"))]
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "r" => Self::Read,
            "w" => Self::Write,
            "w8" => Self::WriteBig,
            "a" => Self::Append,
            "r+" => Self::ReadWrite,
            _ => return None,
        })
    }
    fn text(self) -> &'static str {
        match self {
            Self::Read => "r",
            Self::Write => "w",
            Self::WriteBig => "w8",
            Self::Append => "a",
            Self::ReadWrite => "r+",
        }
    }
    fn reads(self) -> bool {
        matches!(self, Self::Read | Self::ReadWrite)
    }
}

/// The open files of the engine's Tiff objects.
#[derive(Clone, Default)]
pub struct Table {
    entries: Vec<Entry>,
}

fn table(e: &Engine) -> &Table {
    e.ext_ref::<Table>()
}

fn table_mut(e: &mut Engine) -> &mut Table {
    e.ext_or_default::<Table>()
}

pub fn bytes(e: &Engine) -> usize {
    table(e).bytes()
}

#[derive(Clone)]
struct Entry {
    /// The FileName slot of the object value; dead once no copy is left.
    key: Weak<Array>,
    state: State,
}

/// State of one Tiff object.
#[derive(Clone)]
struct State {
    name: String,
    #[allow(dead_code)]
    path: PathBuf,
    mode: Mode,
    open: bool,
    deleted: bool,
    /// The file, for the modes that read.
    source: Option<Arc<Source>>,
    /// Offsets of the directories known along the main chain.
    main: Vec<u64>,
    /// The SubIFD chain entered with setSubDirectory, while it is active.
    sub: Option<Vec<u64>>,
    /// Zero-based position of the current directory in the active chain.
    index: usize,
    /// File offset of the current directory.
    at: u64,
    dir: Option<Arc<Ifd>>,
    /// Pixel layout of the current directory, once a read needed it.
    layout: Option<Arc<Layout>>,
    /// The directory being written: always in the modes 'w', 'w8' and 'a',
    /// and in mode 'r+' once a write-side method changed the current one.
    writer: Option<Writer>,
    /// File-wide reuse proof, shared by successive directory selections.
    structure: Option<Structure>,
    /// File position of the next-directory field of the directory this
    /// object wrote last, while it is still the pending one.
    saved: Option<u64>,
}

impl Table {
    /// Bytes the objects still in use keep outside their values: directory
    /// entries, directory chains and cached strip or tile tables. Part of
    /// `Engine::workspace_bytes`, so that many objects cannot hold more than
    /// the workspace memory limit between them. Entries no value holds any
    /// more stay charged until `sweep` really frees them.
    pub(super) fn bytes(&self) -> usize {
        self.entries.iter().map(|x| x.state.bytes()).sum()
    }

    /// Releases the state of the objects no value holds any more. A cleared
    /// object closes like `close(t)`: its pending directory is written when
    /// the `room` the workspace leaves holds its copies.
    fn sweep(&mut self, room: usize) {
        for x in &mut self.entries {
            if x.key.strong_count() == 0 {
                let _ = flush(&mut x.state, room);
            }
        }
        self.entries.retain(|x| x.key.strong_count() > 0);
    }
}

fn ifd_bytes(dir: &Ifd) -> usize {
    size_of::<Ifd>() + dir.entries.capacity() * size_of::<file::Entry>()
}

impl State {
    fn bytes(&self) -> usize {
        size_of::<Entry>()
            + self.name.capacity()
            + self.path.capacity()
            + (self.main.capacity() + self.sub.as_ref().map_or(0, Vec::capacity)) * size_of::<u64>()
            + self.source.as_ref().map_or(0, |_| size_of::<Source>())
            + self.dir.as_deref().map_or(0, ifd_bytes)
            + self.layout.as_deref().map_or(0, Layout::bytes)
            + self.writer.as_ref().map_or(0, Writer::bytes)
            + self.structure.as_ref().map_or(0, Structure::bytes)
    }
}

/// `Table::sweep` with the room the workspace leaves, worked out only when
/// a cleared object has a directory to write.
pub fn sweep(e: &mut Engine) {
    let pending = table(e)
        .entries
        .iter()
        .any(|x| x.key.strong_count() == 0 && x.state.writer.as_ref().is_some_and(|w| w.dirty));
    let room = if pending { file::budget(e) } else { 0 };
    table_mut(e).sweep(room);
}

/// Writes the pending directory of an open object, if it has changes.
fn flush(state: &mut State, limit: usize) -> Result<()> {
    if !state.open {
        return Ok(());
    }
    let Some(w) = state.writer.as_mut() else {
        return Ok(());
    };
    if !w.dirty {
        return Ok(());
    }
    w.directory(&state.path, &mut state.structure, limit)
        .map(|_| ())
        .map_err(|err| format!("the pending image directory was not written to the file: {err}"))
}

/// Refuses `bytes` more for the state of a Tiff object when the workspace,
/// that state included, would pass the memory limit.
fn admit(e: &Engine, bytes: usize) -> Result<()> {
    if bytes > file::budget(e) {
        Err(
            "the image directories and strip or tile tables of the open Tiff objects exceed the workspace memory limit; close or clear the objects no longer needed"
                .into(),
        )
    } else {
        Ok(())
    }
}

pub fn handles(name: &str) -> bool {
    name == CLASS
        || METHODS.contains(&name)
        || WRITE_METHODS.contains(&name)
        || QUERIES.contains(&name)
}

/// Whether a call belongs here: the constructor, any claimed name whose
/// first argument is a Tiff object, and the method names only Tiff has.
pub fn accepts(e: &Engine, name: &str, args: &[Value]) -> bool {
    name == CLASS
        || args.first().is_some_and(|v| find(e, v).is_some())
        || (!SHARED.contains(&name) && (METHODS.contains(&name) || WRITE_METHODS.contains(&name)))
}

/// Methods with more than one output.
pub(super) fn multi_output(name: &str) -> bool {
    matches!(
        name,
        "read"
            | "readEncodedStrip"
            | "readEncodedTile"
            | "readRGBAImage"
            | "readRGBAStrip"
            | "readRGBATile"
    )
}

/// Whether any Tiff object is currently open in `e`.
pub fn has_objects(e: &Engine) -> bool {
    !table(e).entries.is_empty()
}

/// Whether `value` is a Tiff object owned by `e`.
pub fn is_object(e: &Engine, value: &Value) -> bool {
    find(e, value).is_some()
}

/// Whether evaluating first argument `x` only reads the workspace: a
/// container variable (`t`) or a brace index into a cell variable with
/// literal, variable or `end` subscripts (`c{1}`, `c{k}`, `c{end}`). The
/// statement and multi-output dispatch evaluate such an argument to see
/// whether it is a Tiff object; any other form (a call, a method, an object
/// with its own indexing) would run a second time when it is not one.
pub fn probe_safe(e: &Engine, x: &Expr) -> bool {
    match x {
        Expr::Name(name) => e.container_variables.contains_key(name),
        Expr::CellContents(name, subscripts) => {
            matches!(e.container_variables.get(name), Some(Array::Cell(_)))
                && subscripts.iter().all(|s| match s {
                    Expr::Number(_) => true,
                    Expr::Name(k) => k == "end" || e.contains_array(k),
                    _ => false,
                })
        }
        _ => false,
    }
}

/// Whether workspace variable `name` holds a Tiff object.
pub(super) fn is_object_variable(e: &Engine, name: &str) -> bool {
    !table(e).entries.is_empty()
        && e.container_variables
            .get(name)
            .is_some_and(|a| find_array(e, a).is_some())
}

fn find_array(e: &Engine, a: &Array) -> Option<usize> {
    let Array::Struct(s) = a else { return None };
    if table(e).entries.is_empty()
        || s.len() != 1
        || s.field_count() != 1
        || s.field_names()[0] != FIELD
    {
        return None;
    }
    let slot = s.get(0, 0).ok()?;
    table(e)
        .entries
        .iter()
        .position(|x| Weak::as_ptr(&x.key) == Arc::as_ptr(slot))
}

fn find(e: &Engine, v: &Value) -> Option<usize> {
    match v {
        Value::Container(a) => find_array(e, a),
        _ => None,
    }
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    // Objects no value holds any more release their files and tables before
    // this call keeps anything new: what the table holds is then all charged
    // to the workspace (`Table::bytes`) and stays under its limit.
    let before = table(e).bytes();
    sweep(e);
    let result = dispatch(e, name, a, count, out);
    if table(e).bytes() != before {
        // The cached workspace total no longer bounds the real one.
        e.reset_ws_bytes_hint();
    }
    result.map_err(|err| {
        // Cancellation and the engine's standard texts keep their wording.
        if err == "Calculation cancelled"
            || err == TOO_MANY_OUTPUTS
            || err.starts_with(&format!("{name}:"))
        {
            err
        } else {
            format!("{name}: {err}")
        }
    })
}

const TOO_MANY_OUTPUTS: &str = "Too many output arguments.";

fn outputs(count: usize, max: usize) -> Result<()> {
    if count > max {
        Err(TOO_MANY_OUTPUTS.into())
    } else {
        Ok(())
    }
}

fn arguments(rest: &[Value], min: usize, max: usize, usage: &str) -> Result<()> {
    if rest.len() < min || rest.len() > max {
        Err(format!("expected {usage}"))
    } else {
        Ok(())
    }
}

fn number(x: f64) -> Value {
    Value::Matrix(Matrix::scalar(x))
}

fn truth(b: bool) -> Value {
    Value::Logical(LogicalMatrix::scalar(b))
}

fn row(v: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        usize::from(!v.is_empty()),
        v.len(),
        v,
    )?))
}

fn scalar_or_row(v: Vec<f64>) -> Result<Value> {
    match v[..] {
        [x] => Ok(number(x)),
        _ => row(v),
    }
}

fn bytes_row(b: Vec<u8>) -> Result<Value> {
    Ok(Value::Container(Array::Typed(TypedArray::checked(
        usize::from(!b.is_empty()),
        b.len(),
        TypedData::Uint8(Arc::new(b)),
    )?)))
}

fn names_column(e: &Engine, names: impl Iterator<Item = &'static str>) -> Result<Value> {
    let items = names
        .map(|n| {
            Ok(Arc::new(Array::Character(CharacterRow::from_text(
                n, &e.cancel,
            )?)))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        items.len(),
        1,
        items,
        &e.cancel,
    )?)))
}

/// A positive whole number argument.
fn whole(v: &Value, what: &str) -> Result<usize> {
    match basic::numbers(v).as_deref() {
        Some(&[x]) if x >= 1. && x.fract() == 0. && x <= f64::from(u32::MAX) => Ok(x as usize),
        _ => Err(format!("{what} must be a positive integer scalar")),
    }
}

fn constant_array(e: &Engine, fields: &[(&str, u32)]) -> Result<Array> {
    let names = fields.iter().map(|(n, _)| (*n).to_owned()).collect();
    let slots = fields
        .iter()
        .map(|&(_, v)| Arc::new(Array::Numeric(Matrix::scalar(f64::from(v)))))
        .collect();
    Ok(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?))
}

fn constant_struct(e: &Engine, fields: &[(&str, u32)]) -> Result<Value> {
    constant_array(e, fields).map(Value::Container)
}

/// The value of the bare class name: a structure of the constant structures,
/// so that `Tiff.Compression` and `Tiff.TagID.ImageWidth` resolve as fields
/// wherever the engine evaluates the name on its own.
pub fn class_constants(e: &Engine) -> Result<Value> {
    let mut names = Vec::new();
    let mut slots = Vec::new();
    for name in tags::constant_names() {
        let fields = tags::constant(name).expect("a listed constant structure");
        names.push(name.to_owned());
        slots.push(Arc::new(constant_array(e, fields)?));
    }
    // `Tiff.getTagNames()` as a statement reaches the name this way too.
    if let Value::Container(tag_names) = names_column(e, tags::TAGS.iter().map(|&(n, _)| n))? {
        names.push("getTagNames".to_owned());
        slots.push(Arc::new(tag_names));
    }
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?)))
}

/// A variable or a user function named Tiff takes the name.
fn shadowed(e: &mut Engine) -> Result<bool> {
    Ok(e.contains_array(CLASS) || e.resolve_function(CLASS)?.is_some())
}

/// `Tiff.<Structure>`, `Tiff.<Structure>.<Field>`, `Tiff.getTagNames()` and
/// `object.method(...)`. `None` leaves the expression to the engine.
pub fn eval(e: &mut Engine, expr: &Expr, out: &mut Execution) -> Result<Option<Value>> {
    let (base, member, args) = match expr {
        Expr::Field(base, member) => (base.as_ref(), member, None),
        Expr::Index(base, args) => match base.as_ref() {
            Expr::Field(inner, member) => (inner.as_ref(), member, Some(args)),
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    match base {
        Expr::Name(class) if class == CLASS => {
            if shadowed(e)? {
                return Ok(None);
            }
            if member == "getTagNames" {
                if args.is_some_and(|a| !a.is_empty()) {
                    return Err("Tiff.getTagNames: expected no input arguments".into());
                }
                return names_column(e, tags::TAGS.iter().map(|&(n, _)| n)).map(Some);
            }
            match (tags::constant(member), args) {
                (Some(fields), None) => constant_struct(e, fields).map(Some),
                (Some(_), Some(_)) => Err(format!(
                    "Tiff.{member} is a structure of constants; index its fields by name, for example Tiff.{member}.{}",
                    tags::constant(member).map_or("", |f| f[0].0)
                )),
                (None, _) => Err(format!(
                    "Unrecognized property or method '{member}' for class 'Tiff'."
                )),
            }
        }
        // Tiff.Structure.Field in one step.
        Expr::Field(inner, structure) if args.is_none() => {
            let Expr::Name(class) = inner.as_ref() else {
                return Ok(None);
            };
            if class != CLASS || shadowed(e)? {
                return Ok(None);
            }
            let Some(fields) = tags::constant(structure) else {
                return Err(format!(
                    "Unrecognized property or method '{structure}' for class 'Tiff'."
                ));
            };
            match fields.iter().find(|(n, _)| n == member) {
                Some(&(_, v)) => Ok(Some(number(f64::from(v)))),
                None => Err(format!(
                    "Unrecognized field '{member}' of Tiff.{structure}."
                )),
            }
        }
        Expr::Name(variable) => {
            let method =
                METHODS.contains(&member.as_str()) || WRITE_METHODS.contains(&member.as_str());
            if !(method || tags::constant(member).is_some()) || !is_object_variable(e, variable) {
                return Ok(None);
            }
            if !method {
                // A constant structure through an object.
                return match (tags::constant(member), args) {
                    (Some(fields), None) => constant_struct(e, fields).map(Some),
                    _ => Ok(None),
                };
            }
            let object = e.container_variables[variable].clone();
            let mut values = vec![Value::Container(object)];
            if let Some(args) = args {
                values.extend(e.function_arguments(args, None, out)?);
            }
            let mut result = call(e, member, &values, 1, out)?;
            Ok(Some(if result.is_empty() {
                Value::Void
            } else {
                result.swap_remove(0)
            }))
        }
        _ => Ok(None),
    }
}

fn dispatch(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    if name == CLASS {
        outputs(count, 1)?;
        return construct(e, a).map(|v| vec![v]);
    }
    let Some(i) = a.first().and_then(|v| find(e, v)) else {
        return Err("the first argument must be a Tiff object (t = Tiff(filename))".into());
    };
    let rest = &a[1..];
    // Queries that work on closed and deleted objects.
    match name {
        "class" => {
            arguments(rest, 0, 0, "class(t)")?;
            return Ok(vec![Value::Text(CLASS.into())]);
        }
        "isa" => {
            arguments(rest, 1, 1, "isa(t, className)")?;
            let class = basic::text(e, &rest[0]).ok_or("the class name must be text")?;
            return Ok(vec![truth(class == CLASS || class == "handle")]);
        }
        "isobject" | "isstruct" => {
            arguments(rest, 0, 0, "one input argument")?;
            return Ok(vec![truth(name == "isobject")]);
        }
        "isvalid" => {
            arguments(rest, 0, 0, "isvalid(t)")?;
            return Ok(vec![truth(!table(e).entries[i].state.deleted)]);
        }
        "delete" => {
            arguments(rest, 0, 0, "delete(t)")?;
            let limit = file::budget(e);
            let state = &mut table_mut(e).entries[i].state;
            let flushed = flush(state, limit);
            close(state);
            state.deleted = true;
            return flushed.map(|()| Vec::new());
        }
        _ => {}
    }
    if table(e).entries[i].state.deleted {
        return Err("Invalid or deleted object.".into());
    }
    match name {
        "disp" | "display" => {
            arguments(rest, 0, 0, "disp(t)")?;
            outputs(count, 1)?;
            let text = summary(e, i)?;
            e.emit(out, text)?;
            Ok(Vec::new())
        }
        "close" => {
            arguments(rest, 0, 0, "close(t)")?;
            // The object closes also when its last directory cannot be written.
            let limit = file::budget(e);
            let state = &mut table_mut(e).entries[i].state;
            let flushed = flush(state, limit);
            close(state);
            flushed.map(|()| Vec::new())
        }
        "getTagNames" => {
            arguments(rest, 0, 0, "Tiff.getTagNames()")?;
            outputs(count, 1)?;
            Ok(vec![names_column(e, tags::TAGS.iter().map(|&(n, _)| n))?])
        }
        _ if WRITE_METHODS.contains(&name) => write_side(e, i, name, rest, out),
        _ => {
            let state = &table(e).entries[i].state;
            if state.open && !state.mode.reads() && GEOMETRY_QUERIES.contains(&name) {
                return geometry_query(e, i, name, rest, count);
            }
            // Mode 'r+': what was changed is saved first, so that reads and
            // tag queries see it and navigation does not lose it.
            let both = state.open && state.mode == Mode::ReadWrite;
            if both && state.writer.as_ref().is_some_and(|w| w.dirty) {
                save(e, i)?;
            } else if both && matches!(name, "nextDirectory" | "setDirectory" | "setSubDirectory") {
                table_mut(e).entries[i].state.writer = None;
            }
            read_side(e, i, name, rest, count)
        }
    }
}

fn close(state: &mut State) {
    state.open = false;
    state.source = None;
    state.dir = None;
    state.layout = None;
    state.writer = None;
    state.structure = None;
    state.saved = None;
}

/// The file and the current directory of an object that can read.
fn reading(e: &Engine, i: usize) -> Result<(Arc<Source>, Arc<Ifd>)> {
    let state = &table(e).entries[i].state;
    if !state.open {
        return Err("the Tiff object is closed; create it again with Tiff(filename)".into());
    }
    if !state.mode.reads() {
        return Err(format!(
            "the file is open for writing only (mode '{}'); open it with mode 'r' or 'r+' to read tags and image data",
            state.mode.text()
        ));
    }
    match (&state.source, &state.dir) {
        (Some(source), Some(dir)) => Ok((source.clone(), dir.clone())),
        _ => Err("the Tiff object has no current image directory".into()),
    }
}

/// As `reading`, with the pixel layout of the current directory.
fn layout(e: &mut Engine, i: usize) -> Result<(Arc<Source>, Arc<Ifd>, Arc<Layout>)> {
    let (source, dir) = reading(e, i)?;
    if let Some(layout) = &table(e).entries[i].state.layout {
        return Ok((source, dir, layout.clone()));
    }
    // `Layout::new` refuses a strip or tile table over the budget before it
    // reads one; this is the exact size, charged from here on.
    let layout = Arc::new(Layout::new(e, &source, &dir)?);
    admit(e, layout.bytes())?;
    table_mut(e).entries[i].state.layout = Some(layout.clone());
    Ok((source, dir, layout))
}

/// Makes the directory at `at`, position `index` of the active chain, current.
fn load(e: &mut Engine, i: usize, at: u64, index: usize) -> Result<()> {
    let (source, _) = reading(e, i)?;
    if at == 0 || at >= source.size {
        return Err(format!("the directory offset {at} lies outside the file"));
    }
    let dir = Arc::new(source.ifd(e, at)?);
    admit(e, ifd_bytes(&dir))?;
    let state = &mut table_mut(e).entries[i].state;
    state.dir = Some(dir);
    state.index = index;
    state.at = at;
    state.layout = None;
    // Keep the file-wide structure proof across main-chain selections.
    // The next writer resolves its incoming link and checks membership in
    // that proof, so setDirectory/nextDirectory do not repeat the walk.
    Ok(())
}

/// Offset of the directory after the one at `last`; 0 at the end of a chain.
fn next_of(e: &Engine, i: usize, last: u64) -> Result<u64> {
    let (source, dir) = reading(e, i)?;
    Ok(if table(e).entries[i].state.at == last {
        dir.next
    } else {
        source.ifd(e, last)?.next
    })
}

/// Appends `next` to a chain, refusing loops and runaway chains. `room`:
/// the workspace budget left (`file::budget`), which the chain may not pass.
fn push_next(chain: &mut Vec<u64>, next: u64, room: usize) -> Result<()> {
    if chain.contains(&next) {
        return Err("the directory chain of the file loops back on itself".into());
    }
    if chain.len() >= MAX_DIRECTORIES {
        return Err(format!(
            "the file has more than {MAX_DIRECTORIES} image directories"
        ));
    }
    if chain.len() == chain.capacity() {
        // A full vector grows to twice its length (at least four entries).
        let grown = chain.len().max(4) * size_of::<u64>();
        if grown > room {
            return Err(
                "the image directories of the open Tiff objects exceed the workspace memory limit; close or clear the objects no longer needed"
                    .into(),
            );
        }
        chain
            .try_reserve_exact(chain.len().max(4))
            .map_err(|_| "unable to allocate the directory chain")?;
    }
    chain.push(next);
    Ok(())
}

fn read_side(
    e: &mut Engine,
    i: usize,
    name: &str,
    rest: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    match name {
        "getTag" => {
            arguments(rest, 1, 1, "getTag(t, tagId)")?;
            outputs(count, 1)?;
            let id = match basic::text(e, &rest[0]) {
                Some(text) => tags::tag_id(&text).ok_or_else(|| {
                    format!(
                        "'{text}' is not a recognized TIFF tag name; Tiff.getTagNames() lists the names"
                    )
                })?,
                None => match basic::numbers(&rest[0]).as_deref() {
                    Some(&[x]) if x >= 0. && x.fract() == 0. && x <= f64::from(u32::MAX) => {
                        x as u32
                    }
                    _ => {
                        return Err(
                            "the tag must be a tag name or a numeric tag identifier such as Tiff.TagID.ImageWidth"
                                .into(),
                        );
                    }
                },
            };
            let (source, dir) = reading(e, i)?;
            Ok(vec![tag_value(e, &source, &dir, id)?])
        }
        "currentDirectory" => {
            arguments(rest, 0, 0, "currentDirectory(t)")?;
            outputs(count, 1)?;
            reading(e, i)?;
            Ok(vec![number((table(e).entries[i].state.index + 1) as f64)])
        }
        "lastDirectory" => {
            arguments(rest, 0, 0, "lastDirectory(t)")?;
            outputs(count, 1)?;
            let (_, dir) = reading(e, i)?;
            Ok(vec![truth(dir.next == 0)])
        }
        "nextDirectory" => {
            arguments(rest, 0, 0, "nextDirectory(t)")?;
            let (_, dir) = reading(e, i)?;
            let room = file::budget(e);
            let state = &mut table_mut(e).entries[i].state;
            let index = state.index;
            let chain = state.sub.as_mut().unwrap_or(&mut state.main);
            if index + 1 == chain.len() {
                if dir.next == 0 {
                    return Err(
                        "the current directory is the last one in the file; lastDirectory(t) tells before the call"
                            .into(),
                    );
                }
                push_next(chain, dir.next, room)?;
            }
            let at = chain[index + 1];
            load(e, i, at, index + 1)?;
            Ok(Vec::new())
        }
        "setDirectory" => {
            arguments(rest, 1, 1, "setDirectory(t, dirNum)")?;
            let n = whole(&rest[0], "the directory number")?;
            reading(e, i)?;
            // Directory numbers count along the main chain, also from a SubIFD.
            while table(e).entries[i].state.main.len() < n {
                let state = &table(e).entries[i].state;
                let total = state.main.len();
                let next = next_of(e, i, state.main[total - 1])?;
                if next == 0 {
                    return Err(format!(
                        "directory {n} does not exist: the file has {total} image director{}",
                        if total == 1 { "y" } else { "ies" }
                    ));
                }
                let room = file::budget(e);
                push_next(&mut table_mut(e).entries[i].state.main, next, room)?;
            }
            let at = table(e).entries[i].state.main[n - 1];
            // The SubIFD chain stays active when the directory cannot be read.
            let sub = table_mut(e).entries[i].state.sub.take();
            if let Err(err) = load(e, i, at, n - 1) {
                table_mut(e).entries[i].state.sub = sub;
                return Err(err);
            }
            Ok(Vec::new())
        }
        "setSubDirectory" => {
            arguments(rest, 1, 1, "setSubDirectory(t, offset)")?;
            let at = match basic::numbers(&rest[0]).as_deref() {
                Some(&[x]) if x >= 1. && x.fract() == 0. && x < 2f64.powi(53) => x as u64,
                _ => {
                    return Err(
                        "the offset must be a positive integer scalar, one value of getTag(t, 'SubIFD')"
                            .into(),
                    );
                }
            };
            let (source, _) = reading(e, i)?;
            if at >= source.size {
                return Err(format!(
                    "the offset {at} lies outside the file; use a value of getTag(t, 'SubIFD')"
                ));
            }
            // Read it first: a bad offset leaves the current directory as it was.
            let dir = Arc::new(source.ifd(e, at).map_err(|err| {
                format!(
                    "no image directory at offset {at} ({err}); use a value of getTag(t, 'SubIFD')"
                )
            })?);
            admit(e, ifd_bytes(&dir) + size_of::<u64>())?;
            let state = &mut table_mut(e).entries[i].state;
            state.sub = Some(vec![at]);
            state.structure = None;
            state.index = 0;
            state.at = at;
            state.dir = Some(dir);
            state.layout = None;
            Ok(Vec::new())
        }
        "isTiled" => {
            arguments(rest, 0, 0, "isTiled(t)")?;
            outputs(count, 1)?;
            let (_, dir) = reading(e, i)?;
            Ok(vec![truth(
                dir.get(322).is_some() || dir.get(324).is_some(),
            )])
        }
        "numberOfStrips" | "numberOfTiles" => {
            arguments(rest, 0, 0, "one input argument, the Tiff object")?;
            outputs(count, 1)?;
            let (_, _, l) = layout(e, i)?;
            organisation(&l, name == "numberOfTiles")?;
            Ok(vec![number(l.chunks() as f64)])
        }
        "computeStrip" => {
            arguments(
                rest,
                1,
                2,
                "computeStrip(t, row) or computeStrip(t, row, plane)",
            )?;
            outputs(count, 1)?;
            let r = whole(&rest[0], "the row")?;
            let (_, _, l) = layout(e, i)?;
            organisation(&l, false)?;
            let plane = plane(&l, rest.get(1))?;
            // Out-of-range rows are clamped to the image.
            let strip = (r.min(l.height) - 1) / l.chunk_h;
            Ok(vec![number((plane * l.per_plane() + strip + 1) as f64)])
        }
        "computeTile" => {
            arguments(
                rest,
                1,
                2,
                "computeTile(t, [row col]) or computeTile(t, [row col], plane)",
            )?;
            outputs(count, 1)?;
            let (r, c) = match basic::numbers(&rest[0]).as_deref() {
                Some(&[r, c])
                    if [r, c]
                        .iter()
                        .all(|&x| x >= 1. && x.fract() == 0. && x <= f64::from(u32::MAX)) =>
                {
                    (r as usize, c as usize)
                }
                _ => return Err("the coordinates must be [row col], two positive integers".into()),
            };
            let (_, _, l) = layout(e, i)?;
            organisation(&l, true)?;
            let plane = plane(&l, rest.get(1))?;
            let tile =
                (r.min(l.height) - 1) / l.chunk_h * l.across + (c.min(l.width) - 1) / l.chunk_w;
            Ok(vec![number((plane * l.per_plane() + tile + 1) as f64)])
        }
        "read" => {
            arguments(rest, 0, 0, "read(t)")?;
            let (source, _, l) = layout(e, i)?;
            image_outputs(
                e,
                &source,
                &l,
                (0, l.height),
                (0, l.width),
                0..l.samples,
                count,
            )
        }
        "readEncodedStrip" | "readEncodedTile" => {
            let tile = name == "readEncodedTile";
            let kind = if tile { "tile" } else { "strip" };
            arguments(rest, 1, 1, &format!("{name}(t, {kind}Number)"))?;
            let n = whole(&rest[0], &format!("the {kind} number"))?;
            let (source, _, l) = layout(e, i)?;
            organisation(&l, tile)?;
            if n > l.chunks() {
                return Err(format!(
                    "{kind} number {n} is out of range: the image has {} {kind}{}",
                    l.chunks(),
                    if l.chunks() == 1 { "" } else { "s" }
                ));
            }
            let (plane, k) = ((n - 1) / l.per_plane(), (n - 1) % l.per_plane());
            // The part outside ImageLength and ImageWidth is trimmed.
            let (rows, cols) = chunk_window(&l, k / l.across * l.chunk_h, k % l.across * l.chunk_w);
            let planes = if l.separate {
                plane..plane + 1
            } else {
                0..l.samples
            };
            image_outputs(e, &source, &l, rows, cols, planes, count)
        }
        "readRGBAImage" | "readRGBAStrip" | "readRGBATile" => {
            outputs(count, 2)?;
            let (source, dir, l) = match name {
                "readRGBAImage" => {
                    arguments(rest, 0, 0, "[RGB, alpha] = readRGBAImage(t)")?;
                    layout(e, i)?
                }
                "readRGBAStrip" => {
                    arguments(rest, 1, 1, "[RGB, alpha] = readRGBAStrip(t, row)")?;
                    layout(e, i)?
                }
                _ => {
                    arguments(rest, 2, 2, "[RGB, alpha] = readRGBATile(t, row, col)")?;
                    layout(e, i)?
                }
            };
            let (rows, cols) = match name {
                "readRGBAImage" => ((0, l.height), (0, l.width)),
                "readRGBAStrip" => {
                    organisation(&l, false)?;
                    let r = inside(&rest[0], "the row", l.height, "ImageLength")?;
                    chunk_window(&l, (r - 1) / l.chunk_h * l.chunk_h, 0)
                }
                _ => {
                    organisation(&l, true)?;
                    let r = inside(&rest[0], "the row", l.height, "ImageLength")?;
                    let c = inside(&rest[1], "the column", l.width, "ImageWidth")?;
                    chunk_window(
                        &l,
                        (r - 1) / l.chunk_h * l.chunk_h,
                        (c - 1) / l.chunk_w * l.chunk_w,
                    )
                }
            };
            let (rgb, alpha) = l.rgba(e, &source, &dir, rows, cols)?;
            let (h, w) = (rows.1, cols.1);
            let rgb = TypedArray::checked(h, w * 3, TypedData::Uint8(Arc::new(rgb)))?
                .with_dims(&[h, w, 3])?;
            let alpha = TypedArray::checked(h, w, TypedData::Uint8(Arc::new(alpha)))?;
            Ok(vec![
                Value::Container(Array::Typed(rgb)),
                Value::Container(Array::Typed(alpha)),
            ])
        }
        _ => Err(format!("'{name}' is not a method of the Tiff object")),
    }
}

/// Rows and columns (start, length) of the strip or tile whose top-left
/// pixel is (`top`, `left`), trimmed to the image.
fn chunk_window(l: &Layout, top: usize, left: usize) -> ((usize, usize), (usize, usize)) {
    (
        (top, l.chunk_h.min(l.height - top)),
        (left, l.chunk_w.min(l.width - left)),
    )
}

/// Strip methods need a stripped image and tile methods a tiled one.
fn organisation(l: &Layout, tiles: bool) -> Result<()> {
    match (tiles, l.tiled) {
        (true, false) => Err(
            "the image is organized in strips, not tiles; isTiled(t) tells which, and the strip functions read it"
                .into(),
        ),
        (false, true) => Err(
            "the image is organized in tiles, not strips; isTiled(t) tells which, and the tile functions read it"
                .into(),
        ),
        _ => Ok(()),
    }
}

/// Zero-based plane of the optional plane argument.
fn plane(l: &Layout, v: Option<&Value>) -> Result<usize> {
    let Some(v) = v else { return Ok(0) };
    let p = whole(v, "the plane")?;
    if p > l.samples {
        return Err(format!(
            "plane {p} is out of range: the image has {} sample{} per pixel",
            l.samples,
            if l.samples == 1 { "" } else { "s" }
        ));
    }
    // Planes are stored apart only with the separate planar configuration.
    Ok(if l.separate { p - 1 } else { 0 })
}

/// A one-based coordinate inside the image.
fn inside(v: &Value, what: &str, limit: usize, tag: &str) -> Result<usize> {
    let x = whole(v, what)?;
    if x > limit {
        return Err(format!("{what} {x} is out of range: {tag} is {limit}"));
    }
    Ok(x)
}

/// One output: the window. Three outputs: the Y, Cb and Cr planes of a YCbCr image.
fn image_outputs(
    e: &Engine,
    source: &Source,
    l: &Layout,
    rows: (usize, usize),
    cols: (usize, usize),
    planes: std::ops::Range<usize>,
    count: usize,
) -> Result<Vec<Value>> {
    if count <= 1 {
        return Ok(vec![pixels_value(
            e,
            l.window(e, source, rows, cols, planes)?,
        )?]);
    }
    if count != 3 || l.photometric != 6 || l.samples < 3 || l.separate {
        return Err(TOO_MANY_OUTPUTS.into());
    }
    (0..3)
        .map(|k| pixels_value(e, l.window(e, source, rows, cols, k..k + 1)?))
        .collect()
}

fn pixels_value(e: &Engine, p: Pixels) -> Result<Value> {
    let (rows, cols) = (p.h, p.w * p.c);
    let dims = [p.h, p.w, p.c];
    let dims = if p.c == 1 { &dims[..2] } else { &dims[..] };
    let typed = |data: TypedData| -> Result<Value> {
        Ok(Value::Container(Array::Typed(
            TypedArray::checked(rows, cols, data)?.with_dims(dims)?,
        )))
    };
    match p.data {
        Data::Bool(v) => Ok(Value::Logical(
            LogicalMatrix::from_column_vec(rows, cols, v, &e.cancel)?.with_dims(dims)?,
        )),
        Data::F64(v) => Ok(Value::Matrix(
            Matrix::from_column_vec(rows, cols, v)?.with_dims(dims)?,
        )),
        Data::U8(v) => typed(TypedData::Uint8(Arc::new(v))),
        Data::I8(v) => typed(TypedData::Int8(Arc::new(v))),
        Data::U16(v) => typed(TypedData::Uint16(Arc::new(v))),
        Data::I16(v) => typed(TypedData::Int16(Arc::new(v))),
        Data::U32(v) => typed(TypedData::Uint32(Arc::new(v))),
        Data::I32(v) => typed(TypedData::Int32(Arc::new(v))),
        Data::U64(v) => typed(TypedData::Uint64(Arc::new(v))),
        Data::I64(v) => typed(TypedData::Int64(Arc::new(v))),
        Data::F32(v) => typed(TypedData::Single(Arc::new(v))),
    }
}

fn tag_label(id: u32) -> String {
    match tags::tag_name(id) {
        Some(name) => format!("the {name} tag"),
        None => format!("tag {id}"),
    }
}

/// The value of a tag of the current directory, or its TIFF 6.0 default.
fn tag_value(e: &Engine, source: &Source, dir: &Ifd, id: u32) -> Result<Value> {
    let Some(entry) = dir.get(id) else {
        if id > 65535 {
            return Err(format!(
                "{} is a codec setting, not a tag stored in the file",
                tag_label(id)
            ));
        }
        return default_tag(e, source, dir, id)?.ok_or_else(|| {
            format!(
                "{} is not set in the current image directory",
                tag_label(id)
            )
        });
    };
    let value = source.value(e, entry, file::MAX_VALUE)?.ok_or_else(|| {
        format!(
            "{} has an unknown field type or holds more than 16 MiB",
            tag_label(id)
        )
    })?;
    let latin = |b: &[u8]| -> String {
        let end = b.iter().rposition(|&c| c != 0).map_or(0, |i| i + 1);
        match std::str::from_utf8(&b[..end]) {
            Ok(s) => s.to_owned(),
            Err(_) => b[..end].iter().map(|&c| char::from(c)).collect(),
        }
    };
    Ok(match value {
        Val::Text(s) => Value::Text(s),
        Val::Bytes(b) if id == 700 => Value::Text(latin(&b)),
        Val::Bytes(b) => bytes_row(b)?,
        Val::Nums(v) if entry.typ == 1 && id == 700 => {
            Value::Text(latin(&v.iter().map(|&x| x as u8).collect::<Vec<_>>()))
        }
        // Profiles and metadata blocks stay bytes.
        Val::Nums(v) if entry.typ == 1 && matches!(id, 33723 | 34377 | 34675) => {
            bytes_row(v.iter().map(|&x| x as u8).collect())?
        }
        // ColorMap: one row per colour, red, green and blue scaled to [0, 1].
        Val::Nums(v) if id == 320 && !v.is_empty() && v.len() % 3 == 0 => {
            let n = v.len() / 3;
            Value::Matrix(Matrix::from_column_vec(
                n,
                3,
                v.iter().map(|&x| x / 65535.).collect(),
            )?)
        }
        // One value per sample, all equal: the scalar.
        Val::Nums(v)
            if matches!(id, 258 | 280 | 281 | 339 | 340 | 341)
                && v.first().is_some_and(|&x| v.iter().all(|&y| y == x)) =>
        {
            number(v[0])
        }
        Val::Nums(v) => scalar_or_row(v)?,
    })
}

/// TIFF 6.0 default of a tag the directory leaves out.
fn default_tag(e: &Engine, source: &Source, dir: &Ifd, id: u32) -> Result<Option<Value>> {
    Ok(Some(match id {
        // SubFileType, MinSampleValue.
        254 | 280 => number(0.),
        // BitsPerSample, Compression, Thresholding, FillOrder, Orientation,
        // SamplesPerPixel, PlanarConfiguration, InkSet, SampleFormat,
        // YCbCrPositioning, ImageDepth.
        258 | 259 | 263 | 266 | 274 | 277 | 284 | 332 | 339 | 531 | 32997 => number(1.),
        // RowsPerStrip: one strip.
        278 => number(f64::from(u32::MAX)),
        // MaxSampleValue: 2^BitsPerSample - 1.
        281 => {
            let bits = source
                .nums(e, dir, 258)?
                .and_then(|v| v.first().copied())
                .unwrap_or(1.);
            number(2f64.powf(bits) - 1.)
        }
        // ResolutionUnit: inch.
        296 => number(2.),
        // NumberOfInks.
        334 => number(4.),
        // YCbCrSubSampling.
        530 => row(vec![2., 2.])?,
        _ => return Ok(None),
    }))
}

/// Text of `disp(t)`: the file, the mode and the main tags of the current directory.
fn summary(e: &mut Engine, i: usize) -> Result<String> {
    let state = &table(e).entries[i].state;
    let (open, reads, index) = (state.open, state.mode.reads(), state.index);
    let mut lines = vec![
        ("TIFF File".to_owned(), format!("'{}'", state.name)),
        ("Mode".to_owned(), format!("'{}'", state.mode.text())),
    ];
    if !open {
        lines.push(("Status".to_owned(), "closed".to_owned()));
    } else if reads {
        lines.push((
            "Current Image Directory".to_owned(),
            (index + 1).to_string(),
        ));
        let (source, dir) = reading(e, i)?;
        if let Ok((_, _, l)) = layout(e, i) {
            lines.push((
                if l.tiled {
                    "Number Of Tiles"
                } else {
                    "Number Of Strips"
                }
                .to_owned(),
                l.chunks().to_string(),
            ));
        }
        let mut shown: Vec<(&str, u32)> = vec![
            ("SubFileType", 254),
            ("Photometric", 262),
            ("ImageLength", 257),
            ("ImageWidth", 256),
        ];
        if dir.get(322).is_some() {
            shown.extend([("TileWidth", 322), ("TileLength", 323)]);
        } else {
            shown.push(("RowsPerStrip", 278));
        }
        shown.extend([
            ("BitsPerSample", 258),
            ("Compression", 259),
            ("SampleFormat", 339),
            ("SamplesPerPixel", 277),
            ("PlanarConfiguration", 284),
            ("ImageDescription", 270),
            ("Orientation", 274),
        ]);
        for (name, id) in shown {
            let Ok(value) = tag_value(e, &source, &dir, id) else {
                continue;
            };
            let text = match &value {
                Value::Text(s) => format!("'{}'", s.lines().next().unwrap_or("")),
                Value::Matrix(m) if m.data().len() == 1 => {
                    let x = m.data()[0];
                    let label = if x >= 0. && x <= f64::from(u32::MAX) {
                        tags::constant_label(name, x as u32)
                    } else {
                        None
                    };
                    label.unwrap_or_else(|| format!("{x}"))
                }
                Value::Matrix(m) => m
                    .data()
                    .iter()
                    .map(|x| format!("{x}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => continue,
            };
            lines.push((name.to_owned(), text));
        }
    }
    let width = lines
        .iter()
        .map(|(label, _)| label.len())
        .max()
        .unwrap_or(0)
        + 4;
    let mut text = String::new();
    for (label, value) in lines {
        text.push_str(&format!("{label:>width$}: {value}\n"));
    }
    Ok(text)
}

#[cfg(target_arch = "wasm32")]
fn construct(_: &mut Engine, _: &[Value]) -> Result<Value> {
    Err(super::browser::NO_FILES.into())
}

#[cfg(not(target_arch = "wasm32"))]
fn construct(e: &mut Engine, a: &[Value]) -> Result<Value> {
    let usage = "expected Tiff(filename) or Tiff(filename, mode)";
    let (file, mode) = match a {
        [file] => (file, Mode::Read),
        [file, mode] => {
            let text =
                basic::text(e, mode).ok_or("the mode must be text: 'r', 'w', 'w8', 'a' or 'r+'")?;
            let mode = Mode::parse(&text.to_ascii_lowercase()).ok_or_else(|| {
                format!("unknown mode '{text}'; the modes are 'r', 'w', 'w8', 'a' and 'r+'")
            })?;
            (file, mode)
        }
        _ => return Err(usage.into()),
    };
    let filename = basic::text(e, file)
        .filter(|x| !x.is_empty())
        .ok_or("the file name must be a nonempty character vector or string scalar")?;
    let path = if mode.reads() {
        e.files_read_path(&filename, "")?
    } else {
        e.file_path(&filename, "")?
    };
    // `call` has released the objects no variable holds any more.
    if table(e).entries.len() >= MAX_OBJECTS {
        return Err(format!(
            "at most {MAX_OBJECTS} Tiff objects can exist at once; clear the ones no longer needed"
        ));
    }
    let mut state = State {
        name: path.to_string_lossy().into_owned(),
        path: path.clone(),
        mode,
        open: true,
        deleted: false,
        source: None,
        main: Vec::new(),
        sub: None,
        index: 0,
        at: 0,
        dir: None,
        layout: None,
        writer: None,
        structure: None,
        saved: None,
    };
    if mode.reads() {
        let stat = std::fs::metadata(&path)
            .map_err(|err| format!("unable to open file '{filename}': {err}"))?;
        if !stat.is_file() {
            return Err(format!("'{filename}' is not a regular file"));
        }
        let file = std::fs::File::open(&path)
            .map_err(|err| format!("unable to open file '{filename}': {err}"))?;
        let source = Source::new(file, stat.len())?.ok_or_else(|| {
            format!("'{filename}' is not a TIFF file (no TIFF or BigTIFF header)")
        })?;
        if source.first == 0 || source.first >= source.size {
            return Err(format!("'{filename}' has no image directory"));
        }
        let dir = source
            .ifd(e, source.first)
            .map_err(|err| format!("unable to read '{filename}': {err}"))?;
        state.main = vec![source.first];
        state.at = source.first;
        state.dir = Some(Arc::new(dir));
        state.source = Some(Arc::new(source));
    }
    admit(e, state.bytes())?;
    // Write modes: 'w' and 'w8' start a new file (a header, no directory
    // yet); 'a' keeps an existing TIFF file and adds directories at its end.
    match mode {
        Mode::Write | Mode::WriteBig => {
            let big = mode == Mode::WriteBig;
            let link = write::create(&path, big)?;
            state.writer = Some(Writer::new(big, false, link));
            state.structure = Some(Structure::empty(big));
        }
        Mode::Append => state.writer = Some(appending(e, &path, &filename)?),
        Mode::Read | Mode::ReadWrite => {}
    }
    let slot = Arc::new(Array::Character(CharacterRow::from_text(
        &state.name,
        &e.cancel,
    )?));
    let object = StructArray::from_slots(1, 1, vec![FIELD.into()], vec![slot.clone()], &e.cancel)?;
    table_mut(e).entries.push(Entry {
        key: Arc::downgrade(&slot),
        state,
    });
    Ok(Value::Container(Array::Struct(object)))
}

// ---------------------------------------------------------------------------
// Write side.

/// Layout queries answered from the pending tags of a file open for writing.
const GEOMETRY_QUERIES: [&str; 5] = [
    "computeStrip",
    "computeTile",
    "isTiled",
    "numberOfStrips",
    "numberOfTiles",
];

/// Tags that fix the layout of the image data.
const LAYOUT_TAGS: [u32; 13] = [
    256, 257, 258, 259, 266, 277, 278, 284, 317, 322, 323, 339, 530,
];

/// File position of the next-directory field of the directory at `at`.
fn next_field(big: bool, at: u64, entries: usize) -> u64 {
    if big {
        at + 8 + 20 * entries as u64
    } else {
        at + 2 + 12 * entries as u64
    }
}

/// File position of the offset field that ends the main directory chain.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn chain_end(e: &Engine, source: &Source) -> Result<u64> {
    let mut link = if source.big { 8 } else { 4 };
    let mut at = source.first;
    let mut seen = std::collections::HashSet::new();
    while at != 0 {
        if !seen.insert(at) {
            return Err("the directory chain of the file loops back on itself".into());
        }
        if seen.len() > MAX_DIRECTORIES {
            return Err(format!(
                "the file has more than {MAX_DIRECTORIES} image directories"
            ));
        }
        if at >= source.size {
            return Err(format!("the directory offset {at} lies outside the file"));
        }
        let dir = source.ifd(e, at)?;
        link = next_field(source.big, at, dir.entries.len());
        at = dir.next;
    }
    Ok(link)
}

/// Mode 'a': a new file, or the end of the directory chain of a TIFF file.
#[cfg(not(target_arch = "wasm32"))]
fn appending(e: &Engine, path: &std::path::Path, filename: &str) -> Result<Writer> {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        let link = write::create(path, false)?;
        return Ok(Writer::new(false, false, link));
    }
    let file = std::fs::File::open(path)
        .map_err(|err| format!("unable to open file '{filename}': {err}"))?;
    let source = Source::new(file, size)?.ok_or_else(|| {
        format!(
            "'{filename}' is not a TIFF file (no TIFF or BigTIFF header); mode 'a' appends to a TIFF file"
        )
    })?;
    let link =
        chain_end(e, &source).map_err(|err| format!("unable to append to '{filename}': {err}"))?;
    Ok(Writer::new(source.big, source.big_endian, link))
}

/// Makes sure the object has a writer. Mode 'r+' starts from the tags of
/// the current directory of the file.
fn writer_ready(e: &mut Engine, i: usize, name: &str) -> Result<()> {
    let state = &table(e).entries[i].state;
    if !state.open {
        return Err("the Tiff object is closed; create it again with Tiff(filename, mode)".into());
    }
    if state.mode == Mode::Read {
        return Err(format!(
            "the file is open for reading only (mode 'r'); {name} needs a file opened with mode 'w', 'w8', 'a' or 'r+'"
        ));
    }
    if state.writer.is_some() {
        return Ok(());
    }
    let (source, dir) = reading(e, i)?;
    let state = &table(e).entries[i].state;
    if state.sub.is_some() {
        return Err(
            "changing a SubIFD is not supported; setDirectory(t, n) returns to the main image directories"
                .into(),
        );
    }
    let link = if state.index == 0 {
        if source.big { 8 } else { 4 }
    } else {
        let before = state.main[state.index - 1];
        next_field(source.big, before, source.ifd(e, before)?.entries.len())
    };
    // Every value is charged before any is copied: values of many entries
    // may share the same bytes of the file.
    let mut need = size_of::<Writer>();
    for entry in &dir.entries {
        let n = file::raw_len(entry).ok_or_else(|| {
            format!(
                "{} has a field type or a size this writer cannot copy",
                tag_label(u32::from(entry.tag))
            )
        })?;
        need = need.saturating_add(n + Writer::FIELD_BYTES);
    }
    if need > file::budget(e) {
        return Err(format!(
            "the tag values of the image directory take {need} bytes, more than the workspace memory limit leaves"
        ));
    }
    let mut w = Writer::new(source.big, source.big_endian, link);
    for entry in &dir.entries {
        let data = source.raw(e, entry)?.ok_or_else(|| {
            format!(
                "{} has a field type or a size this writer cannot copy",
                tag_label(u32::from(entry.tag))
            )
        })?;
        w.tags.insert(
            entry.tag,
            Field {
                typ: entry.typ,
                count: entry.count,
                data,
            },
        );
    }
    w.next = dir.next;
    w.loaded = true;
    // An image that has data keeps its layout.
    w.frozen = dir.get(273).is_some() || dir.get(324).is_some();
    admit(e, w.bytes())?;
    table_mut(e).entries[i].state.writer = Some(w);
    Ok(())
}

/// Mode 'r+': writes the changed directory at the end of the file, links it
/// in place of the old one and makes the written directory the current one.
fn save(e: &mut Engine, i: usize) -> Result<()> {
    let limit = file::budget(e);
    let state = &mut table_mut(e).entries[i].state;
    let Some(w) = state.writer.as_mut() else {
        return Ok(());
    };
    let path = state.path.clone();
    let (at, _) = w.directory(&path, &mut state.structure, limit)?;
    if !state.mode.reads() {
        return Ok(());
    }
    let stat = std::fs::metadata(&path).map_err(|err| format!("unable to read the file: {err}"))?;
    let file =
        std::fs::File::open(&path).map_err(|err| format!("unable to read the file: {err}"))?;
    let source = Source::new(file, stat.len())?.ok_or("the file is no longer a TIFF file")?;
    let dir = Arc::new(source.ifd(e, at)?);
    let state = &mut table_mut(e).entries[i].state;
    state.source = Some(Arc::new(source));
    let index = state.index;
    if let Some(slot) = state.main.get_mut(index) {
        *slot = at;
    }
    state.at = at;
    state.dir = Some(dir);
    state.layout = None;
    state.writer = None;
    Ok(())
}

/// The numeric identifier of a tag given by name or number.
fn tag_argument(e: &Engine, v: &Value) -> Result<u32> {
    match basic::text(e, v) {
        Some(text) => tags::tag_id(&text).ok_or_else(|| {
            format!("'{text}' is not a recognized TIFF tag name; Tiff.getTagNames() lists the names")
        }),
        None => match basic::numbers(v).as_deref() {
            Some(&[x]) if x >= 0. && x.fract() == 0. && x <= f64::from(u32::MAX) => Ok(x as u32),
            _ => Err(
                "the tag must be a tag name or a numeric tag identifier such as Tiff.TagID.ImageWidth"
                    .into(),
            ),
        },
    }
}

/// The closest fraction of two 32-bit numbers (continued fractions).
fn rational(x: f64) -> (u32, u32) {
    let limit = u64::from(u32::MAX);
    let (mut h0, mut k0, mut h1, mut k1) = (0u64, 1u64, 1u64, 0u64);
    let mut y = x;
    for _ in 0..40 {
        let a = y.floor();
        if a > u32::MAX as f64 {
            break;
        }
        let a = a as u64;
        let (Some(h2), Some(k2)) = (
            a.checked_mul(h1).and_then(|p| p.checked_add(h0)),
            a.checked_mul(k1).and_then(|p| p.checked_add(k0)),
        ) else {
            break;
        };
        if h2 > limit || k2 > limit {
            break;
        }
        (h0, k0, h1, k1) = (h1, k1, h2, k2);
        let rest = y - a as f64;
        if rest < 1e-12 || h1 as f64 / k1 as f64 == x {
            break;
        }
        y = 1. / rest;
    }
    (h1 as u32, k1.max(1) as u32)
}

/// The stored form of a tag value.
fn field_of(e: &Engine, w: &Writer, id: u32, v: &Value) -> Result<Field> {
    let label = tag_label(id);
    let whole = |limit: f64, count: Option<usize>| -> Result<Vec<f64>> {
        match basic::numbers(v) {
            Some(x)
                if !x.is_empty()
                    && count.is_none_or(|n| x.len() == n)
                    && x.iter().all(|&y| y >= 0. && y.fract() == 0. && y <= limit) =>
            {
                Ok(x)
            }
            _ => Err(match count {
                Some(1) => format!("the value of {label} must be a whole number from 0 to {limit}"),
                Some(n) => {
                    format!("the value of {label} must be {n} whole numbers from 0 to {limit}")
                }
                None => format!("the value of {label} must hold whole numbers from 0 to {limit}"),
            }),
        }
    };
    let bytes = || -> Result<Vec<u8>> {
        if let Some(text) = basic::text(e, v) {
            return Ok(text.into_bytes());
        }
        whole(255., None).map(|x| x.iter().map(|&y| y as u8).collect())
    };
    Ok(match id {
        254 | 256 | 257 | 278 | 322 | 323 => {
            w.longs(&[whole(f64::from(u32::MAX), Some(1))?[0] as u32])
        }
        259 | 262 | 263 | 266 | 274 | 277 | 284 | 296 | 317 | 332 | 334 | 531 => {
            w.shorts(&[whole(65535., Some(1))?[0] as u16])
        }
        297 | 321 | 336 | 530 => w.shorts(
            &whole(65535., Some(2))?
                .iter()
                .map(|&y| y as u16)
                .collect::<Vec<_>>(),
        ),
        258 | 280 | 281 | 338 | 339 => w.shorts(
            &whole(65535., None)?
                .iter()
                .map(|&y| y as u16)
                .collect::<Vec<_>>(),
        ),
        269 | 270 | 271 | 272 | 285 | 305 | 306 | 315 | 316 | 333 | 337 | 33432 => {
            let mut data = basic::text(e, v)
                .ok_or_else(|| format!("the value of {label} must be text"))?
                .into_bytes();
            if data.contains(&0) {
                return Err(format!("the value of {label} must not hold NUL characters"));
            }
            data.push(0);
            Field {
                typ: 2,
                count: data.len() as u64,
                data,
            }
        }
        282 | 283 | 286 | 287 | 318 | 319 | 529 | 532 => {
            let count = match id {
                318 => Some(2),
                319 | 532 => Some(6),
                529 => Some(3),
                _ => Some(1),
            };
            match basic::numbers(v) {
                Some(x)
                    if count == Some(x.len())
                        && x.iter()
                            .all(|&y| y.is_finite() && y >= 0. && y <= f64::from(u32::MAX)) =>
                {
                    w.rationals(&x.iter().map(|&y| rational(y)).collect::<Vec<_>>())
                }
                _ => {
                    return Err(format!(
                        "the value of {label} must be {} finite nonnegative number{}",
                        count.unwrap_or(1),
                        if count == Some(1) { "" } else { "s" }
                    ));
                }
            }
        }
        340 | 341 => match basic::numbers(v) {
            Some(x) if !x.is_empty() && x.iter().all(|y| y.is_finite()) => w.doubles(&x),
            _ => return Err(format!("the value of {label} must hold finite numbers")),
        },
        // ColorMap: one row per colour, red, green and blue in [0, 1].
        320 => {
            let shape = match v {
                Value::Matrix(m) | Value::Container(Array::Numeric(m)) => {
                    Some((m.rows(), m.cols(), m.data()))
                }
                _ => None,
            };
            match shape {
                Some((n, 3, x)) if n > 0 && x.iter().all(|&y| (0. ..=1.).contains(&y)) => w.shorts(
                    &x.iter()
                        .map(|&y| (y * 65535.).round() as u16)
                        .collect::<Vec<_>>(),
                ),
                _ => {
                    return Err(
                        "the value of the ColorMap tag must be an n-by-3 double matrix of values from 0 to 1"
                            .into(),
                    );
                }
            }
        }
        700 | 33723 | 34377 | 34675 => {
            let data = bytes()?;
            Field {
                typ: if id == 34675 { 7 } else { 1 },
                count: data.len() as u64,
                data,
            }
        }
        273 | 279 | 324 | 325 => {
            return Err(format!(
                "{label} is set by the write functions and cannot be set with setTag"
            ));
        }
        330 => {
            return Err(
                "writing SubIFDs is not supported yet: the SubIFD tag cannot be set".into(),
            );
        }
        _ => return Err(format!("setting {label} is not supported")),
    })
}

/// Sets one tag; returns the field it replaced, for an undo. The writer is
/// detached from the workspace meanwhile: all its bytes are charged, and
/// `held`: the bytes of fields replaced earlier and kept for an undo.
fn set_tag(e: &Engine, w: &mut Writer, id: u32, v: &Value, held: usize) -> Result<Option<Field>> {
    // Checked from the element count before field_of converts the value: a
    // double copy of it (8 bytes per element) and the stored form at once.
    let elements = match v {
        Value::Text(s) | Value::QuotedString(s) => s.len(),
        Value::Container(Array::Str(s)) if s.len() == 1 => {
            s.data()[0].as_deref().map_or(0, str::len)
        }
        _ => v.dims().iter().fold(1usize, |n, &d| n.saturating_mul(d)),
    };
    // Stored bytes per element (text: at least one per character).
    let unit = match id {
        254 | 256 | 257 | 278 | 322 | 323 => 4,
        282 | 283 | 286 | 287 | 318 | 319 | 529 | 532 | 340 | 341 => 8,
        259 | 262 | 263 | 266 | 274 | 277 | 284 | 296 | 317 | 332 | 334 | 531 => 2,
        297 | 321 | 336 | 530 | 258 | 280 | 281 | 338 | 339 | 320 => 2,
        _ => 1,
    };
    if elements.saturating_mul(unit) > file::MAX_VALUE {
        return Err(format!(
            "the value of {} takes {} bytes; a tag value holds at most {} bytes (16 MiB)",
            tag_label(id),
            elements.saturating_mul(unit),
            file::MAX_VALUE
        ));
    }
    // SMinSampleValue, SMaxSampleValue: the doubles, their bits and the
    // stored bytes, 8 each per element, are alive together.
    // Short-vector tags (258, 280, 281, 338, 339): whole() Vec<f64> (8),
    // Vec<u16> (2) and stored bytes (2), 12 per element, are alive together.
    let live = if matches!(id, 340 | 341) {
        24
    } else if matches!(id, 258 | 280 | 281 | 338 | 339) {
        12
    } else {
        8 + unit
    };
    // Only a layout tag of a writer with image data compares its old and
    // new values: 8 bytes per old value (the new ones are within `live`).
    let snapshot = layout_snapshot_bytes(w, id);
    admit(
        e,
        w.bytes()
            .saturating_add(held)
            .saturating_add(snapshot)
            .saturating_add(elements.saturating_mul(live)),
    )?;
    let field = field_of(e, w, id, v)?;
    if field.data.len() > file::MAX_VALUE {
        return Err(format!(
            "the value of {} takes {} bytes; a tag value holds at most {} bytes (16 MiB)",
            tag_label(id),
            field.data.len(),
            file::MAX_VALUE
        ));
    }
    let tag = id as u16;
    // Layout values as they apply, defaults included.
    let layout = |w: &Writer| {
        w.numbers(tag)
            .or_else(|| w.layout_value(tag).map(|x| vec![x]))
    };
    let fixed = w.frozen && LAYOUT_TAGS.contains(&id);
    let before = if fixed { layout(w) } else { None };
    let old = w.tags.insert(tag, field);
    let refusal = if fixed && before != layout(w) {
        Some(format!(
            "{} cannot be changed after image data has been written to the image directory",
            tag_label(id)
        ))
    } else {
        // The replaced field stays alive (returned for an undo).
        let replaced = old
            .as_ref()
            .map_or(0, |f| f.data.capacity() + Writer::FIELD_BYTES);
        admit(e, w.bytes().saturating_add(held).saturating_add(replaced)).err()
    };
    if let Some(err) = refusal {
        match old {
            Some(old) => w.tags.insert(tag, old),
            None => w.tags.remove(&tag),
        };
        return Err(err);
    }
    w.dirty = true;
    Ok(old)
}

/// Bytes `set_tag` takes to compare the old and new values of tag `id`:
/// only layout tags of a writer with image data are compared.
fn layout_snapshot_bytes(w: &Writer, id: u32) -> usize {
    if w.frozen && LAYOUT_TAGS.contains(&id) {
        w.tags
            .get(&(id as u16))
            .map_or(8, |f| f.data.len().saturating_mul(8).max(8))
    } else {
        0
    }
}

/// Image data as the samples of a write.
fn samples(v: &Value) -> Result<Samples<'_>> {
    fn make<'a>(
        class: &'static str,
        dims: &[usize],
        size: usize,
        raw: &'a [u8],
    ) -> Result<Samples<'a>> {
        if dims.len() > 3 {
            return Err(
                "the image data must be a matrix or an array with three dimensions (rows, columns, samples)"
                    .into(),
            );
        }
        Ok(Samples {
            class,
            h: dims[0],
            w: dims.get(1).copied().unwrap_or(1),
            c: dims.get(2).copied().unwrap_or(1),
            size,
            raw,
        })
    }
    use bytemuck::cast_slice as raw;
    match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => {
            make("double", &m.dims(), 8, raw(m.data()))
        }
        Value::Logical(l) | Value::Container(Array::Logical(l)) => {
            make("logical", &l.dims(), 1, l.data())
        }
        Value::Container(Array::Typed(t)) => {
            let d = t.dims();
            match t.data() {
                TypedData::Uint8(x) => make("uint8", &d, 1, x),
                TypedData::Int8(x) => make("int8", &d, 1, raw(&x[..])),
                TypedData::Uint16(x) => make("uint16", &d, 2, raw(&x[..])),
                TypedData::Int16(x) => make("int16", &d, 2, raw(&x[..])),
                TypedData::Uint32(x) => make("uint32", &d, 4, raw(&x[..])),
                TypedData::Int32(x) => make("int32", &d, 4, raw(&x[..])),
                TypedData::Uint64(x) => make("uint64", &d, 8, raw(&x[..])),
                TypedData::Int64(x) => make("int64", &d, 8, raw(&x[..])),
                TypedData::Single(x) => make("single", &d, 4, raw(&x[..])),
            }
        }
        _ => Err("the image data must be a numeric or logical array".into()),
    }
}

/// The class of the data must be the one BitsPerSample and SampleFormat name.
fn check_class(g: &Geometry, s: &Samples) -> Result<()> {
    let class = Writer::class(g);
    if s.class != class {
        return Err(format!(
            "the image data are {} but BitsPerSample {} with SampleFormat {} stores {class} data; convert the data or set the tags to match",
            s.class,
            g.bits,
            match g.format {
                1 => "UInt",
                2 => "Int",
                _ => "IEEEFP",
            },
        ));
    }
    Ok(())
}

fn write_side(
    e: &mut Engine,
    i: usize,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Vec<Value>> {
    writer_ready(e, i, name)?;
    let state = &mut table_mut(e).entries[i].state;
    let path = state.path.clone();
    let reads = state.mode.reads();
    let saved = state.saved;
    // While it is detached the writer is not part of the workspace: every
    // admission below charges all of its bytes.
    let mut w = state.writer.take().expect("writer_ready made the writer");
    let (had_tables, frozen, dirty) = (!w.offsets.is_empty(), w.frozen, w.dirty);
    let mut undo: Vec<(u16, Option<Field>)> = Vec::new();
    let mut warning = None;
    let mut new_saved = saved;
    let mut result = (|| -> Result<()> {
        match name {
            "setTag" => match rest {
                [tag, value] => {
                    let id = tag_argument(e, tag)?;
                    let old = set_tag(e, &mut w, id, value, 0)?;
                    undo.push((id as u16, old));
                    Ok(())
                }
                [Value::Container(Array::Struct(s))] if s.len() == 1 => {
                    // Checked as a whole: a bad field leaves the tags as they
                    // were (the undo below).
                    for (k, field) in s.field_names().iter().enumerate() {
                        let id = tags::tag_id(field).ok_or_else(|| {
                            format!(
                                "'{field}' is not a recognized TIFF tag name; Tiff.getTagNames() lists the names"
                            )
                        })?;
                        let value = match s.get(k, 0)?.as_ref() {
                            Array::Numeric(m) => Value::Matrix(m.clone()),
                            other => Value::Container(other.clone()),
                        };
                        // Replaced fields kept in the undo stay alive.
                        let held = undo
                            .iter()
                            .filter_map(|(_, old)| old.as_ref())
                            .map(|f| f.data.capacity() + Writer::FIELD_BYTES)
                            .sum::<usize>();
                        let old = set_tag(e, &mut w, id, &value, held)?;
                        undo.push((id as u16, old));
                    }
                    Ok(())
                }
                _ => Err(
                    "expected setTag(t, tagId, value) or setTag(t, tagStruct) with a 1-by-1 structure of tag names"
                        .into(),
                ),
            },
            "write" => {
                arguments(rest, 1, 1, "write(t, imageData)")?;
                let g = w.geometry()?;
                let s = samples(&rest[0])?;
                check_class(&g, &s)?;
                if (s.h, s.w, s.c) != (g.height, g.width, g.samples) {
                    return Err(format!(
                        "the image data are {}-by-{}-by-{} but the tags describe {}-by-{}-by-{} (ImageLength-by-ImageWidth-by-SamplesPerPixel)",
                        s.h, s.w, s.c, g.height, g.width, g.samples
                    ));
                }
                for index in 0..g.chunks() {
                    e.check_cancel()?;
                    let bytes = w.encode(&g, index, &s, true, room(e, &w), &e.cancel)?;
                    // The tables are made while the encoded bytes are alive.
                    let limit = room(e, &w).saturating_sub(bytes.capacity());
                    w.place(&path, &mut table_mut(e).entries[i].state.structure, &g, index, &bytes, limit)?;
                }
                Ok(())
            }
            "writeEncodedStrip" | "writeEncodedTile" => {
                let tile = name == "writeEncodedTile";
                let kind = if tile { "tile" } else { "strip" };
                arguments(rest, 2, 2, &format!("{name}(t, {kind}Number, imageData)"))?;
                let n = whole(&rest[0], &format!("the {kind} number"))?;
                let g = w.geometry()?;
                match (tile, g.tiled) {
                    (true, false) => {
                        return Err(
                            "the image is organized in strips (RowsPerStrip), not tiles; writeEncodedStrip writes it"
                                .into(),
                        );
                    }
                    (false, true) => {
                        return Err(
                            "the image is organized in tiles (TileWidth, TileLength), not strips; writeEncodedTile writes it"
                                .into(),
                        );
                    }
                    _ => {}
                }
                if n > g.chunks() {
                    return Err(format!(
                        "{kind} number {n} is out of range: the image has {} {kind}{}",
                        g.chunks(),
                        if g.chunks() == 1 { "" } else { "s" }
                    ));
                }
                let s = samples(&rest[1])?;
                check_class(&g, &s)?;
                if s.c != g.chunk_samples() {
                    return Err(format!(
                        "the {kind} data have {} sample{} per pixel but a {kind} of this image holds {}",
                        s.c,
                        if s.c == 1 { "" } else { "s" },
                        g.chunk_samples()
                    ));
                }
                let k = (n - 1) % g.per_plane();
                let (rows, cols) = if tile {
                    (g.chunk_h, g.chunk_w)
                } else {
                    (g.chunk_h.min(g.height - k * g.chunk_h), g.width)
                };
                if s.h > rows || s.w > cols {
                    warning = Some(format!(
                        "Warning: {name}: the data are {}-by-{} but {kind} {n} holds {rows}-by-{cols} pixels; the rest is not written",
                        s.h, s.w
                    ));
                }
                let bytes = w.encode(&g, n - 1, &s, false, room(e, &w), &e.cancel)?;
                // The tables are made while the encoded bytes are alive.
                let limit = room(e, &w).saturating_sub(bytes.capacity());
                w.place(&path, &mut table_mut(e).entries[i].state.structure, &g, n - 1, &bytes, limit)
            }
            "writeDirectory" => {
                arguments(rest, 0, 0, "writeDirectory(t)")?;
                if reads {
                    return Err(
                        "mode 'r+' changes the image directories a file has; rewriteDirectory(t) saves the current one, and mode 'a' adds new directories"
                            .into(),
                    );
                }
                // A directory saved by rewriteDirectory and not changed since
                // is not written twice.
                let next = match saved {
                    Some(next) if !w.dirty => next,
                    _ => {
                        let limit = room(e, &w);
                        w.directory(&path, &mut table_mut(e).entries[i].state.structure, limit)?.1
                    }
                };
                w = Writer::new(w.big, w.big_endian, next);
                new_saved = None;
                Ok(())
            }
            "rewriteDirectory" => {
                arguments(rest, 0, 0, "rewriteDirectory(t)")?;
                if !reads {
                    let limit = room(e, &w);
                    new_saved = Some(w.directory(&path, &mut table_mut(e).entries[i].state.structure, limit)?.1);
                }
                Ok(())
            }
            _ => Err(format!("'{name}' is not a method of the Tiff object")),
        }
    })();
    if result.is_ok() {
        result = admit(e, w.bytes());
    }
    if result.is_err() {
        // Nothing above the limit is kept: the tags set by this call and
        // the strip or tile tables it made are undone.
        for (tag, old) in undo.into_iter().rev() {
            match old {
                Some(old) => w.tags.insert(tag, old),
                None => w.tags.remove(&tag),
            };
        }
        if !had_tables && !w.offsets.is_empty() {
            w.offsets = Vec::new();
            w.counts = Vec::new();
            w.frozen = frozen;
        }
        w.dirty = dirty || w.dirty && had_tables;
    }
    let state = &mut table_mut(e).entries[i].state;
    state.writer = Some(w);
    state.saved = new_saved;
    result?;
    if name == "rewriteDirectory" && reads {
        // Mode 'r+': written, linked and read back as the current directory.
        save(e, i)?;
    }
    if let Some(text) = warning {
        e.emit(out, text)?;
    }
    Ok(Vec::new())
}

/// Bytes a write may take while the writer `w` is detached from the workspace.
fn room(e: &Engine, w: &Writer) -> usize {
    file::budget(e).saturating_sub(w.bytes())
}

/// numberOfStrips, numberOfTiles, computeStrip, computeTile and isTiled of
/// a file open for writing, from the tags set so far.
fn geometry_query(
    e: &mut Engine,
    i: usize,
    name: &str,
    rest: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    outputs(count, 1)?;
    let state = &table(e).entries[i].state;
    let w = state
        .writer
        .as_ref()
        .ok_or("the Tiff object has no image directory")?;
    if name == "isTiled" {
        arguments(rest, 0, 0, "isTiled(t)")?;
        return Ok(vec![truth(
            w.tags.contains_key(&322) || w.tags.contains_key(&323),
        )]);
    }
    let g = w.geometry()?;
    let tiles = matches!(name, "numberOfTiles" | "computeTile");
    match (tiles, g.tiled) {
        (true, false) => {
            return Err("the image is organized in strips (RowsPerStrip), not tiles".into());
        }
        (false, true) => {
            return Err(
                "the image is organized in tiles (TileWidth, TileLength), not strips".into(),
            );
        }
        _ => {}
    }
    let plane = |v: Option<&Value>| -> Result<usize> {
        let Some(v) = v else { return Ok(0) };
        let p = whole(v, "the plane")?;
        if p > g.samples {
            return Err(format!(
                "plane {p} is out of range: the image has {} sample{} per pixel",
                g.samples,
                if g.samples == 1 { "" } else { "s" }
            ));
        }
        Ok(if g.separate { p - 1 } else { 0 })
    };
    match name {
        "numberOfStrips" | "numberOfTiles" => {
            arguments(rest, 0, 0, "one input argument, the Tiff object")?;
            Ok(vec![number(g.chunks() as f64)])
        }
        "computeStrip" => {
            arguments(
                rest,
                1,
                2,
                "computeStrip(t, row) or computeStrip(t, row, plane)",
            )?;
            let r = whole(&rest[0], "the row")?;
            let strip = (r.min(g.height) - 1) / g.chunk_h;
            Ok(vec![number(
                (plane(rest.get(1))? * g.per_plane() + strip + 1) as f64,
            )])
        }
        _ => {
            arguments(
                rest,
                1,
                2,
                "computeTile(t, [row col]) or computeTile(t, [row col], plane)",
            )?;
            let (r, c) = match basic::numbers(&rest[0]).as_deref() {
                Some(&[r, c])
                    if [r, c]
                        .iter()
                        .all(|&x| x >= 1. && x.fract() == 0. && x <= f64::from(u32::MAX)) =>
                {
                    (r as usize, c as usize)
                }
                _ => return Err("the coordinates must be [row col], two positive integers".into()),
            };
            let tile =
                (r.min(g.height) - 1) / g.chunk_h * g.across + (c.min(g.width) - 1) / g.chunk_w;
            Ok(vec![number(
                (plane(rest.get(1))? * g.per_plane() + tile + 1) as f64,
            )])
        }
    }
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_tiffobj` of
/// `family_registry::OUTPUTS_RUN_3`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_tiffobj, profiler};
    let count = targets.len();
    // `[RGB, alpha] = readRGBAImage(t)` and the other Tiff reads (before
    // `cls_outputs`, which otherwise hijacks non-bare-variable method calls
    // whose names are not top-level help builtins).
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_tiffobj::multi_output(name)
        && image_tiffobj::has_objects(engine)
        && args
            .first()
            .is_some_and(|x| image_tiffobj::probe_safe(engine, x))
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let first = engine.function_arguments(&args[..1], None, out)?;
        if first
            .first()
            .is_some_and(|v| image_tiffobj::is_object(engine, v))
        {
            let mut values = first;
            values.extend(engine.function_arguments(&args[1..], None, out)?);
            let values = profiler::dispatch(engine, name, |engine| {
                image_tiffobj::call(engine, name, &values, count, out)
            })?;
            if values.len() < count {
                return Err("Too many output arguments.".into());
            }
            engine.charge_function_outputs(&values)?;
            return Ok(Some(values));
        }
    }
    Ok(None)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_tiffobj:2` of
/// `family_registry::OUTPUTS_RUN_4`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch_2(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, Value, image_tiffobj};
    let count = targets.len();
    // `[RGB, alpha] = t.readRGBAImage()` on a Tiff object.
    if let Expr::Index(base, args) = expression
        && count > 1
        && let Expr::Field(inner, member) = base.as_ref()
        && image_tiffobj::multi_output(member)
        && let Expr::Name(object) = inner.as_ref()
        && image_tiffobj::is_object_variable(engine, object)
        && let Some(object) = engine.array(object)
    {
        let mut values = vec![Value::from(object)];
        values.extend(engine.function_arguments(args, None, out)?);
        let values = image_tiffobj::call(engine, member, &values, count, out)?;
        if values.len() < count {
            return Err("Too many output arguments.".into());
        }
        engine.charge_function_outputs(&values)?;
        return Ok(Some(values));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_layout_tags_of_a_writer_with_data_are_snapshotted() {
        // Review 26b4 item 3: replacing a 4 MB XMP value builds no u64 copy
        // of it, image data written or not; a layout tag after a write does.
        let mut w = Writer::new(false, false, 0);
        w.tags.insert(
            700,
            Field {
                typ: 1,
                count: 4_000_000,
                data: vec![1; 4_000_000],
            },
        );
        w.tags.insert(258, w.shorts(&[8, 8, 8]));
        for frozen in [false, true] {
            w.frozen = frozen;
            assert_eq!(layout_snapshot_bytes(&w, 700), 0);
        }
        assert_eq!(layout_snapshot_bytes(&w, 258), 48);
        // FillOrder, unset: its default value.
        assert_eq!(layout_snapshot_bytes(&w, 266), 8);
        w.frozen = false;
        assert_eq!(layout_snapshot_bytes(&w, 258), 0);
    }
}
