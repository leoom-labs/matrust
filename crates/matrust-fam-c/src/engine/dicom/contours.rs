//! `dicomContours`: DICOM-RT Structure Set (RTSTRUCT) ROI contour value object
//! with `ROIs` table property and methods `addContour`, `deleteContour`,
//! `convertToInfo`, and `plotContour`. Format facts from DICOM PS3.3 C.8.8.5
//! (Structure Set Module), C.8.8.6 (ROI Contour Module) and C.8.8.8
//! (RT ROI Observations Module).
use crate::engine::{Engine, Execution, Value};
use crate::syntax::{Expr, PathStep};
use crate::table_array::{TableArray, TableParts};
use crate::{
    Array, CellArray, CharacterRow, LogicalMatrix, Matrix, Result, StringArray, StructArray,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub(in crate::engine) const CLASS_NAME: &str = "dicomContours";
pub(in crate::engine) const PROPERTIES: [&str; 1] = ["ROIs"];
pub(in crate::engine) const METHODS: [&str; 4] = [
    "addContour",
    "deleteContour",
    "convertToInfo",
    "plotContour",
];

const RTSTRUCT_SOP_CLASS_UID: &str = "1.2.840.10008.5.1.4.1.1.481.3";

const DEFAULT_COLORS: [[f64; 3]; 7] = [
    [255.0, 0.0, 0.0],
    [0.0, 255.0, 0.0],
    [0.0, 0.0, 255.0],
    [255.0, 255.0, 0.0],
    [255.0, 0.0, 255.0],
    [0.0, 255.0, 255.0],
    [255.0, 128.0, 0.0],
];

#[derive(Clone, Debug, PartialEq)]
pub(in crate::engine) struct ContourSlice {
    pub geometric_type: String,
    pub points: Vec<[f64; 3]>,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::engine) struct RoiEntry {
    pub number: i64,
    pub name: String,
    pub contours: Vec<ContourSlice>,
    pub color: [f64; 3],
    pub ref_for_uid: Option<String>,
    pub generation_algorithm: Option<String>,
}

#[derive(Clone, Debug)]
pub(in crate::engine) struct DicomContours {
    pub rois: Vec<RoiEntry>,
    // Edits only append or remove whole ROIs. Only this prefix can inherit
    // source metadata, even when a deleted ROI number is used again.
    imported_len: usize,
    pub rois_table: TableArray,
    pub base_info: StructArray,
}

impl PartialEq for DicomContours {
    fn eq(&self, other: &Self) -> bool {
        self.rois == other.rois
    }
}

impl DicomContours {
    pub(in crate::engine) fn class(&self) -> &'static str {
        CLASS_NAME
    }

    pub(in crate::engine) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.rois_table.bytes()
            + self.base_info.bytes()
            + self.rois.len() * std::mem::size_of::<RoiEntry>()
    }
}

pub(in crate::engine) fn contours_of(e: &Engine, v: &Value) -> Option<Arc<DicomContours>> {
    if !e.obj_live() {
        return None;
    }
    dicom_contours_value(e, v)
}

pub(in crate::engine) fn new_object(e: &mut Engine, c: DicomContours) -> Result<Value> {
    dicom_contours_new(e, c)
}

/// Constructor: `rt = dicomContours(info)`.
pub(in crate::engine) fn construct(e: &mut Engine, args: &[Value]) -> Result<Value> {
    if args.is_empty() {
        return Err("dicomContours: Not enough input arguments.".into());
    }
    if args.len() > 1 {
        return Err("dicomContours: Too many input arguments.".into());
    }
    let Value::Container(Array::Struct(info)) = &args[0] else {
        return Err(
            "dicomContours: input must be a scalar DICOM metadata struct from dicominfo".into(),
        );
    };
    if info.len() != 1 {
        return Err("dicomContours: input must be a scalar DICOM metadata struct".into());
    }
    let cancel = &e.cancel;
    crate::dsp::check_cancel(cancel)?;

    // Parse StructureSetROISequence (3006,0020) for ROI metadata.
    let mut ss_meta: BTreeMap<i64, (String, Option<String>, Option<String>)> = BTreeMap::new();
    let mut ss_order: Vec<i64> = Vec::new();
    if let Some(ss_seq) = field_struct(info, "StructureSetROISequence") {
        for item in sequence_items(ss_seq)? {
            crate::dsp::check_cancel(cancel)?;
            let Some(num) = field_i64(item, "ROINumber") else {
                continue;
            };
            let name = field_text(item, "ROIName", cancel).unwrap_or_default();
            let ref_for = field_text(item, "ReferencedFrameOfReferenceUID", cancel);
            let gen_alg = field_text(item, "ROIGenerationAlgorithm", cancel);
            ss_order.push(num);
            ss_meta.insert(num, (name, ref_for, gen_alg));
        }
    }

    // Parse ROIContourSequence (3006,0039) for contours and display colors.
    let mut rc_map: BTreeMap<i64, ([f64; 3], Vec<ContourSlice>)> = BTreeMap::new();
    let mut rc_order: Vec<i64> = Vec::new();
    if let Some(rc_seq) = field_struct(info, "ROIContourSequence") {
        for (idx, item) in sequence_items(rc_seq)?.into_iter().enumerate() {
            crate::dsp::check_cancel(cancel)?;
            let Some(num) = field_i64(item, "ReferencedROINumber") else {
                continue;
            };
            let color = field_f64_vec(item, "ROIDisplayColor")
                .and_then(|v| {
                    if v.len() >= 3 {
                        Some([v[0], v[1], v[2]])
                    } else {
                        None
                    }
                })
                .unwrap_or(DEFAULT_COLORS[idx % DEFAULT_COLORS.len()]);

            let mut contours = Vec::new();
            if let Some(c_seq) = field_struct(item, "ContourSequence") {
                for c_item in sequence_items(c_seq)? {
                    crate::dsp::check_cancel(cancel)?;
                    let gtype = field_text(c_item, "ContourGeometricType", cancel)
                        .unwrap_or_else(|| "CLOSED_PLANAR".to_owned());
                    let data = field_f64_vec(c_item, "ContourData").unwrap_or_default();
                    if !data.len().is_multiple_of(3) {
                        return Err(format!(
                            "dicomContours: ContourData length ({}) for ROI {num} must be a multiple of 3",
                            data.len()
                        ));
                    }
                    let mut points = Vec::with_capacity(data.len() / 3);
                    for chunk in data.as_chunks::<3>().0 {
                        points.push([chunk[0], chunk[1], chunk[2]]);
                    }
                    contours.push(ContourSlice {
                        geometric_type: gtype,
                        points,
                    });
                }
            }
            rc_order.push(num);
            rc_map.insert(num, (color, contours));
        }
    }

    if ss_meta.is_empty() && rc_map.is_empty() {
        return Err(
            "dicomContours: metadata struct does not contain StructureSetROISequence or ROIContourSequence"
                .into(),
        );
    }

    // Preserve ROI order from ROIContourSequence (or StructureSetROISequence if RC is empty).
    let mut ordered_nums: Vec<i64> = Vec::new();
    for num in rc_order.into_iter().chain(ss_order) {
        if !ordered_nums.contains(&num) {
            ordered_nums.push(num);
        }
    }

    let mut rois = Vec::with_capacity(ordered_nums.len());
    for (idx, num) in ordered_nums.into_iter().enumerate() {
        let (name, ref_for_uid, generation_algorithm) = ss_meta
            .remove(&num)
            .unwrap_or_else(|| (format!("ROI_{num}"), None, None));
        let (color, contours) = rc_map
            .remove(&num)
            .unwrap_or_else(|| (DEFAULT_COLORS[idx % DEFAULT_COLORS.len()], Vec::new()));
        rois.push(RoiEntry {
            number: num,
            name,
            contours,
            color,
            ref_for_uid,
            generation_algorithm,
        });
    }

    let rois_table = build_rois_table(&rois, cancel)?;
    let obj = DicomContours {
        imported_len: rois.len(),
        rois,
        rois_table,
        base_info: info.clone(),
    };
    new_object(e, obj)
}

/// Function-call dispatch for `addContour`, `deleteContour`, `convertToInfo`, `plotContour`.
pub(in crate::engine) fn call_method_fn(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    if name == "plotContour" {
        return plot_contour_dispatch(e, args, nargout, out);
    }
    let Some(first) = args.first() else {
        return Err(format!("{name}: Not enough input arguments."));
    };
    let Some(rt) = contours_of(e, first) else {
        return Err(format!(
            "{name}: first input must be a dicomContours object"
        ));
    };
    let rest = &args[1..];
    match name {
        "addContour" => {
            if nargout > 1 {
                return Err("Too many output arguments.".into());
            }
            let updated = add_contour(e, &rt, rest)?;
            Ok(vec![new_object(e, updated)?])
        }
        "deleteContour" => {
            if nargout > 1 {
                return Err("Too many output arguments.".into());
            }
            let updated = delete_contour(e, &rt, rest)?;
            Ok(vec![new_object(e, updated)?])
        }
        "convertToInfo" => {
            if nargout > 1 {
                return Err("Too many output arguments.".into());
            }
            if !rest.is_empty() {
                return Err("convertToInfo: Too many input arguments.".into());
            }
            let info = convert_to_info(&rt, &e.cancel)?;
            Ok(vec![info])
        }
        _ => Err(format!(
            "Unsupported method '{name}' for class '{CLASS_NAME}'"
        )),
    }
}

/// Method calls dispatched via `objects.rs` (`class(rt)`, `isa`, `properties`, `methods`, etc.).
pub(in crate::engine) fn object_method(
    e: &mut Engine,
    c: &DicomContours,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let vals = method_impl(e, c, name, rest, 1, out)?;
    Ok(vals.map(|mut v| {
        if v.is_empty() {
            Value::Void
        } else {
            v.swap_remove(0)
        }
    }))
}

fn method_impl(
    e: &mut Engine,
    c: &DicomContours,
    name: &str,
    rest: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    e.check_cancel()?;
    let one = |v: Value| Ok(Some(vec![v]));
    let text_rest = |e: &Engine, what: &str| -> Result<String> {
        match rest {
            [v] => value_to_text(e, v).ok_or_else(|| format!("{name}: {what} must be text")),
            [] => Err("Not enough input arguments.".into()),
            _ => Err("Too many input arguments.".into()),
        }
    };
    match name {
        "class" if rest.is_empty() => return one(Value::Text(CLASS_NAME.into())),
        "isa" => {
            let kind = text_rest(e, "the class name")?;
            return one(Value::Logical(LogicalMatrix::scalar(kind == CLASS_NAME)));
        }
        "isobject" if rest.is_empty() => return one(Value::Logical(LogicalMatrix::scalar(true))),
        "isstruct" | "iscell" | "isnumeric" | "ischar" | "islogical" | "isfloat"
            if rest.is_empty() =>
        {
            return one(Value::Logical(LogicalMatrix::scalar(false)));
        }
        "properties" | "fieldnames" | "methods" => {
            if !rest.is_empty() {
                return Err("Too many input arguments.".into());
            }
            let names: &[&str] = if name == "methods" {
                &METHODS
            } else {
                &PROPERTIES
            };
            if nargout == 0 && name != "fieldnames" {
                let title = if name == "methods" {
                    format!("Methods for class {CLASS_NAME}")
                } else {
                    format!("Properties for class {CLASS_NAME}")
                };
                listing(e, out, title, names)?;
                return Ok(Some(Vec::new()));
            }
            return one(names_cell(e, names)?);
        }
        "isprop" => {
            let prop = text_rest(e, "the property name")?;
            return one(Value::Logical(LogicalMatrix::scalar(
                PROPERTIES.contains(&prop.as_str()),
            )));
        }
        "ismethod" => {
            let m = text_rest(e, "the method name")?;
            return one(Value::Logical(LogicalMatrix::scalar(
                METHODS.contains(&m.as_str()),
            )));
        }
        "isequal" => {
            if rest.is_empty() {
                return Err("Not enough input arguments.".into());
            }
            let equal = rest
                .iter()
                .all(|v| contours_of(e, v).is_some_and(|o| *o == *c));
            return one(Value::Logical(LogicalMatrix::scalar(equal)));
        }
        "addContour" => {
            let updated = add_contour(e, c, rest)?;
            return one(new_object(e, updated)?);
        }
        "deleteContour" => {
            let updated = delete_contour(e, c, rest)?;
            return one(new_object(e, updated)?);
        }
        "convertToInfo" => {
            if !rest.is_empty() {
                return Err("convertToInfo: Too many input arguments.".into());
            }
            return one(convert_to_info(c, &e.cancel)?);
        }
        "plotContour" => {
            let res = plot_contour_with_obj(e, c, None, rest, nargout, out)?;
            return Ok(Some(res));
        }
        _ => {}
    }
    Ok(None)
}

/// Dot access `rt.ROIs`, `rt.ROIs(1,:)`, `rt.addContour(...)`, etc.
pub(in crate::engine) fn member(
    e: &mut Engine,
    c: &DicomContours,
    name: &str,
    args: Option<&[Expr]>,
    out: &mut Execution,
) -> Result<Value> {
    if METHODS.contains(&name) {
        let rest = match args {
            Some(args) => e.function_arguments(args, None, out)?,
            None => Vec::new(),
        };
        let value = method_impl(e, c, name, &rest, 1, out)?;
        return Ok(value
            .and_then(|mut v| (!v.is_empty()).then(|| v.swap_remove(0)))
            .unwrap_or(Value::Void));
    }
    let value = property(c, name)?;
    match args {
        Some(args) if !args.is_empty() => e.index_value(value, args, out),
        _ => Ok(value),
    }
}

pub(in crate::engine) fn property(c: &DicomContours, name: &str) -> Result<Value> {
    if name == "ROIs" {
        Ok(Value::Container(Array::Table(c.rois_table.clone())))
    } else {
        Err(format!(
            "Unrecognized method, property, or field '{name}' for class '{CLASS_NAME}'."
        ))
    }
}

pub(in crate::engine) fn assign(
    e: &mut Engine,
    _c: &DicomContours,
    steps: &[PathStep],
    out: &mut Execution,
) -> Result<DicomContours> {
    let name = match steps.first() {
        Some(PathStep::Field(name)) => name.clone(),
        Some(PathStep::Dynamic(expr)) => e.dynamic_field_name(expr, out)?,
        _ => {
            return Err(format!(
                "Indexing into a {CLASS_NAME} object is not supported; use addContour or deleteContour instead"
            ));
        }
    };
    if PROPERTIES.contains(&name.as_str()) {
        Err(format!(
            "Unable to set the '{name}' property of class '{CLASS_NAME}' because it is read-only."
        ))
    } else {
        Err(format!(
            "Unrecognized property '{name}' for class '{CLASS_NAME}'."
        ))
    }
}

pub(in crate::engine) fn body(_e: &Engine, c: &DicomContours) -> String {
    format!(
        "  {CLASS_NAME} with properties:\n\n    ROIs: [{}x5 table]\n",
        c.rois.len()
    )
}

fn add_contour(e: &Engine, c: &DicomContours, args: &[Value]) -> Result<DicomContours> {
    if args.len() < 4 {
        return Err(
            "addContour: expected (rt, num, name, contourData, geometricType[, color])".into(),
        );
    }
    if args.len() > 5 {
        return Err("addContour: Too many input arguments.".into());
    }
    let num_f = value_to_scalar(&args[0])
        .ok_or("addContour: ROI number must be a positive integer scalar")?;
    if !num_f.is_finite() || num_f.fract() != 0.0 || num_f < 1.0 || num_f > i32::MAX as f64 {
        return Err("addContour: ROI number must be a positive integer scalar".into());
    }
    let num = num_f as i64;
    if c.rois.iter().any(|r| r.number == num) {
        return Err(format!(
            "addContour: ROI number {num} already exists in ROIs"
        ));
    }

    let roi_name = value_to_text(e, &args[1])
        .ok_or("addContour: ROI name must be a character vector or string scalar")?;

    let point_sets = parse_contour_data(e, &args[2])?;
    let gtypes = parse_geometric_types(e, &args[3], point_sets.len())?;

    let color = if let Some(col_val) = args.get(4) {
        parse_color(col_val)?
    } else {
        DEFAULT_COLORS[c.rois.len() % DEFAULT_COLORS.len()]
    };

    let mut contours = Vec::with_capacity(point_sets.len());
    for (pts, gt) in point_sets.into_iter().zip(gtypes) {
        contours.push(ContourSlice {
            geometric_type: gt,
            points: pts,
        });
    }

    let ref_for_uid = field_text(&c.base_info, "FrameOfReferenceUID", &e.cancel)
        .or_else(|| c.rois.first().and_then(|r| r.ref_for_uid.clone()));

    let mut rois = c.rois.clone();
    rois.push(RoiEntry {
        number: num,
        name: roi_name,
        contours,
        color,
        ref_for_uid,
        generation_algorithm: Some("MANUAL".to_owned()),
    });
    let rois_table = build_rois_table(&rois, &e.cancel)?;
    Ok(DicomContours {
        imported_len: c.imported_len,
        rois,
        rois_table,
        base_info: c.base_info.clone(),
    })
}

fn delete_contour(e: &Engine, c: &DicomContours, args: &[Value]) -> Result<DicomContours> {
    if args.is_empty() {
        return Err("deleteContour: Not enough input arguments.".into());
    }
    if args.len() > 1 {
        return Err("deleteContour: Too many input arguments.".into());
    }
    let nums_f = value_to_f64_vec(&args[0])
        .ok_or("deleteContour: ROI number must be a numeric scalar or vector")?;
    if nums_f.is_empty() {
        return Err("deleteContour: ROI number cannot be empty".into());
    }
    let mut to_delete = BTreeSet::new();
    for x in nums_f {
        if !x.is_finite() || x.fract() != 0.0 {
            return Err("deleteContour: ROI numbers must be finite integers".into());
        }
        let n = x as i64;
        if !c.rois.iter().any(|r| r.number == n) {
            return Err(format!("deleteContour: ROI number {n} not found in ROIs"));
        }
        to_delete.insert(n);
    }

    let imported_len = c.rois[..c.imported_len]
        .iter()
        .filter(|r| !to_delete.contains(&r.number))
        .count();
    let rois: Vec<RoiEntry> = c
        .rois
        .iter()
        .filter(|r| !to_delete.contains(&r.number))
        .cloned()
        .collect();
    let rois_table = build_rois_table(&rois, &e.cancel)?;
    Ok(DicomContours {
        imported_len,
        rois,
        rois_table,
        base_info: c.base_info.clone(),
    })
}

// Sequence item positions need not agree between the two modules. Resolve
// them by ROI number, using the same last-entry rule as the constructor.
fn roi_items<'a>(
    info: &'a StructArray,
    sequence: &str,
    key: &str,
    imported: &BTreeSet<i64>,
) -> Result<BTreeMap<i64, &'a StructArray>> {
    let mut items = BTreeMap::new();
    if let Some(seq) = field_struct(info, sequence) {
        for item in sequence_items(seq)? {
            if let Some(number) = field_i64(item, key)
                && imported.contains(&number)
            {
                items.insert(number, item);
            }
        }
    }
    Ok(items)
}

// Emit the canonical ROI fields (including defaults for incomplete input),
// sharing all other source fields, e.g. each slice's ContourImageSequence.
fn roi_item(
    source: Option<&StructArray>,
    mut names: Vec<String>,
    mut values: Vec<Arc<Array>>,
    cancel: &AtomicBool,
) -> Result<StructArray> {
    if let Some(source) = source {
        let generated = names.len();
        for (i, name) in source.field_names().iter().enumerate() {
            if !names[..generated].contains(name) {
                names.push(name.clone());
                values.push(source.get(i, 0)?.clone());
            }
        }
    }
    StructArray::from_slots(1, 1, names, values, cancel)
}

// Both optional relationship sequences in PS3.3 C.8.8.8 reference other
// items in this file. A deleted target must not bind to a replacement ROI.
fn retain_related(
    item: StructArray,
    sequence: &str,
    key: &str,
    retained: &BTreeSet<i64>,
    cancel: &AtomicBool,
) -> Result<StructArray> {
    let Some(seq) = field_struct(&item, sequence) else {
        return Ok(item);
    };
    let mut values = Vec::new();
    for related in sequence_items(seq)? {
        if field_i64(related, key).is_some_and(|id| retained.contains(&id)) {
            values.push(Arc::new(Array::Struct(related.clone())));
        }
    }
    if values.len() == seq.field_count() {
        return Ok(item);
    }
    if values.is_empty() {
        return item.without_field(sequence, cancel);
    }
    let names = (1..=values.len()).map(|i| format!("Item_{i}")).collect();
    let seq = StructArray::from_slots(1, 1, names, values, cancel)?;
    item.with_field(sequence, Array::Struct(seq), cancel)
}

fn convert_to_info(c: &DicomContours, cancel: &AtomicBool) -> Result<Value> {
    crate::dsp::check_cancel(cancel)?;
    let mut info = c.base_info.clone();

    // Ensure essential RTSTRUCT tags exist.
    if info.field_index("SOPClassUID").is_none() {
        info = info.with_field(
            "SOPClassUID",
            char_array(RTSTRUCT_SOP_CLASS_UID, cancel)?,
            cancel,
        )?;
    }
    if info.field_index("SOPInstanceUID").is_none() {
        let uid = super::tools::dicomuid();
        info = info.with_field("SOPInstanceUID", char_array(&uid, cancel)?, cancel)?;
    }
    if info.field_index("Modality").is_none() {
        info = info.with_field("Modality", char_array("RTSTRUCT", cancel)?, cancel)?;
    }

    let default_for_uid = field_text(&info, "FrameOfReferenceUID", cancel)
        .unwrap_or_else(|| "2.25.40000000000000000000000000000001".to_owned());
    let imported: BTreeSet<_> = c.rois[..c.imported_len].iter().map(|r| r.number).collect();

    // Build StructureSetROISequence (Item_1, Item_2, ...).
    let mut structures = roi_items(
        &c.base_info,
        "StructureSetROISequence",
        "ROINumber",
        &imported,
    )?;
    let mut ss_names = Vec::with_capacity(c.rois.len());
    let mut ss_vals = Vec::with_capacity(c.rois.len());
    for (i, roi) in c.rois.iter().enumerate() {
        crate::dsp::check_cancel(cancel)?;
        let item_names = vec![
            "ROINumber".to_owned(),
            "ReferencedFrameOfReferenceUID".to_owned(),
            "ROIName".to_owned(),
            "ROIGenerationAlgorithm".to_owned(),
        ];
        let item_vals = vec![
            Arc::new(Array::Numeric(Matrix::scalar(roi.number as f64))),
            Arc::new(char_array(
                roi.ref_for_uid.as_deref().unwrap_or(&default_for_uid),
                cancel,
            )?),
            Arc::new(char_array(&roi.name, cancel)?),
            Arc::new(char_array(
                roi.generation_algorithm.as_deref().unwrap_or("MANUAL"),
                cancel,
            )?),
        ];
        let item_struct = roi_item(
            structures.remove(&roi.number),
            item_names,
            item_vals,
            cancel,
        )?;
        ss_names.push(format!("Item_{}", i + 1));
        ss_vals.push(Arc::new(Array::Struct(item_struct)));
    }
    let ss_seq = StructArray::from_slots(1, 1, ss_names, ss_vals, cancel)?;
    info = info.with_field("StructureSetROISequence", Array::Struct(ss_seq), cancel)?;

    // Build ROIContourSequence (Item_1, Item_2, ...).
    let mut contours = roi_items(
        &c.base_info,
        "ROIContourSequence",
        "ReferencedROINumber",
        &imported,
    )?;
    let mut rc_names = Vec::with_capacity(c.rois.len());
    let mut rc_vals = Vec::with_capacity(c.rois.len());
    for (i, roi) in c.rois.iter().enumerate() {
        crate::dsp::check_cancel(cancel)?;
        let source = contours.remove(&roi.number);
        // Within an imported ROI the slice order is immutable.
        let slices = source
            .and_then(|item| field_struct(item, "ContourSequence"))
            .map(sequence_items)
            .transpose()?
            .unwrap_or_default();
        let mut c_names = Vec::with_capacity(roi.contours.len());
        let mut c_vals = Vec::with_capacity(roi.contours.len());
        for (j, contour) in roi.contours.iter().enumerate() {
            let mut flat = Vec::with_capacity(contour.points.len() * 3);
            for pt in &contour.points {
                flat.push(pt[0]);
                flat.push(pt[1]);
                flat.push(pt[2]);
            }
            let c_item_names = vec![
                "ContourGeometricType".to_owned(),
                "NumberOfContourPoints".to_owned(),
                "ContourData".to_owned(),
            ];
            let c_item_vals = vec![
                Arc::new(char_array(&contour.geometric_type, cancel)?),
                Arc::new(Array::Numeric(Matrix::scalar(contour.points.len() as f64))),
                Arc::new(Array::Numeric(Matrix::from_column_vec(
                    flat.len(),
                    1,
                    flat,
                )?)),
            ];
            let c_item = roi_item(slices.get(j).copied(), c_item_names, c_item_vals, cancel)?;
            c_names.push(format!("Item_{}", j + 1));
            c_vals.push(Arc::new(Array::Struct(c_item)));
        }
        let c_seq = StructArray::from_slots(1, 1, c_names, c_vals, cancel)?;
        let color_vec = Matrix::from_column_vec(
            3,
            1,
            vec![
                roi.color[0].round(),
                roi.color[1].round(),
                roi.color[2].round(),
            ],
        )?;
        let rc_item_names = vec![
            "ROIDisplayColor".to_owned(),
            "ContourSequence".to_owned(),
            "ReferencedROINumber".to_owned(),
        ];
        let rc_item_vals = vec![
            Arc::new(Array::Numeric(color_vec)),
            Arc::new(Array::Struct(c_seq)),
            Arc::new(Array::Numeric(Matrix::scalar(roi.number as f64))),
        ];
        let rc_item = roi_item(source, rc_item_names, rc_item_vals, cancel)?;
        rc_names.push(format!("Item_{}", i + 1));
        rc_vals.push(Arc::new(Array::Struct(rc_item)));
    }
    let rc_seq = StructArray::from_slots(1, 1, rc_names, rc_vals, cancel)?;
    info = info.with_field("ROIContourSequence", Array::Struct(rc_seq), cancel)?;

    // Keep RTROIObservationsSequence consistent if present.
    if info.field_index("RTROIObservationsSequence").is_some() {
        let mut obs_vals = Vec::with_capacity(c.rois.len());
        // Observations have their own identifiers and order. There may be
        // several observations for the same ROI. Reserve even deleted IDs
        // so a new observation cannot become the target of an old reference.
        let mut used = BTreeSet::new();
        if let Some(seq) = field_struct(&info, "RTROIObservationsSequence") {
            let mut retained = Vec::new();
            let mut retained_ids = BTreeSet::new();
            for item in sequence_items(seq)? {
                crate::dsp::check_cancel(cancel)?;
                let id = field_i64(item, "ObservationNumber");
                used.extend(id);
                if field_i64(item, "ReferencedROINumber").is_some_and(|n| imported.contains(&n)) {
                    retained_ids.extend(id);
                    retained.push(item);
                }
            }
            for item in retained {
                crate::dsp::check_cancel(cancel)?;
                let item = retain_related(
                    item.clone(),
                    "RTRelatedROISequence",
                    "ReferencedROINumber",
                    &imported,
                    cancel,
                )?;
                let item = retain_related(
                    item,
                    "RelatedRTROIObservationsSequence",
                    "ObservationNumber",
                    &retained_ids,
                    cancel,
                )?;
                obs_vals.push(Arc::new(Array::Struct(item)));
            }
        }
        let mut next = 1;
        for roi in &c.rois[c.imported_len..] {
            crate::dsp::check_cancel(cancel)?;
            while used.contains(&next) {
                next += 1;
            }
            let o_names = vec![
                "ObservationNumber".to_owned(),
                "ReferencedROINumber".to_owned(),
                "RTROIInterpretedType".to_owned(),
            ];
            let o_vals = vec![
                Arc::new(Array::Numeric(Matrix::scalar(next as f64))),
                Arc::new(Array::Numeric(Matrix::scalar(roi.number as f64))),
                Arc::new(char_array("ORGAN", cancel)?),
            ];
            let o_item = StructArray::from_slots(1, 1, o_names, o_vals, cancel)?;
            obs_vals.push(Arc::new(Array::Struct(o_item)));
            next += 1;
        }
        let obs_names = (1..=obs_vals.len()).map(|i| format!("Item_{i}")).collect();
        let obs_seq = StructArray::from_slots(1, 1, obs_names, obs_vals, cancel)?;
        info = info.with_field("RTROIObservationsSequence", Array::Struct(obs_seq), cancel)?;
    }

    Ok(Value::Container(Array::Struct(info)))
}

fn plot_contour_dispatch(
    e: &mut Engine,
    args: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    if args.is_empty() {
        return Err("plotContour: Not enough input arguments.".into());
    }
    if nargout > 1 {
        return Err("Too many output arguments.".into());
    }
    if let Some(rt) = contours_of(e, &args[0]) {
        return plot_contour_with_obj(e, &rt, None, &args[1..], nargout, out);
    }
    // plotContour(ax, rt, ...)
    if args.len() >= 2
        && is_axes_handle(e, &args[0], out)
        && let Some(rt) = contours_of(e, &args[1])
    {
        return plot_contour_with_obj(e, &rt, Some(args[0].clone()), &args[2..], nargout, out);
    }
    Err("plotContour: expected dicomContours object (optionally preceded by an axes handle)".into())
}

fn plot_contour_with_obj(
    e: &mut Engine,
    c: &DicomContours,
    mut parent: Option<Value>,
    rest: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    // Parse optional roiNums positional argument followed by optional Name/Value pairs.
    let mut selected_nums: Option<Vec<i64>> = None;
    let mut pair_start = 0usize;
    if let Some(first) = rest.first()
        && value_to_text(e, first).is_none()
    {
        let nums = value_to_f64_vec(first)
            .ok_or("plotContour: ROI numbers must be a numeric scalar or vector")?;
        let mut ids = Vec::with_capacity(nums.len());
        for x in nums {
            if !x.is_finite() || x.fract() != 0.0 {
                return Err("plotContour: ROI numbers must be finite integers".into());
            }
            let n = x as i64;
            if !c.rois.iter().any(|r| r.number == n) {
                return Err(format!("plotContour: ROI number {n} not found in ROIs"));
            }
            ids.push(n);
        }
        selected_nums = Some(ids);
        pair_start = 1;
    }

    let pairs = &rest[pair_start..];
    if !pairs.len().is_multiple_of(2) {
        return Err("plotContour: options must be name/value pairs".into());
    }
    let mut line_width: Option<f64> = None;
    for pair in pairs.as_chunks::<2>().0 {
        let key = value_to_text(e, &pair[0]).ok_or("plotContour: option name must be text")?;
        if key.eq_ignore_ascii_case("Parent") {
            if !is_axes_handle(e, &pair[1], out) {
                return Err("plotContour: Parent must be an axes handle".into());
            }
            parent = Some(pair[1].clone());
        } else if key.eq_ignore_ascii_case("LineWidth") {
            let w = value_to_scalar(&pair[1])
                .filter(|x| x.is_finite() && *x > 0.0)
                .ok_or("plotContour: LineWidth must be a positive finite scalar")?;
            line_width = Some(w);
        } else {
            return Err(format!("plotContour: unsupported option '{key}'"));
        }
    }

    let ax = match parent {
        Some(ax) => ax,
        None => e.call("gca", Vec::new(), out)?,
    };

    for roi in &c.rois {
        if let Some(ids) = &selected_nums
            && !ids.contains(&roi.number)
        {
            continue;
        }
        let rgb = [
            (roi.color[0] / 255.0).clamp(0.0, 1.0),
            (roi.color[1] / 255.0).clamp(0.0, 1.0),
            (roi.color[2] / 255.0).clamp(0.0, 1.0),
        ];
        let color_val = Value::Matrix(Matrix::from_column_vec(1, 3, rgb.to_vec())?);

        for contour in &roi.contours {
            crate::dsp::check_cancel(&e.cancel)?;
            if contour.points.is_empty() {
                continue;
            }
            let close = contour.geometric_type.eq_ignore_ascii_case("CLOSED_PLANAR")
                && contour.points.len() >= 2;
            let len = contour.points.len() + usize::from(close);
            let mut xs = Vec::with_capacity(len);
            let mut ys = Vec::with_capacity(len);
            let mut zs = Vec::with_capacity(len);
            for pt in &contour.points {
                xs.push(pt[0]);
                ys.push(pt[1]);
                zs.push(pt[2]);
            }
            if close {
                let first = contour.points[0];
                xs.push(first[0]);
                ys.push(first[1]);
                zs.push(first[2]);
            }
            let mut call_args = vec![
                Value::Matrix(Matrix::from_column_vec(len, 1, xs)?),
                Value::Matrix(Matrix::from_column_vec(len, 1, ys)?),
                Value::Matrix(Matrix::from_column_vec(len, 1, zs)?),
                Value::Text("Parent".into()),
                ax.clone(),
                Value::Text("Color".into()),
                color_val.clone(),
            ];
            if let Some(w) = line_width {
                call_args.push(Value::Text("LineWidth".into()));
                call_args.push(Value::Matrix(Matrix::scalar(w)));
            }
            if contour.geometric_type.eq_ignore_ascii_case("POINT") {
                call_args.push(Value::Text("Marker".into()));
                call_args.push(Value::Text("o".into()));
            }
            e.call("line", call_args, out)?;
        }
    }

    if nargout == 0 {
        Ok(Vec::new())
    } else {
        Ok(vec![ax])
    }
}

fn is_axes_handle(e: &mut Engine, v: &Value, out: &mut Execution) -> bool {
    matches!(v, Value::Container(Array::Graphics(_)))
        && matches!(
            e.call("get", vec![v.clone(), Value::Text("Type".into())], out),
            Ok(t) if value_to_text(e, &t).as_deref() == Some("axes")
        )
}

fn build_rois_table(rois: &[RoiEntry], cancel: &AtomicBool) -> Result<TableArray> {
    let n = rois.len();
    let mut numbers = Vec::with_capacity(n);
    let mut names = Vec::with_capacity(n);
    let mut contour_cells = Vec::with_capacity(n);
    let mut gtype_cells = Vec::with_capacity(n);
    let mut color_r = Vec::with_capacity(n);
    let mut color_g = Vec::with_capacity(n);
    let mut color_b = Vec::with_capacity(n);

    for roi in rois {
        crate::dsp::check_cancel(cancel)?;
        numbers.push(roi.number as f64);
        names.push(Some(Arc::from(roi.name.as_str())));
        color_r.push(roi.color[0]);
        color_g.push(roi.color[1]);
        color_b.push(roi.color[2]);

        let k = roi.contours.len();
        let mut slice_mats = Vec::with_capacity(k);
        let mut slice_gtypes = Vec::with_capacity(k);
        for c in &roi.contours {
            let m = c.points.len();
            let mut col_major = Vec::with_capacity(m * 3);
            for pt in &c.points {
                col_major.push(pt[0]);
            }
            for pt in &c.points {
                col_major.push(pt[1]);
            }
            for pt in &c.points {
                col_major.push(pt[2]);
            }
            let mat = Matrix::from_column_vec(m, 3, col_major)?;
            slice_mats.push(Arc::new(Array::Numeric(mat)));
            slice_gtypes.push(Some(Arc::from(c.geometric_type.as_str())));
        }
        let c_cell = if k == 0 {
            CellArray::empty(0, 1, cancel)?
        } else {
            CellArray::from_shared(k, 1, slice_mats, cancel)?
        };
        contour_cells.push(Arc::new(Array::Cell(c_cell)));
        let g_arr = StringArray::new(k, 1, slice_gtypes)?;
        gtype_cells.push(Arc::new(Array::Str(g_arr)));
    }

    let mut color_data = Vec::with_capacity(n * 3);
    color_data.extend_from_slice(&color_r);
    color_data.extend_from_slice(&color_g);
    color_data.extend_from_slice(&color_b);

    let contour_col = if n == 0 {
        Array::Cell(CellArray::empty(0, 1, cancel)?)
    } else {
        Array::Cell(CellArray::from_shared(n, 1, contour_cells, cancel)?)
    };
    let gtype_col = if n == 0 {
        Array::Cell(CellArray::empty(0, 1, cancel)?)
    } else {
        Array::Cell(CellArray::from_shared(n, 1, gtype_cells, cancel)?)
    };

    let columns = vec![
        Array::Numeric(Matrix::from_column_vec(n, 1, numbers)?),
        Array::Str(StringArray::new(n, 1, names)?),
        contour_col,
        gtype_col,
        Array::Numeric(Matrix::from_column_vec(n, 3, color_data)?),
    ];
    let parts = TableParts::new(
        vec![
            "Number".to_owned(),
            "Name".to_owned(),
            "ContourData".to_owned(),
            "GeometricType".to_owned(),
            "Color".to_owned(),
        ],
        columns,
        n,
    );
    TableArray::new(parts)
}

fn parse_contour_data(e: &Engine, v: &Value) -> Result<Vec<Vec<[f64; 3]>>> {
    match v {
        Value::Container(Array::Cell(cell)) => {
            if cell.is_empty() {
                return Err("addContour: contourData cannot be empty".into());
            }
            let mut out = Vec::with_capacity(cell.len());
            for i in 0..cell.len() {
                let item = cell.get_linear(i)?;
                out.push(array_to_points(item.as_ref())?);
            }
            Ok(out)
        }
        other => {
            let arr = other.clone().array(&e.cancel)?;
            Ok(vec![array_to_points(&arr)?])
        }
    }
}

fn array_to_points(arr: &Array) -> Result<Vec<[f64; 3]>> {
    let (rows, cols, data) = match arr {
        Array::Numeric(m) => (m.rows(), m.cols(), m.data().to_vec()),
        Array::Typed(t) => (t.rows(), t.cols(), t.to_f64_vec()?),
        _ => return Err("addContour: contourData entries must be M-by-3 numeric matrices".into()),
    };
    if cols != 3 || rows == 0 {
        return Err("addContour: contourData entries must be M-by-3 matrices with M >= 1".into());
    }
    if !data.iter().all(|x| x.is_finite()) {
        return Err("addContour: contourData coordinates must be finite".into());
    }
    let mut pts = Vec::with_capacity(rows);
    for r in 0..rows {
        pts.push([data[r], data[rows + r], data[2 * rows + r]]);
    }
    Ok(pts)
}

fn parse_geometric_types(e: &Engine, v: &Value, count: usize) -> Result<Vec<String>> {
    let raw: Vec<String> = match v {
        Value::Container(Array::Cell(cell)) => {
            let mut out = Vec::with_capacity(cell.len());
            for i in 0..cell.len() {
                let item = cell.get_linear(i)?;
                let text = array_to_text(item.as_ref(), &e.cancel)
                    .ok_or("addContour: geometricType entries must be text")?;
                out.push(text);
            }
            out
        }
        Value::Container(Array::Str(s)) => {
            let mut out = Vec::with_capacity(s.len());
            for item in s.data() {
                let text = item
                    .as_ref()
                    .ok_or("addContour: geometricType cannot contain missing strings")?;
                out.push(text.to_string());
            }
            out
        }
        other => {
            let text = value_to_text(e, other).ok_or(
                "addContour: geometricType must be a character vector, string array, or cellstr",
            )?;
            vec![text]
        }
    };

    let expanded = if raw.len() == 1 {
        vec![raw[0].clone(); count]
    } else if raw.len() == count {
        raw
    } else {
        return Err(format!(
            "addContour: geometricType must have 1 or {count} entries, got {}",
            raw.len()
        ));
    };

    let mut normalized = Vec::with_capacity(expanded.len());
    for g in expanded {
        let up = g.trim().to_ascii_uppercase();
        match up.as_str() {
            "CLOSED_PLANAR" | "OPEN_PLANAR" | "OPEN_NONPLANAR" | "POINT" => normalized.push(up),
            _ => {
                return Err(format!(
                    "addContour: invalid geometricType '{g}'; expected Closed_planar, Open_planar, Open_nonplanar, or Point"
                ));
            }
        }
    }
    Ok(normalized)
}

fn parse_color(v: &Value) -> Result<[f64; 3]> {
    let vals = value_to_f64_vec(v)
        .ok_or("addContour: color must be a 1-by-3 numeric RGB vector in [0, 255]")?;
    if vals.len() != 3
        || !vals
            .iter()
            .all(|x| x.is_finite() && *x >= 0.0 && *x <= 255.0)
    {
        return Err("addContour: color must be a 1-by-3 numeric RGB vector in [0, 255]".into());
    }
    Ok([vals[0], vals[1], vals[2]])
}

fn sequence_items(seq: &StructArray) -> Result<Vec<&StructArray>> {
    let mut items = Vec::with_capacity(seq.field_count());
    for idx in 0..seq.field_count() {
        let arr = seq.get(idx, 0)?;
        if let Array::Struct(inner) = arr.as_ref()
            && inner.len() == 1
        {
            items.push(inner);
        }
    }
    Ok(items)
}

fn field_struct<'a>(s: &'a StructArray, name: &str) -> Option<&'a StructArray> {
    let idx = s.field_index(name)?;
    let arr = s.get(idx, 0).ok()?;
    match arr.as_ref() {
        Array::Struct(inner) if inner.len() == 1 => Some(inner),
        _ => None,
    }
}

fn field_i64(s: &StructArray, name: &str) -> Option<i64> {
    let idx = s.field_index(name)?;
    let arr = s.get(idx, 0).ok()?;
    let val = match arr.as_ref() {
        Array::Numeric(m) if m.len() == 1 => m.data()[0],
        Array::Typed(t) if t.len() == 1 => t.real(0),
        _ => return None,
    };
    if val.is_finite() && val.fract() == 0.0 {
        Some(val as i64)
    } else {
        None
    }
}

fn field_f64_vec(s: &StructArray, name: &str) -> Option<Vec<f64>> {
    let idx = s.field_index(name)?;
    let arr = s.get(idx, 0).ok()?;
    match arr.as_ref() {
        Array::Numeric(m) if !m.is_empty() => Some(m.data().to_vec()),
        Array::Typed(t) if !t.is_empty() => t.to_f64_vec().ok(),
        _ => None,
    }
}

fn field_text(s: &StructArray, name: &str, cancel: &AtomicBool) -> Option<String> {
    let idx = s.field_index(name)?;
    let arr = s.get(idx, 0).ok()?;
    array_to_text(arr.as_ref(), cancel)
}

fn char_array(s: &str, cancel: &AtomicBool) -> Result<Array> {
    Ok(Array::Character(CharacterRow::from_units(
        s.encode_utf16().collect(),
        cancel,
    )?))
}

fn array_to_text(arr: &Array, cancel: &AtomicBool) -> Option<String> {
    match arr {
        Array::Character(c) if c.is_text_row() => c.to_utf8(cancel).ok(),
        Array::Str(s) if s.len() == 1 => s.data()[0].as_ref().map(|x| x.to_string()),
        _ => None,
    }
}

fn value_to_text(e: &Engine, v: &Value) -> Option<String> {
    match v {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(arr) => array_to_text(arr, &e.cancel),
        _ => None,
    }
}

fn value_to_scalar(v: &Value) -> Option<f64> {
    match v {
        Value::Matrix(m) if m.len() == 1 => Some(m.data()[0]),
        Value::Container(Array::Numeric(m)) if m.len() == 1 => Some(m.data()[0]),
        Value::Container(Array::Typed(t)) if t.len() == 1 => Some(t.real(0)),
        _ => None,
    }
}

fn value_to_f64_vec(v: &Value) -> Option<Vec<f64>> {
    match v {
        Value::Matrix(m) => Some(m.data().to_vec()),
        Value::Container(Array::Numeric(m)) => Some(m.data().to_vec()),
        Value::Container(Array::Typed(t)) => t.to_f64_vec().ok(),
        _ => None,
    }
}

fn names_cell(e: &Engine, names: &[&str]) -> Result<Value> {
    let items = names
        .iter()
        .map(|n| {
            CharacterRow::from_units(n.encode_utf16().collect(), &e.cancel)
                .map(|c| Arc::new(Array::Character(c)))
        })
        .collect::<Result<Vec<_>>>()?;
    let rows = items.len();
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        rows,
        usize::from(rows > 0),
        items,
        &e.cancel,
    )?)))
}

fn listing(e: &mut Engine, out: &mut Execution, title: String, names: &[&str]) -> Result<()> {
    let mut text = format!("{title}:\n");
    if !e.display.compact {
        text.insert(0, '\n');
        text.push('\n');
    }
    for n in names {
        text.push_str(&format!("    {n}\n"));
    }
    if e.display.compact {
        text.pop();
    }
    e.emit(out, text)
}

use crate::engine::objects::{
    ObjExtAssign, ObjExtMember, ObjExtMethod, ObjExtValueAssign, ObjRhs, SharedObjectState,
};

/// The dicomContours object an argument holds, if any.
pub(in crate::engine) fn dicom_contours_value(
    e: &crate::engine::Engine,
    v: &crate::engine::Value,
) -> Option<std::sync::Arc<DicomContours>> {
    crate::engine::objects::obj_ext::<std::sync::Arc<DicomContours>>(e, v).cloned()
}
/// A new dicomContours object (a fresh entry: value semantics).
pub(in crate::engine) fn dicom_contours_new(
    e: &mut crate::engine::Engine,
    x: DicomContours,
) -> crate::Result<crate::engine::Value> {
    crate::engine::objects::obj_new_ext(e, Box::new(std::sync::Arc::new(x)))
}

/// dicomContours object: value semantics.
impl SharedObjectState for DicomContours {
    fn class_name(&self) -> &'static str {
        DicomContours::class(self)
    }
    fn bytes(&self) -> usize {
        DicomContours::bytes(self)
    }
    fn equal_shared(&self, other: &Self) -> Option<bool> {
        Some(self == other)
    }
    fn property(
        &self,
        e: &crate::engine::Engine,
        name: &str,
    ) -> crate::Result<crate::engine::Value> {
        let _ = e;
        property(self, name)
    }
    fn member(&self) -> Option<ObjExtMember> {
        Some(dicom_contours_member)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(dicom_contours_method)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(dicom_contours_assign_in_place)
    }
    fn value_assign(&self) -> Option<ObjExtValueAssign> {
        Some(dicom_contours_value_assign)
    }
    fn body(&self, e: &crate::engine::Engine) -> String {
        let _ = e;
        body(e, self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(self.class_name())
    }
    fn value_class(&self) -> Option<&'static str> {
        Some(self.class_name())
    }
    fn concat_noun(&self) -> Option<String> {
        Some(format!("a {}", DicomContours::class(self)))
    }
}

fn dicom_contours_member(
    e: &mut crate::engine::Engine,
    id: u64,
    name: &str,
    args: Option<&[crate::syntax::Expr]>,
    out: &mut crate::engine::Execution,
) -> crate::Result<crate::engine::Value> {
    let x = crate::engine::objects::obj_ext_any::<std::sync::Arc<DicomContours>>(e, id)
        .cloned()
        .ok_or(crate::engine::objects::PARSER_DELETED)?;
    member(e, &x, name, args, out)
}

fn dicom_contours_method(
    e: &mut crate::engine::Engine,
    _this: &crate::engine::Value,
    id: u64,
    name: &str,
    rest: &[crate::engine::Value],
    out: &mut crate::engine::Execution,
) -> crate::Result<Option<Option<crate::engine::Value>>> {
    let Some(x) =
        crate::engine::objects::obj_ext_any::<std::sync::Arc<DicomContours>>(e, id).cloned()
    else {
        return Ok(None);
    };
    Ok(object_method(e, &x, name, rest, out)?.map(Some))
}

fn dicom_contours_assign_in_place(
    e: &mut crate::engine::Engine,
    id: u64,
    _name: &str,
    steps: &[crate::syntax::PathStep],
    _value: crate::Array,
    out: &mut crate::engine::Execution,
) -> crate::Result<()> {
    let x = crate::engine::objects::obj_ext_any::<std::sync::Arc<DicomContours>>(e, id)
        .cloned()
        .ok_or(crate::engine::objects::PARSER_DELETED)?;
    // Read-only: assign always reports the error.
    assign(e, &x, steps, out).map(|_| ())
}

fn dicom_contours_value_assign(
    e: &mut crate::engine::Engine,
    id: u64,
    steps: &[crate::syntax::PathStep],
    rhs: ObjRhs<'_>,
    out: &mut crate::engine::Execution,
) -> crate::Result<Option<crate::engine::Value>> {
    let Some(x) =
        crate::engine::objects::obj_ext_any::<std::sync::Arc<DicomContours>>(e, id).cloned()
    else {
        return Ok(None);
    };
    // Read-only value object: report before evaluating the right side.
    let changed = assign(e, &x, steps, out)?;
    match rhs {
        ObjRhs::Expr(_) => Ok(None),
        ObjRhs::Array(_) => dicom_contours_new(e, changed).map(Some),
    }
}
