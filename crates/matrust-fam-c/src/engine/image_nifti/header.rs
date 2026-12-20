//! NIfTI-1 (348-byte) and NIfTI-2 (540-byte) headers, field layout from the public
//! nifti1.h / nifti2.h specifications (NIfTI Data Format Working Group). Byte order is
//! detected from sizeof_hdr. Also the three coordinate methods of nifti1.h (method 1
//! "Old" pixdim scaling, method 2 quaternion qform, method 3 sform rows) and the
//! rotation-matrix-to-quaternion inverse used when writing a Qform.
use crate::{NumericClass, Result};

pub(super) const V1_SIZE: usize = 348;
pub(super) const V2_SIZE: usize = 540;
/// Header plus the 4-byte extension flag that precedes data in a .nii file.
pub(super) const V1_OFFSET: usize = V1_SIZE + 4;
pub(super) const V2_OFFSET: usize = V2_SIZE + 4;

/// 4-by-4 affine, row-major: `[x y z 1]' = A * [i j k 1]'`.
pub(super) type Mat4 = [[f64; 4]; 4];

#[derive(Clone, Debug)]
pub(super) struct Header {
    pub version: u8,
    pub big: bool,
    /// Magic "ni1"/"ni2": header and data in separate .hdr/.img files.
    pub pair: bool,
    // Analyze 7.5 leftovers, NIfTI-1 only.
    pub data_type: Vec<u8>,
    pub db_name: Vec<u8>,
    pub extents: i32,
    pub session_error: i16,
    pub regular: u8,
    pub glmax: i32,
    pub glmin: i32,
    pub dim_info: u8,
    pub dim: [i64; 8],
    pub intent_p: [f64; 3],
    pub intent_code: i32,
    pub datatype: i16,
    pub bitpix: i16,
    pub slice_start: i64,
    pub pixdim: [f64; 8],
    pub vox_offset: f64,
    pub scl_slope: f64,
    pub scl_inter: f64,
    pub slice_end: i64,
    pub slice_code: i32,
    pub xyzt_units: i32,
    pub cal_max: f64,
    pub cal_min: f64,
    pub slice_duration: f64,
    pub toffset: f64,
    pub descrip: Vec<u8>,
    pub aux_file: Vec<u8>,
    pub qform_code: i32,
    pub sform_code: i32,
    pub quatern: [f64; 3],
    pub qoffset: [f64; 3],
    pub srow: [[f64; 4]; 3],
    pub intent_name: Vec<u8>,
}

impl Header {
    /// A fresh header for `dims` voxels of `datatype`: unit pixdim, millimetres and
    /// seconds, identity sform (code 2, aligned), no qform.
    pub(super) fn new(version: u8, dims: &[usize], datatype: i16, bitpix: i16) -> Self {
        let mut dim = [1i64; 8];
        dim[0] = dims.len() as i64;
        for (i, &d) in dims.iter().enumerate() {
            dim[i + 1] = d as i64;
        }
        let mut pixdim = [1f64; 8];
        pixdim[0] = 1.;
        Self {
            version,
            big: false,
            pair: false,
            data_type: Vec::new(),
            db_name: Vec::new(),
            extents: 0,
            session_error: 0,
            regular: b'r',
            glmax: 0,
            glmin: 0,
            dim_info: 0,
            dim,
            intent_p: [0.; 3],
            intent_code: 0,
            datatype,
            bitpix,
            slice_start: 0,
            pixdim,
            vox_offset: 0.,
            scl_slope: 1.,
            scl_inter: 0.,
            slice_end: 0,
            slice_code: 0,
            xyzt_units: 2 | 8,
            cal_max: 0.,
            cal_min: 0.,
            slice_duration: 0.,
            toffset: 0.,
            descrip: Vec::new(),
            aux_file: Vec::new(),
            qform_code: 0,
            sform_code: 2,
            quatern: [0.; 3],
            qoffset: [0.; 3],
            srow: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]],
            intent_name: Vec::new(),
        }
    }

    pub(super) fn size(&self) -> usize {
        if self.version == 1 { V1_SIZE } else { V2_SIZE }
    }

    /// ImageSize: dim(2 : dim(1)+1).
    pub(super) fn image_size(&self) -> Vec<usize> {
        let n = self.dim[0].clamp(1, 7) as usize;
        self.dim[1..=n].iter().map(|&d| d as usize).collect()
    }
}

/// How one voxel is stored and what class niftiread returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Logical,
    /// None: double.
    Real(Option<NumericClass>),
    Complex64,
    Complex128,
    Rgb,
    Rgba,
}

/// NIfTI datatype code -> (storage kind, MATLAB class name, bytes per voxel, bitpix).
pub(super) fn datatype(code: i16) -> Option<(Kind, &'static str, usize, i16)> {
    use NumericClass as C;
    Some(match code {
        1 => (Kind::Logical, "logical", 1, 8),
        2 => (Kind::Real(Some(C::Uint8)), "uint8", 1, 8),
        4 => (Kind::Real(Some(C::Int16)), "int16", 2, 16),
        8 => (Kind::Real(Some(C::Int32)), "int32", 4, 32),
        16 => (Kind::Real(Some(C::Single)), "single", 4, 32),
        32 => (Kind::Complex64, "single", 8, 64),
        64 => (Kind::Real(None), "double", 8, 64),
        128 => (Kind::Rgb, "uint8", 3, 24),
        256 => (Kind::Real(Some(C::Int8)), "int8", 1, 8),
        512 => (Kind::Real(Some(C::Uint16)), "uint16", 2, 16),
        768 => (Kind::Real(Some(C::Uint32)), "uint32", 4, 32),
        1024 => (Kind::Real(Some(C::Int64)), "int64", 8, 64),
        1280 => (Kind::Real(Some(C::Uint64)), "uint64", 8, 64),
        1792 => (Kind::Complex128, "double", 16, 128),
        2304 => (Kind::Rgba, "uint8", 4, 32),
        _ => return None,
    })
}

/// Datatype code for a MATLAB class written by niftiwrite.
pub(super) fn code_for(class: &str, complex: bool) -> Option<(i16, i16)> {
    Some(match (class, complex) {
        ("logical", false) => (1, 8),
        ("uint8", false) => (2, 8),
        ("int16", false) => (4, 16),
        ("int32", false) => (8, 32),
        ("single", false) => (16, 32),
        ("double", false) => (64, 64),
        ("int8", false) => (256, 8),
        ("uint16", false) => (512, 16),
        ("uint32", false) => (768, 32),
        ("int64", false) => (1024, 64),
        ("uint64", false) => (1280, 64),
        ("double", true) => (1792, 128),
        _ => return None,
    })
}

struct Rd<'a> {
    b: &'a [u8],
    big: bool,
}

impl Rd<'_> {
    fn arr<const N: usize>(&self, at: usize) -> [u8; N] {
        let mut a = [0u8; N];
        a.copy_from_slice(&self.b[at..at + N]);
        if self.big {
            a.reverse();
        }
        a
    }
    fn i16(&self, at: usize) -> i16 {
        i16::from_le_bytes(self.arr(at))
    }
    fn i32(&self, at: usize) -> i32 {
        i32::from_le_bytes(self.arr(at))
    }
    fn i64(&self, at: usize) -> i64 {
        i64::from_le_bytes(self.arr(at))
    }
    fn f32(&self, at: usize) -> f64 {
        f64::from(f32::from_le_bytes(self.arr(at)))
    }
    fn f64(&self, at: usize) -> f64 {
        f64::from_le_bytes(self.arr(at))
    }
    fn text(&self, at: usize, n: usize) -> Vec<u8> {
        let s = &self.b[at..at + n];
        let end = s.iter().position(|&c| c == 0).unwrap_or(n);
        s[..end].to_vec()
    }
}

pub(super) fn parse(b: &[u8]) -> Result<Header> {
    if b.len() < 4 {
        return Err("the file is too short to hold a NIfTI header".into());
    }
    let first: [u8; 4] = b[..4].try_into().unwrap_or_default();
    let (version, big) = match (i32::from_le_bytes(first), i32::from_be_bytes(first)) {
        (348, _) => (1u8, false),
        (_, 348) => (1, true),
        (540, _) => (2, false),
        (_, 540) => (2, true),
        _ => {
            return Err(
                "not a NIfTI file; the header size field (sizeof_hdr) must be 348 (NIfTI-1) or 540 (NIfTI-2)"
                    .into(),
            );
        }
    };
    let size = if version == 1 { V1_SIZE } else { V2_SIZE };
    if b.len() < size {
        return Err(format!(
            "the file ends inside the {size}-byte NIfTI-{version} header"
        ));
    }
    let r = Rd { b, big };
    let magic = if version == 1 { &b[344..348] } else { &b[4..8] };
    let pair = match (version, magic) {
        (1, b"n+1\0") | (2, b"n+2\0") => false,
        (1, b"ni1\0") | (2, b"ni2\0") => true,
        (1, _) => {
            return Err(
                "not a NIfTI-1 file; the magic string must be 'n+1' or 'ni1' (Analyze 7.5 headers are not read)"
                    .into(),
            );
        }
        _ => return Err("not a NIfTI-2 file; the magic string must be 'n+2' or 'ni2'".into()),
    };
    let h = if version == 1 {
        let mut dim = [0i64; 8];
        let mut pixdim = [0f64; 8];
        for k in 0..8 {
            dim[k] = i64::from(r.i16(40 + 2 * k));
            pixdim[k] = r.f32(76 + 4 * k);
        }
        let row = |at: usize| [r.f32(at), r.f32(at + 4), r.f32(at + 8), r.f32(at + 12)];
        Header {
            version,
            big,
            pair,
            data_type: r.text(4, 10),
            db_name: r.text(14, 18),
            extents: r.i32(32),
            session_error: r.i16(36),
            regular: b[38],
            dim_info: b[39],
            dim,
            intent_p: [r.f32(56), r.f32(60), r.f32(64)],
            intent_code: i32::from(r.i16(68)),
            datatype: r.i16(70),
            bitpix: r.i16(72),
            slice_start: i64::from(r.i16(74)),
            pixdim,
            vox_offset: r.f32(108),
            scl_slope: r.f32(112),
            scl_inter: r.f32(116),
            slice_end: i64::from(r.i16(120)),
            slice_code: i32::from(b[122]),
            xyzt_units: i32::from(b[123]),
            cal_max: r.f32(124),
            cal_min: r.f32(128),
            slice_duration: r.f32(132),
            toffset: r.f32(136),
            glmax: r.i32(140),
            glmin: r.i32(144),
            descrip: r.text(148, 80),
            aux_file: r.text(228, 24),
            qform_code: i32::from(r.i16(252)),
            sform_code: i32::from(r.i16(254)),
            quatern: [r.f32(256), r.f32(260), r.f32(264)],
            qoffset: [r.f32(268), r.f32(272), r.f32(276)],
            srow: [row(280), row(296), row(312)],
            intent_name: r.text(328, 16),
        }
    } else {
        let mut dim = [0i64; 8];
        let mut pixdim = [0f64; 8];
        for k in 0..8 {
            dim[k] = r.i64(16 + 8 * k);
            pixdim[k] = r.f64(104 + 8 * k);
        }
        let row = |at: usize| [r.f64(at), r.f64(at + 8), r.f64(at + 16), r.f64(at + 24)];
        Header {
            version,
            big,
            pair,
            data_type: Vec::new(),
            db_name: Vec::new(),
            extents: 0,
            session_error: 0,
            regular: 0,
            glmax: 0,
            glmin: 0,
            datatype: r.i16(12),
            bitpix: r.i16(14),
            dim,
            intent_p: [r.f64(80), r.f64(88), r.f64(96)],
            pixdim,
            vox_offset: r.i64(168) as f64,
            scl_slope: r.f64(176),
            scl_inter: r.f64(184),
            cal_max: r.f64(192),
            cal_min: r.f64(200),
            slice_duration: r.f64(208),
            toffset: r.f64(216),
            slice_start: r.i64(224),
            slice_end: r.i64(232),
            descrip: r.text(240, 80),
            aux_file: r.text(320, 24),
            qform_code: r.i32(344),
            sform_code: r.i32(348),
            quatern: [r.f64(352), r.f64(360), r.f64(368)],
            qoffset: [r.f64(376), r.f64(384), r.f64(392)],
            srow: [row(400), row(432), row(464)],
            slice_code: r.i32(496),
            xyzt_units: r.i32(500),
            intent_code: r.i32(504),
            intent_name: r.text(508, 16),
            dim_info: b[524],
        }
    };
    let n = h.dim[0];
    if !(1..=7).contains(&n) {
        return Err(format!(
            "the header dimension count dim(1) = {n} is outside 1..7"
        ));
    }
    if let Some(d) = h.dim[1..=n as usize].iter().find(|&&d| d < 1) {
        return Err(format!(
            "the header image size has a dimension of {d}; every dimension must be at least 1"
        ));
    }
    Ok(h)
}

struct Wr {
    b: Vec<u8>,
    big: bool,
}

impl Wr {
    fn put(&mut self, at: usize, mut bytes: Vec<u8>) {
        if self.big {
            bytes.reverse();
        }
        self.b[at..at + bytes.len()].copy_from_slice(&bytes);
    }
    fn i16(&mut self, at: usize, v: i64) {
        self.put(at, (v as i16).to_le_bytes().to_vec());
    }
    fn i32(&mut self, at: usize, v: i64) {
        self.put(at, (v as i32).to_le_bytes().to_vec());
    }
    fn i64(&mut self, at: usize, v: i64) {
        self.put(at, v.to_le_bytes().to_vec());
    }
    fn f32(&mut self, at: usize, v: f64) {
        self.put(at, (v as f32).to_le_bytes().to_vec());
    }
    fn f64(&mut self, at: usize, v: f64) {
        self.put(at, v.to_le_bytes().to_vec());
    }
    fn text(&mut self, at: usize, n: usize, s: &[u8]) {
        let k = s.len().min(n - 1);
        self.b[at..at + k].copy_from_slice(&s[..k]);
    }
}

/// The header followed by the 4-byte extension flag (all zero: no extensions).
pub(super) fn encode(h: &Header) -> Vec<u8> {
    let size = h.size();
    let mut w = Wr {
        b: vec![0u8; size + 4],
        big: h.big,
    };
    w.i32(0, size as i64);
    if h.version == 1 {
        w.text(4, 10, &h.data_type);
        w.text(14, 18, &h.db_name);
        w.i32(32, i64::from(h.extents));
        w.i16(36, i64::from(h.session_error));
        w.b[38] = h.regular;
        w.b[39] = h.dim_info;
        for k in 0..8 {
            w.i16(40 + 2 * k, h.dim[k]);
            w.f32(76 + 4 * k, h.pixdim[k]);
        }
        for k in 0..3 {
            w.f32(56 + 4 * k, h.intent_p[k]);
        }
        w.i16(68, i64::from(h.intent_code));
        w.i16(70, i64::from(h.datatype));
        w.i16(72, i64::from(h.bitpix));
        w.i16(74, h.slice_start);
        w.f32(108, h.vox_offset);
        w.f32(112, h.scl_slope);
        w.f32(116, h.scl_inter);
        w.i16(120, h.slice_end);
        w.b[122] = h.slice_code as u8;
        w.b[123] = h.xyzt_units as u8;
        w.f32(124, h.cal_max);
        w.f32(128, h.cal_min);
        w.f32(132, h.slice_duration);
        w.f32(136, h.toffset);
        w.i32(140, i64::from(h.glmax));
        w.i32(144, i64::from(h.glmin));
        w.text(148, 80, &h.descrip);
        w.text(228, 24, &h.aux_file);
        w.i16(252, i64::from(h.qform_code));
        w.i16(254, i64::from(h.sform_code));
        for k in 0..3 {
            w.f32(256 + 4 * k, h.quatern[k]);
            w.f32(268 + 4 * k, h.qoffset[k]);
            for c in 0..4 {
                w.f32(280 + 16 * k + 4 * c, h.srow[k][c]);
            }
        }
        w.text(328, 16, &h.intent_name);
        w.b[344..348].copy_from_slice(if h.pair { b"ni1\0" } else { b"n+1\0" });
    } else {
        w.b[4..12].copy_from_slice(if h.pair {
            b"ni2\0\r\n\x1a\n"
        } else {
            b"n+2\0\r\n\x1a\n"
        });
        w.i16(12, i64::from(h.datatype));
        w.i16(14, i64::from(h.bitpix));
        for k in 0..8 {
            w.i64(16 + 8 * k, h.dim[k]);
            w.f64(104 + 8 * k, h.pixdim[k]);
        }
        for k in 0..3 {
            w.f64(80 + 8 * k, h.intent_p[k]);
        }
        w.i64(168, h.vox_offset as i64);
        w.f64(176, h.scl_slope);
        w.f64(184, h.scl_inter);
        w.f64(192, h.cal_max);
        w.f64(200, h.cal_min);
        w.f64(208, h.slice_duration);
        w.f64(216, h.toffset);
        w.i64(224, h.slice_start);
        w.i64(232, h.slice_end);
        w.text(240, 80, &h.descrip);
        w.text(320, 24, &h.aux_file);
        w.i32(344, i64::from(h.qform_code));
        w.i32(348, i64::from(h.sform_code));
        for k in 0..3 {
            w.f64(352 + 8 * k, h.quatern[k]);
            w.f64(376 + 8 * k, h.qoffset[k]);
            for c in 0..4 {
                w.f64(400 + 32 * k + 8 * c, h.srow[k][c]);
            }
        }
        w.i32(496, i64::from(h.slice_code));
        w.i32(500, i64::from(h.xyzt_units));
        w.i32(504, i64::from(h.intent_code));
        w.text(508, 16, &h.intent_name);
        w.b[524] = h.dim_info;
    }
    w.b
}

/// Method 3: the sform rows.
pub(super) fn sform(h: &Header) -> Mat4 {
    [h.srow[0], h.srow[1], h.srow[2], [0., 0., 0., 1.]]
}

/// Method 1: pixdim scaling only.
pub(super) fn old(h: &Header) -> Mat4 {
    let mut a = [[0.; 4]; 4];
    for (k, r) in a.iter_mut().take(3).enumerate() {
        r[k] = h.pixdim[k + 1];
    }
    a[3][3] = 1.;
    a
}

/// Method 2: rotation from the quaternion (b, c, d), a = sqrt(1 - b^2 - c^2 - d^2),
/// columns scaled by pixdim (third by qfac = pixdim(1), -1 or else 1), qoffset shift.
pub(super) fn qform(h: &Header) -> Mat4 {
    let [mut b, mut c, mut d] = h.quatern;
    let s = b * b + c * c + d * d;
    let a = if s > 1. {
        let n = s.sqrt();
        b /= n;
        c /= n;
        d /= n;
        0.
    } else {
        (1. - s).sqrt()
    };
    let r = [
        [
            a * a + b * b - c * c - d * d,
            2. * (b * c - a * d),
            2. * (b * d + a * c),
        ],
        [
            2. * (b * c + a * d),
            a * a + c * c - b * b - d * d,
            2. * (c * d - a * b),
        ],
        [
            2. * (b * d - a * c),
            2. * (c * d + a * b),
            a * a + d * d - c * c - b * b,
        ],
    ];
    let qfac = if h.pixdim[0] < 0. { -1. } else { 1. };
    let size = |k: usize| {
        let v = h.pixdim[k];
        if v > 0. { v } else { 1. }
    };
    let scale = [size(1), size(2), size(3) * qfac];
    let mut m = [[0.; 4]; 4];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = r[i][j] * scale[j];
        }
        m[i][3] = h.qoffset[i];
    }
    m[3][3] = 1.;
    m
}

/// Inverse of [`qform`]: quaternion (b, c, d), offsets and qfac of an affine whose
/// 3-by-3 part is a rotation (possibly with a reflection) times a column scaling.
pub(super) fn quaternion(m: &Mat4) -> ([f64; 3], [f64; 3], f64) {
    let mut r = [[0.; 3]; 3];
    for j in 0..3 {
        let len = (0..3).map(|i| m[i][j] * m[i][j]).sum::<f64>().sqrt();
        for i in 0..3 {
            r[i][j] = if len > 0. {
                m[i][j] / len
            } else if i == j {
                1.
            } else {
                0.
            };
        }
    }
    let det = r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1])
        - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
        + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
    let qfac = if det < 0. {
        for row in &mut r {
            row[2] = -row[2];
        }
        -1.
    } else {
        1.
    };
    // Shepperd's method: pick the largest of 4a^2, 4b^2, 4c^2, 4d^2.
    let t = r[0][0] + r[1][1] + r[2][2];
    let (a, b, c, d) = if t > 0. {
        let s = (t + 1.).sqrt() * 2.;
        (
            0.25 * s,
            (r[2][1] - r[1][2]) / s,
            (r[0][2] - r[2][0]) / s,
            (r[1][0] - r[0][1]) / s,
        )
    } else if r[0][0] > r[1][1] && r[0][0] > r[2][2] {
        let s = (1. + r[0][0] - r[1][1] - r[2][2]).sqrt() * 2.;
        (
            (r[2][1] - r[1][2]) / s,
            0.25 * s,
            (r[0][1] + r[1][0]) / s,
            (r[0][2] + r[2][0]) / s,
        )
    } else if r[1][1] > r[2][2] {
        let s = (1. + r[1][1] - r[0][0] - r[2][2]).sqrt() * 2.;
        (
            (r[0][2] - r[2][0]) / s,
            (r[0][1] + r[1][0]) / s,
            0.25 * s,
            (r[1][2] + r[2][1]) / s,
        )
    } else {
        let s = (1. + r[2][2] - r[0][0] - r[1][1]).sqrt() * 2.;
        (
            (r[1][0] - r[0][1]) / s,
            (r[0][2] + r[2][0]) / s,
            (r[1][2] + r[2][1]) / s,
            0.25 * s,
        )
    };
    // a >= 0 so that a = sqrt(1 - b^2 - c^2 - d^2) recovers it.
    let sign = if a < 0. { -1. } else { 1. };
    (
        [b * sign, c * sign, d * sign],
        [m[0][3], m[1][3], m[2][3]],
        qfac,
    )
}

pub(super) const SPACE_UNITS: [(i32, &str); 4] = [
    (0, "Unknown"),
    (1, "Meter"),
    (2, "Millimeter"),
    (3, "Micron"),
];
pub(super) const TIME_UNITS: [(i32, &str); 7] = [
    (0, "None"),
    (8, "Second"),
    (16, "Millisecond"),
    (24, "Microsecond"),
    (32, "Hertz"),
    (40, "PartsPerMillion"),
    (48, "Radian"),
];
pub(super) const SLICE_CODES: [&str; 7] = [
    "Unknown",
    "Sequential-Increasing",
    "Sequential-Decreasing",
    "Alternate-Increasing",
    "Alternate-Decreasing",
    "Alternate-Increasing2",
    "Alternate-Decreasing2",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &Mat4, b: &Mat4) -> bool {
        a.iter()
            .flatten()
            .zip(b.iter().flatten())
            .all(|(x, y)| (x - y).abs() < 1e-12)
    }

    #[test]
    fn quaternion_round_trips_rotations_and_reflections() {
        let mut h = Header::new(1, &[2, 2, 2], 2, 8);
        for (q, pix0) in [
            ([0., 0., 0.], 1.),
            ([0.3, -0.2, 0.5], 1.),
            ([0., 0., 1.], -1.),
            ([0.7, 0.7, 0.1], 1.),
            ([-0.1, 0.9, -0.3], -1.),
        ] {
            h.quatern = q;
            h.pixdim = [pix0, 0.5, 2., 3., 1., 1., 1., 1.];
            h.qoffset = [1., -2., 3.];
            let m = qform(&h);
            let (q2, off, qfac) = quaternion(&m);
            let mut g = h.clone();
            g.quatern = q2;
            g.qoffset = off;
            g.pixdim[0] = qfac;
            assert!(close(&qform(&g), &m), "{q:?} {pix0}");
        }
    }

    #[test]
    fn encode_parse_round_trip_both_versions_and_orders() {
        for version in [1, 2] {
            for big in [false, true] {
                let mut h = Header::new(version, &[3, 4, 5, 2], 4, 16);
                h.big = big;
                h.pair = big;
                h.descrip = b"hello".to_vec();
                h.srow[0][3] = 7.5;
                h.dim_info = 0x39;
                let p = parse(&encode(&h)).unwrap();
                assert_eq!((p.version, p.big, p.pair), (version, big, big));
                assert_eq!(p.dim, h.dim);
                assert_eq!(p.descrip, b"hello");
                assert_eq!(p.srow, h.srow);
                assert_eq!(p.dim_info, 0x39);
            }
        }
    }
}
