//! dicomwrite(X, cmap, filename): indexed X becomes a PALETTE COLOR image with
//! 16-bit Red/Green/Blue Palette Color Lookup Tables (DICOM PS3.3 C.7.6.3.1.2,
//! C.7.6.3.1.5 descriptors, C.7.6.3.1.6 data). X holds zero-based map rows, so
//! the first mapped value is 0; 65536 entries are written as 0 (C.7.6.3.1.5).
//! Also the `status` output (MathWorks dicomwrite doc: BadAttribute,
//! MissingCondition, MissingData, SuspectAttribute cell arrays).
use super::super::parser::TransferSyntax;
use super::{Attribute, u16_bytes};
use crate::{
    Array, Result,
    typed_array::{TypedArray, TypedData},
};
use std::sync::atomic::AtomicBool;

pub(crate) const MAX_ENTRIES: usize = 65536;

/// Colormap rows in [0, 1].
pub(crate) type Palette = [[f64; 3]];

/// Palette attributes X defines; copied metadata versions are replaced.
pub(super) fn is_palette_tag(tag: u32) -> bool {
    matches!(
        tag,
        0x0028_1101..=0x0028_1103 | 0x0028_1199 | 0x0028_1201..=0x0028_1203 | 0x0028_1221..=0x0028_1223
    )
}

/// A c-by-3 numeric colormap with values in [0, 1] and 1..=65536 rows.
pub(crate) fn parse(value: &Array) -> Result<Vec<[f64; 3]>> {
    const MESSAGE: &str = "dicomwrite: cmap must be a c-by-3 numeric colormap with values in [0, 1] and 1 to 65536 rows";
    let dims = value.dims();
    if dims.len() != 2 || dims[1] != 3 || dims[0] == 0 || dims[0] > MAX_ENTRIES {
        return Err(MESSAGE.into());
    }
    let rows = dims[0];
    let at = |i: usize| -> Option<f64> {
        match value {
            Array::Numeric(m) => m.data().get(i).copied(),
            Array::Typed(t) => Some(t.real(i)),
            _ => None,
        }
    };
    let mut map = Vec::with_capacity(rows);
    for r in 0..rows {
        let mut entry = [0.; 3];
        for (c, slot) in entry.iter_mut().enumerate() {
            let v = at(c * rows + r).ok_or(MESSAGE)?;
            if !(0. ..=1.).contains(&v) {
                return Err(MESSAGE.into());
            }
            *slot = v;
        }
        map.push(entry);
    }
    Ok(map)
}

/// Every index of X must address a map row (zero-based, as rgb2ind returns).
pub(super) fn check_indices(
    pixels: &TypedArray,
    entries: usize,
    cancel: &AtomicBool,
) -> Result<()> {
    let limit = entries as i64;
    let bad = |v: i64| !(0..limit).contains(&v);
    let mut found = false;
    for start in (0..pixels.len()).step_by(1 << 16) {
        crate::dsp::check_cancel(cancel)?;
        let end = (start + (1 << 16)).min(pixels.len());
        found |= match pixels.data() {
            TypedData::Uint8(v) => v[start..end].iter().any(|&x| bad(i64::from(x))),
            TypedData::Int8(v) => v[start..end].iter().any(|&x| bad(i64::from(x))),
            TypedData::Uint16(v) => v[start..end].iter().any(|&x| bad(i64::from(x))),
            TypedData::Int16(v) => v[start..end].iter().any(|&x| bad(i64::from(x))),
            _ => true,
        };
        if found {
            return Err(format!(
                "dicomwrite: indexed X values must be zero-based rows of cmap (0..{})",
                entries - 1
            ));
        }
    }
    Ok(())
}

/// Descriptors (US, or SS for signed X: PS3.3 C.7.6.3.1.5 "US or SS" follows
/// PixelRepresentation) and OW LUT data, scaled round(v * 65535).
pub(super) fn attributes(map: &Palette, signed: bool, syntax: TransferSyntax) -> Vec<Attribute> {
    let entries = if map.len() == MAX_ENTRIES {
        0
    } else {
        map.len() as u16
    };
    let descriptor_vr = if signed { *b"SS" } else { *b"US" };
    let mut out = Vec::with_capacity(6);
    for (channel, (descriptor, data)) in [
        (0x0028_1101, 0x0028_1201),
        (0x0028_1102, 0x0028_1202),
        (0x0028_1103, 0x0028_1203),
    ]
    .into_iter()
    .enumerate()
    {
        let mut value = Vec::with_capacity(6);
        for n in [entries, 0, 16] {
            value.extend_from_slice(&u16_bytes(syntax, n));
        }
        out.push(Attribute {
            tag: descriptor,
            vr: descriptor_vr,
            value,
        });
        let mut lut = Vec::with_capacity(map.len() * 2);
        for entry in map {
            lut.extend_from_slice(&u16_bytes(syntax, (entry[channel] * 65535.).round() as u16));
        }
        out.push(Attribute {
            tag: data,
            vr: *b"OW",
            value: lut,
        });
    }
    out
}

/// `[status] = dicomwrite(...)` fields, each a list of attribute names.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) bad_attribute: Vec<String>,
    pub(crate) missing_condition: Vec<String>,
    pub(crate) missing_data: Vec<String>,
    pub(crate) suspect_attribute: Vec<String>,
}

impl Status {
    /// Union with another frame's status (separate-file multiframe writes).
    pub(crate) fn merge(&mut self, other: Status) {
        for (mine, theirs) in [
            (&mut self.bad_attribute, other.bad_attribute),
            (&mut self.missing_condition, other.missing_condition),
            (&mut self.missing_data, other.missing_data),
            (&mut self.suspect_attribute, other.suspect_attribute),
        ] {
            for name in theirs {
                if !mine.contains(&name) {
                    mine.push(name);
                }
            }
        }
    }
}
