//! VideoReader and VideoWriter as family-owned object states (ObjectState).
use super::{METHODS, Reader, WRITER_METHODS, Writer, call};
use crate::engine::objects::{
    self, ObjExtAssign, ObjExtMethod, ObjectState, PARSER_DELETED, obj_ext_any, obj_ext_deleted,
};
use crate::engine::{Engine, Execution, Value};
use crate::syntax::PathStep;
use crate::{Array, Result};

/// VideoReader: a handle whose reading position changes with each frame read.
impl ObjectState for Reader {
    fn class_name(&self) -> &'static str {
        "VideoReader"
    }
    fn bytes(&self) -> usize {
        Reader::bytes(self)
    }
    fn clone_box(&self) -> Box<dyn ObjectState> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn push_children<'a>(&'a self, pending: &mut Vec<&'a Array>) {
        pending.push(self.user.as_ref());
    }
    fn property(&self, _e: &Engine, name: &str) -> Result<Value> {
        Reader::property(self, name)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(METHODS)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(reader_method)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(reader_assign)
    }
    fn body(&self, _e: &Engine) -> String {
        Reader::body(self)
    }
}

/// VideoWriter: a handle whose file state lives behind the shared writer.
impl ObjectState for Writer {
    fn class_name(&self) -> &'static str {
        "VideoWriter"
    }
    fn bytes(&self) -> usize {
        Writer::bytes(self)
    }
    fn clone_box(&self) -> Box<dyn ObjectState> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn property(&self, _e: &Engine, name: &str) -> Result<Value> {
        Writer::property(self, name)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(WRITER_METHODS)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(writer_method)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(writer_assign)
    }
    fn body(&self, _e: &Engine) -> String {
        Writer::body(self)
    }
}

fn reader_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    _out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(reader) = obj_ext_any::<Reader>(e, id) else {
        return Ok(None);
    };
    if ["hasFrame", "readFrame", "read"].contains(&name) {
        if obj_ext_deleted(e, id) {
            return Err(PARSER_DELETED.into());
        }
        let reader = reader.clone();
        let (result, changed) = call(e, &reader, name, rest)?;
        if let Some(reader) = changed {
            objects::obj_ext_set(e, id, Box::new(reader));
        }
        return Ok(Some(Some(result)));
    }
    if matches!(name, "properties" | "fieldnames") {
        let names = reader.property_names();
        return Ok(Some(Some(e.obj_names(&names)?.into())));
    }
    if !matches!(
        name,
        "class"
            | "isa"
            | "isobject"
            | "isvalid"
            | "isstruct"
            | "iscell"
            | "isnumeric"
            | "ischar"
            | "islogical"
            | "isfloat"
            | "delete"
            | "eq"
            | "ne"
            | "isequal"
            | "disp"
            | "display"
            | "length"
            | "size"
            | "isempty"
            | "numel"
            | "ndims"
    ) {
        return Err(format!(
            "No appropriate method '{name}' for class 'VideoReader'."
        ));
    }
    Ok(None)
}

fn writer_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    _out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(writer) = obj_ext_any::<Writer>(e, id) else {
        return Ok(None);
    };
    if matches!(name, "properties" | "fieldnames") {
        let names = writer.property_names();
        return Ok(Some(Some(e.obj_names(&names)?.into())));
    }
    if matches!(name, "open" | "writeVideo" | "close" | "delete") {
        if obj_ext_deleted(e, id) {
            return Err(PARSER_DELETED.into());
        }
        let writer = writer.clone();
        let result = writer.call(e, name, rest);
        objects::obj_ext_set_bytes(e, id, writer.bytes());
        if name == "delete" && result.is_ok() {
            objects::obj_ext_delete(e, id);
        }
        return result.map(|v| Some(Some(v)));
    }
    Ok(None)
}

fn reader_assign(
    e: &mut Engine,
    id: u64,
    name: &str,
    steps: &[PathStep],
    value: Array,
    _out: &mut Execution,
) -> Result<()> {
    if steps.len() != 1 {
        return Err("VideoReader: assign the complete property value.".into());
    }
    let reader = obj_ext_any::<Reader>(e, id).ok_or(PARSER_DELETED)?;
    let changed = reader.assign(name, value)?;
    objects::obj_ext_replace(e, id, Box::new(changed))
}

fn writer_assign(
    e: &mut Engine,
    id: u64,
    name: &str,
    steps: &[PathStep],
    value: Array,
    _out: &mut Execution,
) -> Result<()> {
    if steps.len() != 1 {
        return Err("VideoWriter: assign the complete property value".into());
    }
    let writer = obj_ext_any::<Writer>(e, id).ok_or(PARSER_DELETED)?.clone();
    let result = writer.assign(name, value);
    objects::obj_ext_set_bytes(e, id, writer.bytes());
    result
}
