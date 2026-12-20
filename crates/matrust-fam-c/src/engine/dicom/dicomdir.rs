//! DICOMDIR (PS3.3 Annex F Basic Directory IOD, PS3.10 File-set) parser for `dicomCollection`.
//!
//! Walks the explicit directory record graph (`(0004,1200)` root, `(0004,1400)` next sibling,
//! `(0004,1410)` in-use flag, `(0004,1420)` lower-level entity) with strict offset validation,
//! cycle detection, record/depth/memory bounds, and cancellation polling. Fields absent from
//! directory records fall back to the referenced DICOM file's header.
use super::collection::{
    DICOMDIR_SOP_UID, FileSummary, GroupIndex, InspectResult, ScanBudget, TAG_COLUMNS,
    TAG_INSTANCE_NUMBER, TAG_MEDIA_STORAGE_SOP_CLASS_UID, TAG_MODALITY, TAG_NUMBER_OF_FRAMES,
    TAG_PATIENT_NAME, TAG_PATIENT_SEX, TAG_ROWS, TAG_SAMPLES_PER_PIXEL, TAG_SERIES_DATE,
    TAG_SERIES_DESCRIPTION, TAG_SERIES_INSTANCE_UID, TAG_SERIES_TIME, TAG_STUDY_DATE,
    TAG_STUDY_DESCRIPTION, TAG_STUDY_INSTANCE_UID, TAG_STUDY_TIME, inspect_file, is_budget_error,
    parse_dicom_datetime, retain_summary, text_cap,
};
use super::custom_dict::Dictionary;
use super::parser::{self, Backing, ElementValue, TransferSyntax, read_value};
use crate::Result;
use crate::engine::Engine;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const TAG_FIRST_ROOT_OFFSET: u32 = 0x0004_1200;
const TAG_LAST_ROOT_OFFSET: u32 = 0x0004_1202;
const TAG_DIRECTORY_RECORD_SEQ: u32 = 0x0004_1220;
const TAG_NEXT_RECORD_OFFSET: u32 = 0x0004_1400;
const TAG_RECORD_IN_USE_FLAG: u32 = 0x0004_1410;
const TAG_LOWER_LEVEL_OFFSET: u32 = 0x0004_1420;
const TAG_DIRECTORY_RECORD_TYPE: u32 = 0x0004_1430;
const TAG_REFERENCED_FILE_ID: u32 = 0x0004_1500;

const ITEM_TAG: u32 = 0xFFFE_E000;
const ITEM_END_TAG: u32 = 0xFFFE_E00D;
const SEQ_END_TAG: u32 = 0xFFFE_E0DD;
const UNDEFINED_LEN: u32 = u32::MAX;

const MAX_DIRECTORY_RECORDS: usize = 200_000;
const MAX_DIR_DEPTH: usize = 16;
const MAX_REF_FILE_ID_BYTES: usize = 256;

#[derive(Clone, Copy, Debug)]
struct ItemSpan {
    body_start: u64,
    body_end: u64,
}

#[derive(Clone, Default)]
struct DirContext {
    patient_name: Option<String>,
    patient_sex: Option<String>,
    study_date: Option<String>,
    study_time: Option<String>,
    study_desc: Option<String>,
    study_uid: Option<String>,
    series_date: Option<String>,
    series_time: Option<String>,
    modality: Option<String>,
    series_desc: Option<String>,
    series_uid: Option<String>,
}

#[derive(Default)]
struct ParsedRecord {
    next_offset: u32,
    in_use: u16,
    lower_offset: u32,
    referenced_file_id: Option<String>,
    patient_name: Option<String>,
    patient_sex: Option<String>,
    study_date: Option<String>,
    study_time: Option<String>,
    study_desc: Option<String>,
    study_uid: Option<String>,
    series_date: Option<String>,
    series_time: Option<String>,
    modality: Option<String>,
    series_desc: Option<String>,
    series_uid: Option<String>,
    rows: Option<u16>,
    cols: Option<u16>,
    channels: Option<u16>,
    frames: Option<i64>,
    instance_number: Option<i64>,
}

struct ElementHeader {
    tag: u32,
    vr: [u8; 2],
    length: u32,
}

/// Fast Part 10 meta probe: returns `Ok(true)` iff `path` is a valid Part 10 file
/// whose `MediaStorageSOPClassUID` is `1.2.840.10008.1.3.10` (Media Storage Directory).
/// Non-Part-10 or non-DICOMDIR files return `Ok(false)`. Cancellation and budget errors propagate.
pub(super) fn is_valid_dicomdir_file(
    engine: &Engine,
    path: &Path,
    budget: usize,
    cancel: &AtomicBool,
) -> Result<bool> {
    crate::dsp::check_cancel(cancel)?;
    let Ok(mut file) = File::open(path) else {
        return Ok(false);
    };
    let Ok(stat) = file.metadata() else {
        return Ok(false);
    };
    if !stat.is_file() || stat.len() < 132 {
        return Ok(false);
    }
    let mut magic = [0u8; 132];
    if file.read_exact(&mut magic).is_err() || &magic[128..132] != b"DICM" {
        return Ok(false);
    }
    let envelope = match parser::envelope_with_dictionary(
        &mut file,
        stat.len(),
        budget,
        cancel,
        engine.ext_ref::<super::custom_dict::Dictionary>(),
    ) {
        Ok(env) => env,
        Err(e) if is_budget_error(&e) || e.to_lowercase().contains("cancel") => return Err(e),
        Err(_) => return Ok(false),
    };
    let Some(meta_sop) = read_meta_sop_uid(&mut file, &envelope.meta, cancel)? else {
        return Ok(false);
    };
    Ok(meta_sop == DICOMDIR_SOP_UID)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_dicomdir(
    engine: &Engine,
    dicomdir_path: &Path,
    header_limit: u64,
    max_files: usize,
    visited: &mut usize,
    budget: &mut ScanBudget,
    seen_files: &mut HashSet<PathBuf>,
    index: &mut GroupIndex,
    groups: &mut Vec<Vec<FileSummary>>,
    skipped: &mut usize,
) -> Result<()> {
    let cancel = &engine.cancel;
    crate::dsp::check_cancel(cancel)?;
    let file = File::open(dicomdir_path)
        .map_err(|e| format!("dicomCollection: cannot open DICOMDIR: {e}"))?;
    let stat = file
        .metadata()
        .map_err(|e| format!("dicomCollection: cannot stat DICOMDIR: {e}"))?;
    if !stat.is_file() {
        return Err("dicomCollection: DICOMDIR source must be a regular file".into());
    }
    let file_len = stat.len();
    if file_len < 132 {
        return Err("dicomCollection: truncated or invalid DICOMDIR file".into());
    }
    let mut reader = BufReader::new(file);
    let dictionary = engine.ext_ref::<super::custom_dict::Dictionary>();
    let envelope = parser::envelope_with_dictionary(
        &mut reader,
        file_len,
        budget.remaining,
        cancel,
        dictionary,
    )
    .map_err(|e| {
        if is_budget_error(&e) || e.to_lowercase().contains("cancel") {
            e
        } else {
            format!("dicomCollection: invalid or truncated DICOMDIR: {e}")
        }
    })?;
    if envelope.deflated {
        return Err("dicomCollection: deflated DICOMDIR is not supported".into());
    }
    let meta_sop = read_meta_sop_uid(&mut reader, &envelope.meta, cancel)?;
    if meta_sop.as_deref() != Some(DICOMDIR_SOP_UID) {
        return Err(
            "dicomCollection: file is not a valid DICOMDIR (expected Media Storage Directory SOP Class 1.2.840.10008.1.3.10)"
                .into(),
        );
    }

    let syntax = envelope.syntax;
    reader
        .seek(SeekFrom::Start(envelope.dataset_start))
        .map_err(|e| format!("dicomCollection: truncated or unreadable DICOMDIR: {e}"))?;

    let mut pos = envelope.dataset_start;
    let mut root_utf8 = false;
    let mut first_root_offset: Option<u32> = None;
    let mut last_root_offset: Option<u32> = None;
    let mut items: HashMap<u64, ItemSpan> = HashMap::new();
    let mut has_record_seq = false;

    while pos < file_len {
        crate::dsp::check_cancel(cancel)?;
        let header = read_element_header(&mut reader, &mut pos, file_len, syntax, dictionary)?;
        match header.tag {
            parser::SPECIFIC_CHARACTER_SET => {
                if header.length == UNDEFINED_LEN || header.length > 64 {
                    return Err("dicomCollection: invalid SpecificCharacterSet in DICOMDIR".into());
                }
                let bytes =
                    read_exact_vec(&mut reader, &mut pos, header.length as usize, file_len)?;
                root_utf8 = parse_charset(&bytes)?;
            }
            TAG_FIRST_ROOT_OFFSET => {
                if header.length != 4 {
                    return Err("dicomCollection: invalid root directory offset in DICOMDIR".into());
                }
                let bytes = read_exact_arr::<4>(&mut reader, &mut pos, file_len)?;
                first_root_offset = Some(syntax.u32(bytes));
            }
            TAG_LAST_ROOT_OFFSET => {
                if header.length != 4 {
                    return Err(
                        "dicomCollection: invalid last root directory offset in DICOMDIR".into(),
                    );
                }
                let bytes = read_exact_arr::<4>(&mut reader, &mut pos, file_len)?;
                last_root_offset = Some(syntax.u32(bytes));
            }
            TAG_DIRECTORY_RECORD_SEQ => {
                has_record_seq = true;
                index_directory_sequence(
                    &mut reader,
                    &mut pos,
                    header.length,
                    file_len,
                    syntax,
                    dictionary,
                    budget,
                    cancel,
                    &mut items,
                )?;
            }
            _ => {
                skip_element_value(
                    &mut reader,
                    &mut pos,
                    &header,
                    file_len,
                    syntax,
                    dictionary,
                    0,
                    cancel,
                )?;
            }
        }
    }

    let first_offset = first_root_offset.ok_or(
        "dicomCollection: DICOMDIR missing OffsetOfTheFirstDirectoryRecordOfTheRootDirectoryEntity (0004,1200)",
    )?;
    if first_offset == 0 {
        return Ok(());
    }
    if !has_record_seq {
        return Err("dicomCollection: DICOMDIR missing DirectoryRecordSequence (0004,1220)".into());
    }
    if let Some(last) = last_root_offset
        && last != 0
        && !items.contains_key(&u64::from(last))
    {
        return Err(format!(
            "dicomCollection: DICOMDIR last root offset {last} does not point to a valid directory record"
        ));
    }

    let dicomdir_dir = dicomdir_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut visited_offsets = HashSet::new();
    let ctx = DirContext::default();
    let mut state = WalkState {
        engine,
        reader: &mut reader,
        syntax,
        root_utf8,
        dicomdir_dir,
        header_limit,
        max_files,
        visited,
        budget,
        seen_files,
        index,
        groups,
        skipped,
        items: &items,
        visited_offsets: &mut visited_offsets,
    };
    walk_entity(&mut state, u64::from(first_offset), &ctx, 0)
}

struct WalkState<'a, R> {
    engine: &'a Engine,
    reader: &'a mut R,
    syntax: TransferSyntax,
    root_utf8: bool,
    dicomdir_dir: &'a Path,
    header_limit: u64,
    max_files: usize,
    visited: &'a mut usize,
    budget: &'a mut ScanBudget,
    seen_files: &'a mut HashSet<PathBuf>,
    index: &'a mut GroupIndex,
    groups: &'a mut Vec<Vec<FileSummary>>,
    skipped: &'a mut usize,
    items: &'a HashMap<u64, ItemSpan>,
    visited_offsets: &'a mut HashSet<u64>,
}

fn walk_entity<R: Read + Seek>(
    state: &mut WalkState<'_, R>,
    start_offset: u64,
    ctx: &DirContext,
    depth: usize,
) -> Result<()> {
    let cancel = &state.engine.cancel;
    let mut current = start_offset;
    while current != 0 {
        crate::dsp::check_cancel(cancel)?;
        if !state.visited_offsets.insert(current) {
            return Err("dicomCollection: cyclic or duplicate offset in DICOMDIR".into());
        }
        let span = *state.items.get(&current).ok_or_else(|| {
            format!(
                "dicomCollection: DICOMDIR offset {current} does not point to a valid directory record"
            )
        })?;
        let rec = parse_record(
            state.reader,
            span,
            state.syntax,
            state.root_utf8,
            state.engine.ext_ref::<super::custom_dict::Dictionary>(),
            cancel,
        )?;
        if rec.in_use != 0 {
            let mut child_ctx = ctx.clone();
            if rec.patient_name.is_some() {
                child_ctx.patient_name = rec.patient_name.clone();
            }
            if rec.patient_sex.is_some() {
                child_ctx.patient_sex = rec.patient_sex.clone();
            }
            if rec.study_date.is_some() {
                child_ctx.study_date = rec.study_date.clone();
            }
            if rec.study_time.is_some() {
                child_ctx.study_time = rec.study_time.clone();
            }
            if rec.study_desc.is_some() {
                child_ctx.study_desc = rec.study_desc.clone();
            }
            if rec.study_uid.is_some() {
                child_ctx.study_uid = rec.study_uid.clone();
            }
            if rec.series_date.is_some() {
                child_ctx.series_date = rec.series_date.clone();
            }
            if rec.series_time.is_some() {
                child_ctx.series_time = rec.series_time.clone();
            }
            if rec.modality.is_some() {
                child_ctx.modality = rec.modality.clone();
            }
            if rec.series_desc.is_some() {
                child_ctx.series_desc = rec.series_desc.clone();
            }
            if rec.series_uid.is_some() {
                child_ctx.series_uid = rec.series_uid.clone();
            }

            if let Some(ref_id) = rec.referenced_file_id.as_deref() {
                let resolved = resolve_referenced_file_id(state.dicomdir_dir, ref_id)?;
                let stat = fs::metadata(&resolved).map_err(|_| {
                    format!(
                        "dicomCollection: DICOMDIR references missing file '{}'",
                        resolved.display()
                    )
                })?;
                if !stat.is_file() {
                    return Err(format!(
                        "dicomCollection: DICOMDIR reference '{}' is not a regular file",
                        resolved.display()
                    ));
                }
                if state.seen_files.insert(resolved.clone()) {
                    *state.visited += 1;
                    if *state.visited > state.max_files {
                        return Err(format!(
                            "dicomCollection: source exceeds the {}-file limit",
                            state.max_files
                        ));
                    }
                    state.budget.file(&resolved)?;
                    if let Some(summary) = build_record_summary(
                        state.engine,
                        &resolved,
                        &child_ctx,
                        &rec,
                        state.header_limit,
                        state.budget.remaining,
                        cancel,
                    )? {
                        retain_summary(summary, state.index, state.groups);
                    } else {
                        *state.skipped += 1;
                    }
                }
            }

            if rec.lower_offset != 0 {
                if depth >= MAX_DIR_DEPTH {
                    return Err("dicomCollection: DICOMDIR hierarchy exceeds maximum depth".into());
                }
                walk_entity(state, u64::from(rec.lower_offset), &child_ctx, depth + 1)?;
            }
        }
        current = u64::from(rec.next_offset);
    }
    Ok(())
}

fn resolve_referenced_file_id(base_dir: &Path, ref_id: &str) -> Result<PathBuf> {
    let trimmed = ref_id.trim();
    if trimmed.is_empty() {
        return Err("dicomCollection: empty ReferencedFileID in DICOMDIR".into());
    }
    let mut path = base_dir.to_path_buf();
    let mut count = 0usize;
    for part in trimmed.split('\\') {
        let part = part.trim();
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.contains('/')
            || part.contains('\\')
            || part.contains(':')
            || part.contains('\0')
        {
            return Err("dicomCollection: invalid ReferencedFileID path in DICOMDIR".into());
        }
        count += 1;
        if count > 32 {
            return Err("dicomCollection: ReferencedFileID path too deep in DICOMDIR".into());
        }
        path.push(part);
    }
    Ok(path)
}

#[allow(clippy::too_many_arguments)]
fn build_record_summary(
    engine: &Engine,
    resolved: &Path,
    ctx: &DirContext,
    rec: &ParsedRecord,
    header_limit: u64,
    budget: usize,
    cancel: &AtomicBool,
) -> Result<Option<FileSummary>> {
    let needs_file = ctx.patient_name.is_none()
        || ctx.patient_sex.is_none()
        || ctx.study_date.is_none()
        || ctx.study_time.is_none()
        || ctx.study_desc.is_none()
        || ctx.study_uid.is_none()
        || ctx.series_date.is_none()
        || ctx.series_time.is_none()
        || ctx.modality.is_none()
        || ctx.series_desc.is_none()
        || ctx.series_uid.is_none()
        || rec.rows.is_none()
        || rec.cols.is_none()
        || rec.channels.is_none()
        || rec.frames.is_none()
        || rec.instance_number.is_none();

    let fallback = if needs_file {
        match inspect_file(engine, resolved, header_limit, budget, cancel) {
            Ok(InspectResult::Summary(summary)) => Some(*summary),
            Ok(InspectResult::Ignored | InspectResult::DicomDir) => return Ok(None),
            Err(e) if is_budget_error(&e) || e.to_lowercase().contains("cancel") => return Err(e),
            Err(_) => {
                crate::dsp::check_cancel(cancel)?;
                return Ok(None);
            }
        }
    } else {
        None
    };

    let study_dt = match (&ctx.study_date, &ctx.study_time) {
        (Some(d), Some(t)) => parse_dicom_datetime(Some(d.as_str()), Some(t.as_str())),
        (Some(d), None) => fallback
            .as_ref()
            .map(|f| f.study_dt)
            .filter(|dt| !dt.is_nat())
            .unwrap_or_else(|| parse_dicom_datetime(Some(d.as_str()), None)),
        (None, _) => fallback
            .as_ref()
            .map(|f| f.study_dt)
            .unwrap_or(crate::datetime_array::DateTimeValue::NAT),
    };
    let series_dt = match (&ctx.series_date, &ctx.series_time) {
        (Some(d), Some(t)) => parse_dicom_datetime(Some(d.as_str()), Some(t.as_str())),
        (Some(d), None) => fallback
            .as_ref()
            .map(|f| f.series_dt)
            .filter(|dt| !dt.is_nat())
            .unwrap_or_else(|| parse_dicom_datetime(Some(d.as_str()), None)),
        (None, _) => fallback
            .as_ref()
            .map(|f| f.series_dt)
            .unwrap_or(crate::datetime_array::DateTimeValue::NAT),
    };

    let file_name = resolved
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let path_text = super::super::env_files::envx_path_text(resolved);

    Ok(Some(FileSummary {
        study_dt,
        series_dt,
        patient_name: ctx
            .patient_name
            .clone()
            .or_else(|| fallback.as_ref().map(|f| f.patient_name.clone()))
            .unwrap_or_default(),
        patient_sex: ctx
            .patient_sex
            .clone()
            .or_else(|| fallback.as_ref().map(|f| f.patient_sex.clone()))
            .unwrap_or_default(),
        modality: ctx
            .modality
            .clone()
            .or_else(|| fallback.as_ref().map(|f| f.modality.clone()))
            .unwrap_or_default(),
        study_desc: ctx
            .study_desc
            .clone()
            .or_else(|| fallback.as_ref().map(|f| f.study_desc.clone()))
            .unwrap_or_default(),
        series_desc: ctx
            .series_desc
            .clone()
            .or_else(|| fallback.as_ref().map(|f| f.series_desc.clone()))
            .unwrap_or_default(),
        study_uid: ctx
            .study_uid
            .clone()
            .or_else(|| fallback.as_ref().map(|f| f.study_uid.clone()))
            .unwrap_or_default(),
        series_uid: ctx
            .series_uid
            .clone()
            .or_else(|| fallback.as_ref().map(|f| f.series_uid.clone()))
            .unwrap_or_default(),
        rows: rec
            .rows
            .map(f64::from)
            .or_else(|| fallback.as_ref().map(|f| f.rows))
            .unwrap_or(0.0),
        cols: rec
            .cols
            .map(f64::from)
            .or_else(|| fallback.as_ref().map(|f| f.cols))
            .unwrap_or(0.0),
        channels: rec
            .channels
            .map(f64::from)
            .or_else(|| fallback.as_ref().map(|f| f.channels))
            .unwrap_or(1.0),
        frames: rec
            .frames
            .map(|f| f.max(1) as f64)
            .or_else(|| fallback.as_ref().map(|f| f.frames))
            .unwrap_or(1.0),
        instance_number: rec
            .instance_number
            .or_else(|| fallback.as_ref().map(|f| f.instance_number))
            .unwrap_or(0),
        file_name,
        path_text,
    }))
}

#[allow(clippy::too_many_arguments)]
fn index_directory_sequence<R: Read + Seek>(
    reader: &mut R,
    pos: &mut u64,
    seq_length: u32,
    file_len: u64,
    syntax: TransferSyntax,
    dictionary: &Dictionary,
    budget: &mut ScanBudget,
    cancel: &AtomicBool,
    items: &mut HashMap<u64, ItemSpan>,
) -> Result<()> {
    let undefined_seq = seq_length == UNDEFINED_LEN;
    let seq_end = if undefined_seq {
        file_len
    } else {
        pos.checked_add(u64::from(seq_length))
            .filter(|&end| end <= file_len)
            .ok_or("dicomCollection: truncated DICOMDIR DirectoryRecordSequence")?
    };

    while *pos < seq_end {
        crate::dsp::check_cancel(cancel)?;
        let item_offset = *pos;
        let item_header = read_element_header(reader, pos, seq_end, syntax, dictionary)?;
        if item_header.tag == SEQ_END_TAG && undefined_seq && item_header.length == 0 {
            return Ok(());
        }
        if item_header.tag != ITEM_TAG {
            return Err("dicomCollection: invalid item tag in DICOMDIR sequence".into());
        }
        if items.len() >= MAX_DIRECTORY_RECORDS {
            return Err(format!(
                "dicomCollection: DICOMDIR exceeds the {MAX_DIRECTORY_RECORDS}-record limit"
            ));
        }
        budget.charge(64)?;
        let body_start = *pos;
        let body_end = if item_header.length == UNDEFINED_LEN {
            skip_undefined_item(reader, pos, seq_end, syntax, dictionary, 0, cancel)?
        } else {
            let end = body_start
                .checked_add(u64::from(item_header.length))
                .filter(|&end| end <= seq_end)
                .ok_or("dicomCollection: truncated directory record item in DICOMDIR")?;
            reader
                .seek(SeekFrom::Start(end))
                .map_err(|e| format!("dicomCollection: truncated or unreadable DICOMDIR: {e}"))?;
            *pos = end;
            end
        };
        items.insert(
            item_offset,
            ItemSpan {
                body_start,
                body_end,
            },
        );
    }
    if undefined_seq {
        return Err("dicomCollection: unterminated DirectoryRecordSequence in DICOMDIR".into());
    }
    Ok(())
}

fn parse_record<R: Read + Seek>(
    reader: &mut R,
    span: ItemSpan,
    syntax: TransferSyntax,
    root_utf8: bool,
    dictionary: &Dictionary,
    cancel: &AtomicBool,
) -> Result<ParsedRecord> {
    reader
        .seek(SeekFrom::Start(span.body_start))
        .map_err(|e| format!("dicomCollection: truncated or unreadable DICOMDIR: {e}"))?;
    let mut pos = span.body_start;
    let mut utf8 = root_utf8;
    let mut rec = ParsedRecord {
        in_use: 0xFFFF,
        ..Default::default()
    };

    while pos < span.body_end {
        crate::dsp::check_cancel(cancel)?;
        let header = read_element_header(reader, &mut pos, span.body_end, syntax, dictionary)?;
        match header.tag {
            TAG_NEXT_RECORD_OFFSET => {
                if header.length != 4 {
                    return Err(
                        "dicomCollection: invalid NextDirectoryRecord offset in DICOMDIR".into(),
                    );
                }
                let b = read_exact_arr::<4>(reader, &mut pos, span.body_end)?;
                rec.next_offset = syntax.u32(b);
            }
            TAG_RECORD_IN_USE_FLAG => {
                if header.length != 2 {
                    return Err("dicomCollection: invalid RecordInUseFlag in DICOMDIR".into());
                }
                let b = read_exact_arr::<2>(reader, &mut pos, span.body_end)?;
                rec.in_use = syntax.u16(b);
            }
            TAG_LOWER_LEVEL_OFFSET => {
                if header.length != 4 {
                    return Err(
                        "dicomCollection: invalid LowerLevelDirectoryEntity offset in DICOMDIR"
                            .into(),
                    );
                }
                let b = read_exact_arr::<4>(reader, &mut pos, span.body_end)?;
                rec.lower_offset = syntax.u32(b);
            }
            TAG_DIRECTORY_RECORD_TYPE => {
                if header.length == UNDEFINED_LEN || header.length > 64 {
                    return Err("dicomCollection: invalid DirectoryRecordType in DICOMDIR".into());
                }
                let _ = read_exact_vec(reader, &mut pos, header.length as usize, span.body_end)?;
            }
            TAG_REFERENCED_FILE_ID => {
                if header.length == UNDEFINED_LEN || header.length as usize > MAX_REF_FILE_ID_BYTES
                {
                    return Err(
                        "dicomCollection: invalid ReferencedFileID length in DICOMDIR".into(),
                    );
                }
                let bytes =
                    read_exact_vec(reader, &mut pos, header.length as usize, span.body_end)?;
                let text = super::decode(&bytes, false, header.vr)?;
                if !text.is_empty() {
                    rec.referenced_file_id = Some(text);
                }
            }
            parser::SPECIFIC_CHARACTER_SET => {
                if header.length == UNDEFINED_LEN || header.length > 64 {
                    return Err("dicomCollection: invalid SpecificCharacterSet in DICOMDIR".into());
                }
                let bytes =
                    read_exact_vec(reader, &mut pos, header.length as usize, span.body_end)?;
                utf8 = parse_charset(&bytes)?;
            }
            TAG_STUDY_DATE => {
                rec.study_date = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_STUDY_TIME => {
                rec.study_time = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_SERIES_DATE => {
                rec.series_date = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_SERIES_TIME => {
                rec.series_time = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_MODALITY => {
                rec.modality = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_STUDY_DESCRIPTION => {
                rec.study_desc = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_SERIES_DESCRIPTION => {
                rec.series_desc = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_PATIENT_NAME => {
                rec.patient_name =
                    read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_PATIENT_SEX => {
                rec.patient_sex = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_STUDY_INSTANCE_UID => {
                rec.study_uid = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_SERIES_INSTANCE_UID => {
                rec.series_uid = read_capped_text(reader, &mut pos, &header, span.body_end, utf8)?;
            }
            TAG_ROWS => {
                rec.rows = read_u16_value(reader, &mut pos, &header, span.body_end, syntax)?;
            }
            TAG_COLUMNS => {
                rec.cols = read_u16_value(reader, &mut pos, &header, span.body_end, syntax)?;
            }
            TAG_SAMPLES_PER_PIXEL => {
                rec.channels = read_u16_value(reader, &mut pos, &header, span.body_end, syntax)?;
            }
            TAG_NUMBER_OF_FRAMES => {
                rec.frames = read_is_value(reader, &mut pos, &header, span.body_end)?;
            }
            TAG_INSTANCE_NUMBER => {
                rec.instance_number = read_is_value(reader, &mut pos, &header, span.body_end)?;
            }
            _ => {
                skip_element_value(
                    reader,
                    &mut pos,
                    &header,
                    span.body_end,
                    syntax,
                    dictionary,
                    0,
                    cancel,
                )?;
            }
        }
    }
    Ok(rec)
}

fn read_meta_sop_uid<R: Read + Seek>(
    reader: &mut R,
    meta: &parser::Dataset,
    cancel: &AtomicBool,
) -> Result<Option<String>> {
    let Some(elem) = meta
        .elements
        .iter()
        .find(|e| e.tag == TAG_MEDIA_STORAGE_SOP_CLASS_UID)
    else {
        return Ok(None);
    };
    let ElementValue::Primitive(range) = elem.value else {
        return Ok(None);
    };
    if range.length > 64 {
        return Err("dicomCollection: invalid MediaStorageSOPClassUID length in DICOMDIR".into());
    }
    let bytes = read_value(reader, range, Backing::Original, cancel)?;
    let text = super::decode(&bytes, false, elem.vr)?;
    Ok(Some(text))
}

fn parse_charset(bytes: &[u8]) -> Result<bool> {
    let charset = super::decode(bytes, false, *b"CS")?;
    match charset.as_str() {
        "" | "ISO_IR 6" => Ok(false),
        "ISO_IR 192" => Ok(true),
        _ => Err("dicomCollection: unsupported DICOM character set".into()),
    }
}

fn read_capped_text<R: Read>(
    reader: &mut R,
    pos: &mut u64,
    header: &ElementHeader,
    limit: u64,
    utf8: bool,
) -> Result<Option<String>> {
    if header.length == UNDEFINED_LEN {
        return Err("dicomCollection: undefined non-sequence length in DICOMDIR".into());
    }
    let cap = text_cap(header.tag, header.vr);
    if header.length as usize > cap {
        return Err("dicomCollection: text exceeds the retained-field limit".into());
    }
    let bytes = read_exact_vec(reader, pos, header.length as usize, limit)?;
    let text = super::decode(&bytes, utf8, header.vr)?;
    if text.len() > cap {
        return Err("dicomCollection: text exceeds the retained-field limit".into());
    }
    Ok(Some(text))
}

fn read_u16_value<R: Read>(
    reader: &mut R,
    pos: &mut u64,
    header: &ElementHeader,
    limit: u64,
    syntax: TransferSyntax,
) -> Result<Option<u16>> {
    if header.length == UNDEFINED_LEN || header.length > 64 {
        return Err("dicomCollection: invalid numeric tag length in DICOMDIR".into());
    }
    let bytes = read_exact_vec(reader, pos, header.length as usize, limit)?;
    if bytes.len() == 2 && matches!(&header.vr, b"US" | b"OW") {
        return Ok(Some(syntax.u16([bytes[0], bytes[1]])));
    }
    if bytes.len() == 2 && &header.vr == b"SS" {
        let v = syntax.u16([bytes[0], bytes[1]]) as i16;
        return Ok(u16::try_from(v).ok());
    }
    if &header.vr == b"IS"
        && let Ok(text) = super::decode(&bytes, false, *b"IS")
        && let Ok(v) = text.trim().parse::<u16>()
    {
        return Ok(Some(v));
    }
    Ok(None)
}

fn read_is_value<R: Read>(
    reader: &mut R,
    pos: &mut u64,
    header: &ElementHeader,
    limit: u64,
) -> Result<Option<i64>> {
    if header.length == UNDEFINED_LEN || header.length > 64 {
        return Err("dicomCollection: invalid IS tag length in DICOMDIR".into());
    }
    let bytes = read_exact_vec(reader, pos, header.length as usize, limit)?;
    if let Ok(text) = super::decode(&bytes, false, header.vr)
        && let Ok(v) = text.trim().parse::<i64>()
    {
        return Ok(Some(v));
    }
    Ok(None)
}

fn read_element_header<R: Read>(
    reader: &mut R,
    pos: &mut u64,
    limit: u64,
    syntax: TransferSyntax,
    dictionary: &Dictionary,
) -> Result<ElementHeader> {
    let b = read_exact_arr::<8>(reader, pos, limit)?;
    let tag = (u32::from(syntax.u16([b[0], b[1]])) << 16) | u32::from(syntax.u16([b[2], b[3]]));
    if tag >> 16 == 0xFFFE {
        return Ok(ElementHeader {
            tag,
            vr: *b"UN",
            length: syntax.u32([b[4], b[5], b[6], b[7]]),
        });
    }
    let (vr, length) = if syntax == TransferSyntax::ImplicitLittle {
        (
            dictionary
                .lookup(tag)
                .map_or(*b"UN", |entry| entry.implicit_vr(tag, 0)),
            syntax.u32([b[4], b[5], b[6], b[7]]),
        )
    } else {
        let vr = [b[4], b[5]];
        let long = matches!(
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
        );
        let length = if long {
            if b[6..8] != [0, 0] {
                return Err("dicomCollection: invalid explicit VR header in DICOMDIR".into());
            }
            syntax.u32(read_exact_arr::<4>(reader, pos, limit)?)
        } else {
            u32::from(syntax.u16([b[6], b[7]]))
        };
        (vr, length)
    };
    if length != UNDEFINED_LEN && length % 2 != 0 {
        return Err("dicomCollection: odd DICOM value length in DICOMDIR".into());
    }
    Ok(ElementHeader { tag, vr, length })
}

#[allow(clippy::too_many_arguments)]
fn skip_element_value<R: Read + Seek>(
    reader: &mut R,
    pos: &mut u64,
    header: &ElementHeader,
    limit: u64,
    syntax: TransferSyntax,
    dictionary: &Dictionary,
    depth: usize,
    cancel: &AtomicBool,
) -> Result<()> {
    if header.length != UNDEFINED_LEN {
        let end = pos
            .checked_add(u64::from(header.length))
            .filter(|&end| end <= limit)
            .ok_or("dicomCollection: truncated element value in DICOMDIR")?;
        reader
            .seek(SeekFrom::Start(end))
            .map_err(|e| format!("dicomCollection: truncated or unreadable DICOMDIR: {e}"))?;
        *pos = end;
        return Ok(());
    }
    if header.vr != *b"SQ" {
        return Err("dicomCollection: undefined non-sequence length in DICOMDIR".into());
    }
    if depth >= parser::MAX_DEPTH {
        return Err("dicomCollection: sequence nesting exceeds 32 levels in DICOMDIR".into());
    }
    while *pos < limit {
        crate::dsp::check_cancel(cancel)?;
        let item_header = read_element_header(reader, pos, limit, syntax, dictionary)?;
        if item_header.tag == SEQ_END_TAG && item_header.length == 0 {
            return Ok(());
        }
        if item_header.tag != ITEM_TAG {
            return Err("dicomCollection: invalid nested sequence item in DICOMDIR".into());
        }
        if item_header.length == UNDEFINED_LEN {
            skip_undefined_item(reader, pos, limit, syntax, dictionary, depth + 1, cancel)?;
        } else {
            let end = pos
                .checked_add(u64::from(item_header.length))
                .filter(|&end| end <= limit)
                .ok_or("dicomCollection: truncated nested item in DICOMDIR")?;
            reader
                .seek(SeekFrom::Start(end))
                .map_err(|e| format!("dicomCollection: truncated or unreadable DICOMDIR: {e}"))?;
            *pos = end;
        }
    }
    Err("dicomCollection: unterminated undefined-length sequence in DICOMDIR".into())
}

fn skip_undefined_item<R: Read + Seek>(
    reader: &mut R,
    pos: &mut u64,
    limit: u64,
    syntax: TransferSyntax,
    dictionary: &Dictionary,
    depth: usize,
    cancel: &AtomicBool,
) -> Result<u64> {
    if depth >= parser::MAX_DEPTH {
        return Err("dicomCollection: sequence nesting exceeds 32 levels in DICOMDIR".into());
    }
    while *pos < limit {
        crate::dsp::check_cancel(cancel)?;
        let elem_start = *pos;
        let header = read_element_header(reader, pos, limit, syntax, dictionary)?;
        if header.tag == ITEM_END_TAG && header.length == 0 {
            return Ok(elem_start);
        }
        skip_element_value(
            reader, pos, &header, limit, syntax, dictionary, depth, cancel,
        )?;
    }
    Err("dicomCollection: unterminated undefined-length item in DICOMDIR".into())
}

fn read_exact_arr<const N: usize>(
    reader: &mut impl Read,
    pos: &mut u64,
    limit: u64,
) -> Result<[u8; N]> {
    let end = pos
        .checked_add(N as u64)
        .filter(|&end| end <= limit)
        .ok_or("dicomCollection: truncated DICOMDIR file")?;
    let mut buf = [0u8; N];
    reader
        .read_exact(&mut buf)
        .map_err(|_| "dicomCollection: truncated DICOMDIR file")?;
    *pos = end;
    Ok(buf)
}

fn read_exact_vec(
    reader: &mut impl Read,
    pos: &mut u64,
    len: usize,
    limit: u64,
) -> Result<Vec<u8>> {
    let end = pos
        .checked_add(len as u64)
        .filter(|&end| end <= limit)
        .ok_or("dicomCollection: truncated DICOMDIR file")?;
    let mut buf = vec![0u8; len];
    reader
        .read_exact(&mut buf)
        .map_err(|_| "dicomCollection: truncated DICOMDIR file")?;
    *pos = end;
    Ok(buf)
}
