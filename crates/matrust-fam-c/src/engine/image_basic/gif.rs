//! GIF89a for imwrite and imfinfo, written here (no image-crate feature):
//! an LZW encoder and block-structure parser after the GIF89a specification
//! (CompuServe, 1990), variable code width up to 12 bits with a clear code
//! when the table is full (as giflib does, codes up to 4094).
//!
//! imwrite writes indexed frames via atomic publication (`atomic_write_checked`):
//! the first frame (WriteMode 'overwrite') carries the colormap as the global
//! colour table and, with 'LoopCount', a NETSCAPE2.0 block; 'append' reads and
//! validates the existing GIF's full block structure up to its 0x3B trailer,
//! verifies the logical screen size matches the new frame, charges old + new +
//! replacement bytes against the engine budget, and publishes atomically.
//!
//! imfinfo parses the block structure only (skipping image-data sub-blocks
//! without LZW decoding) and polls cancellation per bounded number of blocks.
use super::{Kind, admit, cancelled, image, numbers, poll, text, text_list};
use crate::engine::{Engine, Value};
use crate::{Array, CellArray, Matrix, NumericClass, Result};
use std::fs;
use std::io::Read;
use std::path::Path;

const BAD: &str = "GIF file is truncated or damaged.";
/// Frames imfinfo accepts (bounded so K * 20 fields <= StructArray MAX_CELL_SLOTS).
const MAX_FRAMES: usize = 3000;
const SUBBLOCK_POLL: usize = 1024;
const DISPOSAL: [&str; 4] = [
    "DoNotSpecify",
    "LeaveInPlace",
    "RestoreBG",
    "RestorePrevious",
];

/// Remaining byte budget from `limit`, engine memory limit, and evaluation units.
fn remaining_byte_budget(engine: &Engine, limit: u64) -> u64 {
    let mem = crate::engine::limits::memory_bytes(&engine.limits) as u64;
    let eval = engine.limits.evaluation_units.map_or(u64::MAX, |n| {
        (n.saturating_sub(engine.evaluated_elements) as u64).saturating_mul(8)
    });
    limit.min(mem).min(eval)
}

// ------------------------------------------------------------------- write

/// Rows, columns, row-major palette indices, the RGB palette, and whether X was floating (1-based).
type Indexed = (usize, usize, Vec<u8>, Vec<[u8; 3]>, bool);

struct Options {
    delay: u16,
    loop_count: Option<u16>,
    append: bool,
    disposal: u8,
    background: Option<f64>,
    transparent: Option<f64>,
    comments: Vec<String>,
    location: [u16; 2],
    screen_size: Option<[u16; 2]>,
}

fn scalar(name: &str, v: &Value) -> Result<f64> {
    match numbers(v) {
        Some(x) if x.len() == 1 && !x[0].is_nan() => Ok(x[0]),
        _ => Err(format!("imwrite: {name} must be a numeric scalar")),
    }
}

fn options(engine: &Engine, pairs: &[(String, &Value)]) -> Result<Options> {
    let mut o = Options {
        delay: 0,
        loop_count: None,
        append: false,
        disposal: 0,
        background: None,
        transparent: None,
        comments: Vec::new(),
        location: [0, 0],
        screen_size: None,
    };
    for (key, v) in pairs {
        match key.to_ascii_lowercase().as_str() {
            "delaytime" => {
                let d = scalar("DelayTime", v)?;
                if !(0. ..=655.35).contains(&d) {
                    return Err("imwrite: DelayTime must be between 0 and 655.35 seconds".into());
                }
                o.delay = (d * 100.).round() as u16;
            }
            "loopcount" => {
                let n = scalar("LoopCount", v)?;
                o.loop_count = Some(if n == f64::INFINITY {
                    0
                } else if (0. ..=65535.).contains(&n) && n.fract() == 0. {
                    n as u16
                } else {
                    return Err(
                        "imwrite: LoopCount must be Inf or an integer from 0 to 65535".into(),
                    );
                });
            }
            "writemode" => {
                let mode = text(engine, v)
                    .map(|t| t.to_ascii_lowercase())
                    .ok_or("imwrite: WriteMode must be 'overwrite' or 'append'")?;
                o.append = match mode.as_str() {
                    "overwrite" => false,
                    "append" => true,
                    _ => return Err("imwrite: WriteMode must be 'overwrite' or 'append'".into()),
                };
            }
            "disposalmethod" => {
                let m = text(engine, v).unwrap_or_default();
                o.disposal = DISPOSAL
                    .iter()
                    .position(|d| d.eq_ignore_ascii_case(&m))
                    .ok_or("imwrite: DisposalMethod must be 'leaveInPlace', 'restoreBG', 'restorePrevious' or 'doNotSpecify'")?
                    as u8;
            }
            "backgroundcolor" => {
                o.background = Some(scalar("BackgroundColor", v)?);
            }
            "transparentcolor" => {
                o.transparent = Some(scalar("TransparentColor", v)?);
            }
            "comment" => {
                o.comments = text_list(engine, v)
                    .ok_or("imwrite: Comment must be a string, character vector, or cell/string array of strings")?;
            }
            "location" => {
                let vals = numbers(v)
                    .filter(|x| x.len() == 2)
                    .ok_or("imwrite: Location must be a two-element vector [left, top]")?;
                if vals
                    .iter()
                    .any(|&x| !x.is_finite() || x < 0. || x > 65535. || x.fract() != 0.)
                {
                    return Err("imwrite: Location values must be integers from 0 to 65535".into());
                }
                o.location = [vals[0] as u16, vals[1] as u16];
            }
            "screensize" => {
                let vals = numbers(v)
                    .filter(|x| x.len() == 2)
                    .ok_or("imwrite: ScreenSize must be a two-element vector [height, width]")?;
                if vals
                    .iter()
                    .any(|&x| !x.is_finite() || x < 1. || x > 65535. || x.fract() != 0.)
                {
                    return Err(
                        "imwrite: ScreenSize values must be positive integers from 1 to 65535"
                            .into(),
                    );
                }
                o.screen_size = Some([vals[0] as u16, vals[1] as u16]);
            }
            _ => {
                return Err(format!(
                    "imwrite: the GIF parameter '{key}' is not supported yet"
                ));
            }
        }
    }
    Ok(o)
}

fn color_index(name: &str, v: f64, float: bool, rows: usize) -> Result<u8> {
    let offset = if float { 1. } else { 0. };
    let x = v - offset;
    if x.is_finite() && x >= 0. && x.fract() == 0. && x < rows as f64 {
        Ok(x as u8)
    } else {
        Err(format!("imwrite: {name} must be a valid colormap index"))
    }
}

/// Row-major palette indices and the RGB palette of the image to write.
fn indexed(engine: &Engine, value: &Value, map: Option<&Value>) -> Result<Indexed> {
    let img = image(engine, "imwrite", value)?;
    if img.data.is_empty() {
        return Err("Expected DATA to be nonempty.".into());
    }
    if img.c == 3 && value.ndims() == 3 {
        return Err("imwrite: truecolor GIF files are not supported yet; convert the image with rgb2ind and write the indexed image and its colormap".into());
    }
    if value.ndims() > 2 || img.c != 1 {
        return Err("imwrite: GIF index image must be 2-D".into());
    }
    if img.h > 65535 || img.w > 65535 {
        return Err("imwrite: GIF images are limited to 65535 rows and columns".into());
    }
    let float = img.kind == Kind::Double;
    if !float && !matches!(img.kind, Kind::Logical | Kind::Typed(NumericClass::Uint8)) {
        return Err(format!(
            "Expected input to be one of these types:\n\ndouble, logical, uint8\n\nInstead its type was {}.",
            img.kind.name()
        ));
    }
    let Some(map) = map else {
        return Err("imwrite: GIF files require a colormap; use imwrite(X, map, filename)".into());
    };
    let m = image(engine, "imwrite", map)?;
    if m.kind != Kind::Double || map.ndims() != 2 || m.w != 3 || m.h == 0 || m.h > 256 {
        return Err("The colormap must be a 1x3 to 256x3 double array.".into());
    }
    if m.data.iter().any(|v| !(0. ..=1.).contains(v)) {
        return Err("Colormap values must be in the range [0, 1].".into());
    }
    let rows = m.h;
    let palette: Vec<[u8; 3]> = (0..rows)
        .map(|r| [0, 1, 2].map(|k| (m.data[k * rows + r] * 255.).round() as u8))
        .collect();
    let offset = if float { 1. } else { 0. };
    let (h, w) = (img.h, img.w);
    admit("imwrite", h, w, 1)?;
    engine.preflight_elements(h.saturating_mul(w).div_ceil(8))?;
    let mut out = Vec::new();
    out.try_reserve_exact(h * w)
        .map_err(|_| "imwrite: unable to allocate the GIF index buffer")?;
    for r in 0..h {
        if r % 256 == 0 {
            cancelled(&engine.cancel)?;
        }
        for c in 0..w {
            let v = img.data[c * h + r];
            let x = v - offset;
            if x >= 0. && x.fract() == 0. && x < rows as f64 {
                out.push(x as u8);
            } else {
                return Err("Index values must be valid rows of the colormap.".into());
            }
        }
    }
    Ok((h, w, out, palette, float))
}

/// Colour table bits: 2^bits >= entries, at least 1.
fn table_bits(entries: usize) -> u8 {
    let mut bits = 1;
    while (1usize << bits) < entries {
        bits += 1;
    }
    bits
}

fn push_table(out: &mut Vec<u8>, palette: &[[u8; 3]], bits: u8) {
    for i in 0..1usize << bits {
        out.extend_from_slice(palette.get(i).unwrap_or(&[0; 3]));
    }
}

fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_comments(out: &mut Vec<u8>, comments: &[String]) {
    for comment in comments {
        out.extend_from_slice(&[0x21, 0xFE]);
        let bytes: Vec<u8> = comment
            .chars()
            .map(|c| u8::try_from(c as u32).unwrap_or(b'?'))
            .collect();
        for block in bytes.chunks(255) {
            out.push(block.len() as u8);
            out.extend_from_slice(block);
        }
        out.push(0);
    }
}

/// Graphic control extension, image descriptor (local table when `local`)
/// and LZW data of one frame.
#[allow(clippy::too_many_arguments)]
fn frame_bytes(
    engine: &Engine,
    out: &mut Vec<u8>,
    w: usize,
    h: usize,
    indices: &[u8],
    palette: &[[u8; 3]],
    local: bool,
    transparent: Option<u8>,
    o: &Options,
) -> Result<()> {
    push_comments(out, &o.comments);
    let packed = (o.disposal << 2) | u8::from(transparent.is_some());
    out.extend_from_slice(&[0x21, 0xF9, 4, packed]);
    push_u16(out, o.delay);
    out.extend_from_slice(&[transparent.unwrap_or(0), 0]);
    out.push(0x2C);
    push_u16(out, o.location[0]);
    push_u16(out, o.location[1]);
    push_u16(out, w as u16);
    push_u16(out, h as u16);
    let bits = table_bits(palette.len());
    if local {
        out.push(0x80 | (bits - 1));
        push_table(out, palette, bits);
    } else {
        out.push(0);
    }
    let min = bits.max(2);
    out.push(min);
    let data = lzw_encode(engine, indices, min)?;
    for block in data.chunks(255) {
        out.push(block.len() as u8);
        out.extend_from_slice(block);
    }
    out.push(0);
    Ok(())
}

fn reject_symlink(path: &Path) -> Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(format!(
            "imwrite: destination '{}' is a symbolic link",
            path.display()
        ));
    }
    Ok(())
}

fn preserved_permissions(perms: fs::Permissions) -> fs::Permissions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::Permissions::from_mode(perms.mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        perms
    }
}

#[cfg(unix)]
fn default_new_file_mode_from_proc_status(status: Option<&str>) -> u32 {
    status
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("Umask:"))
                .and_then(|v| u32::from_str_radix(v.trim(), 8).ok())
        })
        .map_or(0o600, |umask| 0o666 & !umask)
}

#[cfg(unix)]
fn default_new_file_permissions() -> fs::Permissions {
    use std::os::unix::fs::PermissionsExt;
    let status = fs::read_to_string("/proc/self/status").ok();
    fs::Permissions::from_mode(default_new_file_mode_from_proc_status(status.as_deref()))
}

fn same_append_target(orig: &fs::Metadata, cur: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if orig.dev() != cur.dev() || orig.ino() != cur.ino() {
            return false;
        }
    }
    orig.len() == cur.len() && orig.modified().ok() == cur.modified().ok()
}

/// imwrite for GIF files: overwrite, or append a frame atomically.
pub(in crate::engine) fn imwrite(
    engine: &Engine,
    value: &Value,
    map: Option<&Value>,
    pairs: &[(String, &Value)],
    path: &Path,
    limit: u64,
) -> Result<()> {
    reject_symlink(path)?;
    let o = options(engine, pairs)?;
    let (h, w, indices, palette, float) = indexed(engine, value, map)?;
    let bg_index = match o.background {
        Some(v) => color_index("BackgroundColor", v, float, palette.len())?,
        None => 0,
    };
    let transparent = match o.transparent {
        Some(v) => Some(color_index("TransparentColor", v, float, palette.len())?),
        None => None,
    };
    let budget = remaining_byte_budget(engine, limit);
    if o.append {
        match fs::symlink_metadata(path) {
            Ok(pre_meta) => {
                if pre_meta.file_type().is_symlink() {
                    return Err(format!(
                        "imwrite: destination '{}' is a symbolic link",
                        path.display()
                    ));
                }
                if !pre_meta.is_file() {
                    return Err(format!(
                        "imwrite: '{}' is not a regular file",
                        path.display()
                    ));
                }
                // Note: a narrow lstat -> open race remains without O_NOFOLLOW;
                // mitigated by re-checking is_file() and dev+inode on the opened handle.
                let file = fs::File::open(path)
                    .map_err(|e| format!("imwrite: cannot open '{}': {e}", path.display()))?;
                let meta = file
                    .metadata()
                    .map_err(|e| format!("imwrite: cannot stat '{}': {e}", path.display()))?;
                if !meta.is_file() {
                    return Err(format!(
                        "imwrite: '{}' is not a regular file",
                        path.display()
                    ));
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if pre_meta.dev() != meta.dev() || pre_meta.ino() != meta.ino() {
                        return Err("imwrite: file changed during write".into());
                    }
                }
                let orig_len = meta.len();
                let orig_perms = preserved_permissions(meta.permissions());
                // Build new_frame first (bounded by image()/admit()), then preflight
                // 2 * (orig_len + new_len) before reading the existing file.
                let mut new_frame = Vec::new();
                frame_bytes(
                    engine,
                    &mut new_frame,
                    w,
                    h,
                    &indices,
                    &palette,
                    true,
                    transparent,
                    &o,
                )?;
                new_frame.push(0x3B);
                let new_len = new_frame.len() as u64;
                let total = orig_len.saturating_add(new_len).saturating_mul(2);
                if total > budget {
                    return Err(format!("Output exceeds the {budget}-byte limit"));
                }
                engine
                    .preflight_elements(usize::try_from(total).unwrap_or(usize::MAX).div_ceil(8))?;
                let mut existing = Vec::new();
                existing
                    .try_reserve_exact(orig_len as usize)
                    .map_err(|_| "imwrite: unable to allocate the GIF input buffer")?;
                file.take(orig_len.saturating_add(1))
                    .read_to_end(&mut existing)
                    .map_err(|e| format!("imwrite: cannot read '{}': {e}", path.display()))?;
                if existing.len() as u64 != orig_len {
                    return Err("imwrite: file changed during write".into());
                }
                let (gif, trailer_at) = parse(engine, &existing).map_err(|e| {
                    if e == BAD {
                        format!(
                            "imwrite: cannot append to {}: it is not a valid GIF file",
                            path.display()
                        )
                    } else {
                        e
                    }
                })?;
                if gif.frames.len() >= MAX_FRAMES {
                    return Err(format!(
                        "imwrite: {} already has {MAX_FRAMES} frames, the append limit",
                        path.display()
                    ));
                }
                if usize::from(o.location[0]).saturating_add(w) > gif.width
                    || usize::from(o.location[1]).saturating_add(h) > gif.height
                {
                    return Err(format!(
                        "imwrite: the {h}-by-{w} frame does not match the {}-by-{} GIF in {}",
                        gif.height,
                        gif.width,
                        path.display()
                    ));
                }
                let mut replacement = Vec::new();
                replacement
                    .try_reserve_exact(trailer_at + new_frame.len())
                    .map_err(|_| "imwrite: unable to allocate the GIF output buffer")?;
                replacement.extend_from_slice(&existing[..trailer_at]);
                if replacement.starts_with(b"GIF87a") {
                    replacement[3..6].copy_from_slice(b"89a");
                }
                replacement.extend_from_slice(&new_frame);
                let verify_unchanged = || -> Result<()> {
                    let re_meta = fs::symlink_metadata(path)
                        .map_err(|e| format!("imwrite: cannot stat '{}': {e}", path.display()))?;
                    if re_meta.file_type().is_symlink() {
                        return Err(format!(
                            "imwrite: destination '{}' is a symbolic link",
                            path.display()
                        ));
                    }
                    if !same_append_target(&meta, &re_meta) {
                        return Err("imwrite: file changed during write".into());
                    }
                    Ok(())
                };
                return crate::files::atomic_write_checked_with(
                    path,
                    &replacement,
                    Some(orig_perms),
                    Some(&verify_unchanged),
                    || cancelled(&engine.cancel),
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("imwrite: cannot stat '{}': {e}", path.display())),
        }
    }
    let existing_perms = match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "imwrite: destination '{}' is a symbolic link",
                    path.display()
                ));
            }
            if !meta.is_file() {
                return Err(format!(
                    "imwrite: '{}' is not a regular file",
                    path.display()
                ));
            }
            Some(preserved_permissions(meta.permissions()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("imwrite: cannot stat '{}': {e}", path.display())),
    };
    #[cfg(unix)]
    let output_perms = existing_perms.or_else(|| Some(default_new_file_permissions()));
    #[cfg(not(unix))]
    let output_perms = existing_perms;
    let (screen_h, screen_w) = match o.screen_size {
        Some([sh, sw]) => (usize::from(sh), usize::from(sw)),
        None => (
            h.checked_add(usize::from(o.location[1]))
                .filter(|&v| v <= 65535)
                .ok_or("imwrite: GIF screen height exceeds 65535")?,
            w.checked_add(usize::from(o.location[0]))
                .filter(|&v| v <= 65535)
                .ok_or("imwrite: GIF screen width exceeds 65535")?,
        ),
    };
    let bits = table_bits(palette.len());
    let mut bytes = b"GIF89a".to_vec();
    push_u16(&mut bytes, screen_w as u16);
    push_u16(&mut bytes, screen_h as u16);
    // Global table, 8-bit colour resolution, background index, no aspect ratio.
    bytes.extend_from_slice(&[0xF0 | (bits - 1), bg_index, 0]);
    push_table(&mut bytes, &palette, bits);
    if let Some(n) = o.loop_count {
        bytes.extend_from_slice(&[0x21, 0xFF, 11]);
        bytes.extend_from_slice(b"NETSCAPE2.0");
        bytes.extend_from_slice(&[3, 1]);
        push_u16(&mut bytes, n);
        bytes.push(0);
    }
    frame_bytes(
        engine,
        &mut bytes,
        w,
        h,
        &indices,
        &palette,
        false,
        transparent,
        &o,
    )?;
    bytes.push(0x3B);
    if bytes.len() as u64 > budget {
        return Err(format!("Output exceeds the {budget}-byte limit"));
    }
    engine.preflight_elements(bytes.len().div_ceil(8))?;
    crate::files::atomic_write_checked_with(path, &bytes, output_perms, None, || {
        cancelled(&engine.cancel)
    })
}

/// Bit writer, least significant bit first.
struct Bits {
    out: Vec<u8>,
    acc: u32,
    used: u32,
}

impl Bits {
    fn put(&mut self, code: u16, width: u8) {
        self.acc |= u32::from(code) << self.used;
        self.used += u32::from(width);
        while self.used >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.used -= 8;
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.used > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

/// LZW codes of `indices` (before sub-blocking).
fn lzw_encode(engine: &Engine, indices: &[u8], min: u8) -> Result<Vec<u8>> {
    const SLOTS: usize = 1 << 13;
    const EMPTY: u32 = u32::MAX;
    let clear = 1u16 << min;
    let eoi = clear + 1;
    // Open addressing on (prefix << 8 | byte); at most 4096 of 8192 used.
    let mut keys = vec![EMPTY; SLOTS];
    let mut codes = vec![0u16; SLOTS];
    let slot = |key: u32| -> usize { (key.wrapping_mul(0x9E37_79B1) >> 19) as usize };
    let mut bits = Bits {
        out: Vec::with_capacity(indices.len() / 2 + 16),
        acc: 0,
        used: 0,
    };
    let mut width = min + 1;
    let mut next = eoi + 1;
    bits.put(clear, width);
    let Some((&first, rest)) = indices.split_first() else {
        bits.put(eoi, width);
        return Ok(bits.finish());
    };
    let mut prefix = u16::from(first);
    for (i, &c) in rest.iter().enumerate() {
        poll(engine, i)?;
        let key = (u32::from(prefix) << 8) | u32::from(c);
        let mut s = slot(key);
        loop {
            match keys[s] {
                k if k == key => break,
                EMPTY => break,
                _ => s = (s + 1) & (SLOTS - 1),
            }
        }
        if keys[s] == key {
            prefix = codes[s];
            continue;
        }
        bits.put(prefix, width);
        if next >= 4095 {
            bits.put(clear, width);
            keys.fill(EMPTY);
            next = eoi + 1;
            width = min + 1;
        } else {
            keys[s] = key;
            codes[s] = next;
            next += 1;
            if next > (1 << width) && width < 12 {
                width += 1;
            }
        }
        prefix = u16::from(c);
    }
    bits.put(prefix, width);
    if next == (1 << width) && width < 12 {
        width += 1;
    }
    bits.put(eoi, width);
    Ok(bits.finish())
}

// ----------------------------------------------------------------- imfinfo

struct Frame {
    left: usize,
    top: usize,
    #[allow(dead_code)]
    width: usize,
    #[allow(dead_code)]
    height: usize,
    interlaced: bool,
    local: Option<Vec<[u8; 3]>>,
    delay: u16,
    disposal: u8,
    transparent: Option<u8>,
}

struct Gif {
    version: String,
    width: usize,
    height: usize,
    global: Option<Vec<[u8; 3]>>,
    background: u8,
    aspect: u8,
    loop_count: Option<u16>,
    comments: Vec<String>,
    frames: Vec<Frame>,
}

impl Gif {
    fn table<'a>(&'a self, f: &'a Frame) -> &'a [[u8; 3]] {
        f.local.as_deref().or(self.global.as_deref()).unwrap_or(&[])
    }
}

fn byte(b: &[u8], at: usize) -> Result<u8> {
    b.get(at).copied().ok_or_else(|| BAD.into())
}
fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes([byte(b, at)?, byte(b, at + 1)?]))
}
fn table_at(b: &[u8], at: usize, bits: u8) -> Result<Vec<[u8; 3]>> {
    let n = 1usize << bits;
    let end = at.checked_add(3 * n).ok_or(BAD)?;
    let raw = b.get(at..end).ok_or(BAD)?;
    Ok(raw.as_chunks::<3>().0.to_vec())
}

/// Position after the sub-blocks starting at `at` (after the 0 terminator).
fn skip_blocks(engine: &Engine, b: &[u8], mut at: usize) -> Result<usize> {
    let mut blocks = 0usize;
    loop {
        if blocks.is_multiple_of(SUBBLOCK_POLL) {
            cancelled(&engine.cancel)?;
        }
        blocks += 1;
        let n = usize::from(byte(b, at)?);
        at = at.checked_add(1 + n).ok_or(BAD)?;
        if at > b.len() {
            return Err(BAD.into());
        }
        if n == 0 {
            return Ok(at);
        }
    }
}

/// Parse the GIF block structure up to the 0x3B trailer (no LZW decode).
/// Returns `(Gif, trailer_offset)`.
fn parse(engine: &Engine, bytes: &[u8]) -> Result<(Gif, usize)> {
    if bytes.len() < 13 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Err(BAD.into());
    }
    let packed = bytes[10];
    let mut gif = Gif {
        version: String::from_utf8_lossy(&bytes[3..6]).into_owned(),
        width: usize::from(u16_at(bytes, 6)?),
        height: usize::from(u16_at(bytes, 8)?),
        global: None,
        background: bytes[11],
        aspect: bytes[12],
        loop_count: None,
        comments: Vec::new(),
        frames: Vec::new(),
    };
    let mut at = 13;
    if packed & 0x80 != 0 {
        let bits = (packed & 7) + 1;
        gif.global = Some(table_at(bytes, at, bits)?);
        at += 3 << bits;
    }
    let mut control: Option<(u16, u8, Option<u8>)> = None;
    let mut trailer_at = None;
    while at < bytes.len() {
        cancelled(&engine.cancel)?;
        match bytes[at] {
            0x3B => {
                trailer_at = Some(at);
                break;
            }
            0x21 => {
                let label = byte(bytes, at + 1)?;
                let body = at + 2;
                match label {
                    0xF9 => {
                        if byte(bytes, body)? != 4 {
                            return Err(BAD.into());
                        }
                        let p = byte(bytes, body + 1)?;
                        let delay = u16_at(bytes, body + 2)?;
                        let index = byte(bytes, body + 4)?;
                        control = Some((delay, (p >> 2) & 7, (p & 1 == 1).then_some(index)));
                    }
                    0xFE => {
                        let mut text = Vec::new();
                        let mut cur = body;
                        let mut blocks = 0usize;
                        loop {
                            if blocks.is_multiple_of(SUBBLOCK_POLL) {
                                cancelled(&engine.cancel)?;
                            }
                            blocks += 1;
                            let n = usize::from(byte(bytes, cur)?);
                            cur = cur.checked_add(1).ok_or(BAD)?;
                            let end = cur.checked_add(n).ok_or(BAD)?;
                            if end > bytes.len() {
                                return Err(BAD.into());
                            }
                            if n == 0 {
                                break;
                            }
                            text.extend_from_slice(&bytes[cur..end]);
                            cur = end;
                        }
                        gif.comments
                            .push(text.into_iter().map(char::from).collect::<String>());
                        at = cur;
                        continue;
                    }
                    0xFF if byte(bytes, body)? == 11 => {
                        let id = bytes.get(body + 1..body + 12).ok_or(BAD)?;
                        let sub = body + 12;
                        if (id == b"NETSCAPE2.0" || id == b"ANIMEXTS1.0")
                            && byte(bytes, sub)? >= 3
                            && byte(bytes, sub + 1)? == 1
                        {
                            gif.loop_count = Some(u16_at(bytes, sub + 2)?);
                        }
                    }
                    _ => {}
                }
                at = skip_blocks(engine, bytes, body)?;
            }
            0x2C => {
                if gif.frames.len() >= MAX_FRAMES {
                    return Err(format!(
                        "GIF files with more than {MAX_FRAMES} frames are not supported"
                    ));
                }
                let p = byte(bytes, at + 9)?;
                let mut next = at + 10;
                let local = if p & 0x80 != 0 {
                    let bits = (p & 7) + 1;
                    let t = table_at(bytes, next, bits)?;
                    next += 3 << bits;
                    Some(t)
                } else {
                    None
                };
                let min = byte(bytes, next)?;
                if !(1..=11).contains(&min) {
                    return Err(BAD.into());
                }
                let (delay, disposal, transparent) = control.take().unwrap_or((0, 0, None));
                gif.frames.push(Frame {
                    left: usize::from(u16_at(bytes, at + 1)?),
                    top: usize::from(u16_at(bytes, at + 3)?),
                    width: usize::from(u16_at(bytes, at + 5)?),
                    height: usize::from(u16_at(bytes, at + 7)?),
                    interlaced: p & 0x40 != 0,
                    local,
                    delay,
                    disposal,
                    transparent,
                });
                at = skip_blocks(engine, bytes, next + 1)?;
            }
            _ => return Err(BAD.into()),
        }
    }
    let Some(trailer_at) = trailer_at else {
        return Err(BAD.into());
    };
    if trailer_at + 1 != bytes.len() || gif.frames.is_empty() {
        return Err(BAD.into());
    }
    Ok((gif, trailer_at))
}

fn colormap(table: &[[u8; 3]]) -> Result<Value> {
    let k = table.len();
    let mut data = vec![0.; k * 3];
    for (r, e) in table.iter().enumerate() {
        for c in 0..3 {
            data[c * k + r] = f64::from(e[c]) / 255.;
        }
    }
    Ok(Value::Matrix(Matrix::from_column_vec(k, 3, data)?))
}

fn empty() -> Value {
    Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new()).expect("empty matrix"))
}

/// imfinfo fields after FileSize, one value row per frame.
pub(in crate::engine) fn info(
    engine: &Engine,
    bytes: &[u8],
) -> Result<(Vec<&'static str>, Vec<Vec<Value>>)> {
    let (gif, _) = parse(engine, bytes)?;
    let names = vec![
        "Format",
        "FormatVersion",
        "Width",
        "Height",
        "BitDepth",
        "ColorType",
        "FormatSignature",
        "BackgroundColor",
        "AspectRatio",
        "ColorTable",
        "Interlaced",
        "DelayTime",
        "DisposalMethod",
        "TransparentColor",
        "LoopCount",
        "Left",
        "Top",
        "Comment",
    ];
    // Admit struct slots (3 base fields + 18 GIF fields per frame) before allocating.
    let total_fields = 3 + names.len();
    let total_slots = gif
        .frames
        .len()
        .checked_mul(total_fields)
        .ok_or("imfinfo: too many GIF frames")?;
    if total_slots > crate::script_containers::MAX_CELL_SLOTS {
        return Err("imfinfo: GIF frame count exceeds the struct array limit".into());
    }
    let table_elements: usize = gif
        .frames
        .iter()
        .map(|f| gif.table(f).len().saturating_mul(3))
        .sum();
    engine.preflight_elements(total_slots.saturating_add(table_elements))?;
    let num = |v: f64| Value::Matrix(Matrix::scalar(v));
    let comment_slots = gif
        .comments
        .iter()
        .map(|c| {
            Value::Text(c.clone())
                .array(&engine.cancel)
                .map(std::sync::Arc::new)
        })
        .collect::<Result<Vec<_>>>()?;
    let comment_n = comment_slots.len();
    let comment_val = Value::Container(Array::Cell(CellArray::from_shared(
        usize::from(comment_n > 0),
        comment_n,
        comment_slots,
        &engine.cancel,
    )?));
    let mut rows = Vec::with_capacity(gif.frames.len());
    for (i, f) in gif.frames.iter().enumerate() {
        if i % 256 == 0 {
            cancelled(&engine.cancel)?;
        }
        let table = gif.table(f);
        let loop_count = match gif.loop_count {
            Some(0) => num(f64::INFINITY),
            Some(n) => num(f64::from(n)),
            None => empty(),
        };
        rows.push(vec![
            Value::Text("GIF".into()),
            Value::Text(gif.version.clone()),
            num(gif.width as f64),
            num(gif.height as f64),
            num(f64::from(table_bits(table.len()))),
            Value::Text("indexed".into()),
            Value::Text(format!("GIF{}", gif.version)),
            if gif.global.is_some() {
                num(f64::from(gif.background) + 1.)
            } else {
                empty()
            },
            num(f64::from(gif.aspect)),
            colormap(table)?,
            Value::Text(if f.interlaced { "yes" } else { "no" }.into()),
            num(f64::from(f.delay)),
            Value::Text(DISPOSAL[usize::from(f.disposal.min(3))].into()),
            f.transparent.map_or_else(empty, |t| num(f64::from(t) + 1.)),
            loop_count,
            num(f.left as f64 + 1.),
            num(f.top as f64 + 1.),
            comment_val.clone(),
        ]);
    }
    Ok((names, rows))
}

#[cfg(test)]
mod tests {
    use super::super::tests::cancel_at;
    use super::*;

    #[test]
    fn lzw_encode_emits_clear_code_and_eoi_and_polls_cancel() {
        let engine = Engine::default();
        let data = lzw_encode(&engine, &[0, 1, 2, 3, 3, 3, 3, 0], 2).unwrap();
        assert!(!data.is_empty());
        // First 3-bit code is Clear (4 = 0b100).
        assert_eq!(data[0] & 0b111, 4);

        // Pseudo-random bytes fill the 12-bit table and trigger clear codes.
        let mut x = 12345u32;
        let noisy: Vec<u8> = (0..10_000)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (x >> 16) as u8
            })
            .collect();
        let encoded = lzw_encode(&engine, &noisy, 8).unwrap();
        assert!(!encoded.is_empty());

        let cancel_engine = Engine::default();
        let _guard = cancel_at(&cancel_engine.cancel, 1);
        let big = vec![0u8; 100_000];
        let err = lzw_encode(&cancel_engine, &big, 2).unwrap_err();
        assert!(err.to_ascii_lowercase().contains("cancel"), "{err}");
    }

    #[test]
    fn parse_rejects_truncated_malformed_and_missing_trailer_without_panic() {
        let engine = Engine::default();
        for bad in [
            b"".as_slice(),
            b"GIF89a",
            b"NOTGIF12345678",
            // Valid header + screen, missing trailer
            b"GIF89a\x02\x00\x02\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff",
            // Trailer with 0 frames
            b"GIF89a\x02\x00\x02\x00\x00\x00\x00;",
            // Unknown block introducer
            b"GIF89a\x02\x00\x02\x00\x00\x00\x00\x99;",
        ] {
            assert!(parse(&engine, bad).is_err());
        }
    }

    #[test]
    fn skip_blocks_polls_cancellation() {
        let engine = Engine::default();
        let _guard = cancel_at(&engine.cancel, 1);
        // 2000 empty-ish 1-byte sub-blocks followed by 0 terminator.
        let mut bytes = Vec::with_capacity(4001);
        for _ in 0..2000 {
            bytes.push(1);
            bytes.push(0xAA);
        }
        bytes.push(0);
        let err = skip_blocks(&engine, &bytes, 0).unwrap_err();
        assert!(err.to_ascii_lowercase().contains("cancel"), "{err}");
    }

    #[test]
    fn mid_write_cancellation_leaves_original_identical_and_no_temp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.gif");
        let original = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00;";
        fs::write(&path, original).unwrap();

        let engine = Engine::default();
        // 256x256 noisy uint8 image -> ~70+ KiB GIF, so atomic_write_checked
        // writes at least one 64 KiB chunk before the 4th poll cancels it.
        let val = Value::Container(crate::Array::Typed(
            crate::TypedArray::from_reals(
                NumericClass::Uint8,
                256,
                256,
                (0..65536).map(|i| ((i * 131 + 17) % 256) as f64),
            )
            .unwrap(),
        ));
        let mut map_data = vec![0.; 256 * 3];
        for i in 0..256 {
            for c in 0..3 {
                map_data[c * 256 + i] = i as f64 / 255.;
            }
        }
        let map_val = Value::Matrix(Matrix::from_column_vec(256, 3, map_data).unwrap());
        // indexed: 1 poll (r=0); lzw_encode: 1 poll (i=0); atomic_write_checked:
        // poll 2 (start), poll 3 (chunk 0), poll 4 (chunk 1 -> cancels mid-write).
        let _guard = cancel_at(&engine.cancel, 4);
        let err = imwrite(&engine, &val, Some(&map_val), &[], &path, 1 << 28).unwrap_err();
        assert!(err.to_ascii_lowercase().contains("cancel"), "{err}");
        assert_eq!(fs::read(&path).unwrap(), original);
        let entries: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1, "no leaked temp file");
    }

    #[cfg(unix)]
    #[test]
    fn destination_symlink_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real.gif");
        let link = dir.path().join("link.gif");
        fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let engine = Engine::default();
        let val = Value::Container(crate::Array::Typed(
            crate::TypedArray::from_reals(NumericClass::Uint8, 1, 2, [0., 1.].into_iter()).unwrap(),
        ));
        let map_val =
            Value::Matrix(Matrix::from_column_vec(2, 3, vec![0., 1., 0., 1., 0., 1.]).unwrap());
        let err = imwrite(&engine, &val, Some(&map_val), &[], &link, 1 << 28).unwrap_err();
        assert!(err.contains("symbolic link"), "{err}");
        assert_eq!(fs::read(&target).unwrap(), b"keep");
    }

    /// Strict test-only GIF LZW decoder for round-trip verification (errors if
    /// the stream ends without an EOI code at the expected width).
    fn lzw_decode_test(data: &[u8], min: u8) -> Result<Vec<u8>> {
        let clear = 1u16 << min;
        let eoi = clear + 1;
        let mut width = min + 1;
        let mut next = eoi + 1;
        let mut table: Vec<Vec<u8>> = (0..clear).map(|i| vec![i as u8]).collect();
        table.push(Vec::new()); // clear
        table.push(Vec::new()); // eoi
        let mut bit_pos = 0usize;
        let read_code = |bit_pos: &mut usize, width: u8| -> Option<u16> {
            let mut val = 0u16;
            for b in 0..width {
                let idx = *bit_pos + usize::from(b);
                let byte = *data.get(idx / 8)?;
                if (byte >> (idx % 8)) & 1 != 0 {
                    val |= 1 << b;
                }
            }
            *bit_pos += usize::from(width);
            Some(val)
        };
        let mut out = Vec::new();
        let mut prev: Option<Vec<u8>> = None;
        let mut saw_eoi = false;
        while let Some(code) = read_code(&mut bit_pos, width) {
            if code == clear {
                table.truncate(usize::from(eoi) + 1);
                width = min + 1;
                next = eoi + 1;
                prev = None;
                continue;
            }
            if code == eoi {
                saw_eoi = true;
                break;
            }
            let entry = if usize::from(code) < table.len() {
                table[usize::from(code)].clone()
            } else if usize::from(code) == table.len() {
                let p = prev.as_ref().ok_or("KwKwK requires prev")?;
                let mut e = p.clone();
                e.push(p[0]);
                e
            } else {
                return Err(format!("LZW out-of-range code {code} >= {}", table.len()));
            };
            out.extend_from_slice(&entry);
            if let Some(p) = prev
                && next < 4096
            {
                let mut new_entry = p;
                new_entry.push(entry[0]);
                table.push(new_entry);
                next += 1;
                if next == (1 << width) && width < 12 {
                    width += 1;
                }
            }
            prev = Some(entry);
        }
        if !saw_eoi {
            return Err("LZW stream ended without EOI code".into());
        }
        Ok(out)
    }

    #[test]
    fn lzw_round_trip_1_2_256_colours_and_clear_reset() {
        let engine = Engine::default();
        // 1-row map (min code size 2, padded to 2 entries), 1 colour.
        let one_row_idx = vec![0u8; 37];
        let encoded_1 = lzw_encode(&engine, &one_row_idx, 2).unwrap();
        assert_eq!(lzw_decode_test(&encoded_1, 2).unwrap(), one_row_idx);

        // 2 colours, min code size 2.
        let two_idx: Vec<u8> = (0..100).map(|i| (i % 2) as u8).collect();
        let encoded_2 = lzw_encode(&engine, &two_idx, 2).unwrap();
        assert_eq!(lzw_decode_test(&encoded_2, 2).unwrap(), two_idx);

        // 256 colours, > 4096 codes (triggers clear-code reset).
        let mut x = 98765u32;
        let many_idx: Vec<u8> = (0..12_000)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (x >> 16) as u8
            })
            .collect();
        let encoded_256 = lzw_encode(&engine, &many_idx, 8).unwrap();
        assert_eq!(lzw_decode_test(&encoded_256, 8).unwrap(), many_idx);

        // Full GIF write with 1-row map -> pads global table to 2 entries, min code size 2.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("one.gif");
        let val = Value::Container(crate::Array::Typed(
            crate::TypedArray::from_reals(NumericClass::Uint8, 2, 3, [0.; 6].into_iter()).unwrap(),
        ));
        let map_val = Value::Matrix(Matrix::from_column_vec(1, 3, vec![0.5, 0.25, 0.75]).unwrap());
        imwrite(&engine, &val, Some(&map_val), &[], &path, 1 << 28).unwrap();
        let raw = fs::read(&path).unwrap();
        // Global table flag 0xF0 => 2^1 = 2 entries (1-row map padded to 2).
        assert_eq!(raw[10] & 0x07, 0);
        // Min code size at byte 13 + 6 (GCT) + 8 (GCE) + 10 (img desc) = 37 is 2.
        assert_eq!(raw[37], 2);
    }

    #[test]
    fn parse_rejects_trailing_bytes_and_handles_delay_and_gif87a_append() {
        let engine = Engine::default();
        let trailing = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00;extra";
        assert!(parse(&engine, trailing).is_err());

        // 0.1 + ulp -> 10; 655.35 accepted; 655.36 rejected.
        let d_eps = Value::Matrix(Matrix::scalar(0.1 + f64::EPSILON));
        let o1 = options(&engine, &[("DelayTime".into(), &d_eps)]).unwrap();
        assert_eq!(o1.delay, 10);
        let d_max = Value::Matrix(Matrix::scalar(655.35));
        let o2 = options(&engine, &[("DelayTime".into(), &d_max)]).unwrap();
        assert_eq!(o2.delay, 65535);
        let d_bad = Value::Matrix(Matrix::scalar(655.36));
        assert!(options(&engine, &[("DelayTime".into(), &d_bad)]).is_err());

        // Append to GIF87a bumps header to GIF89a.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v87.gif");
        let gif87a = b"GIF87a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00;";
        fs::write(&path, gif87a).unwrap();
        let val = Value::Container(crate::Array::Typed(
            crate::TypedArray::from_reals(NumericClass::Uint8, 1, 1, [0.].into_iter()).unwrap(),
        ));
        let map_val = Value::Matrix(Matrix::from_column_vec(1, 3, vec![0., 0., 0.]).unwrap());
        let mode = Value::Text("append".into());
        imwrite(
            &engine,
            &val,
            Some(&map_val),
            &[("WriteMode".into(), &mode)],
            &path,
            1 << 28,
        )
        .unwrap();
        let out = fs::read(&path).unwrap();
        assert!(out.starts_with(b"GIF89a"));
    }

    #[cfg(unix)]
    #[test]
    fn permissions_preserved_on_overwrite_and_append_and_default_on_new() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("perm.gif");
        let engine = Engine::default();
        let val = Value::Container(crate::Array::Typed(
            crate::TypedArray::from_reals(NumericClass::Uint8, 1, 1, [0.].into_iter()).unwrap(),
        ));
        let map_val = Value::Matrix(Matrix::from_column_vec(1, 3, vec![0., 0., 0.]).unwrap());
        imwrite(&engine, &val, Some(&map_val), &[], &path, 1 << 28).unwrap();
        let new_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(new_mode, default_new_file_permissions().mode() & 0o777);

        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        let mode_append = Value::Text("append".into());
        imwrite(
            &engine,
            &val,
            Some(&map_val),
            &[("WriteMode".into(), &mode_append)],
            &path,
            1 << 28,
        )
        .unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );

        imwrite(&engine, &val, Some(&map_val), &[], &path, 1 << 28).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[cfg(unix)]
    #[test]
    fn append_rejects_fifo_without_blocking() {
        use std::io::ErrorKind;
        use std::process::Command;
        use std::sync::mpsc;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe.gif");
        match Command::new("mkfifo").arg(&fifo).status() {
            Ok(status) => assert!(status.success(), "mkfifo failed: {status:?}"),
            Err(e) if e.kind() == ErrorKind::NotFound => return,
            Err(e) => panic!("mkfifo failed: {e}"),
        }

        let fifo_path = fifo.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let engine = Engine::default();
            let val = Value::Container(crate::Array::Typed(
                crate::TypedArray::from_reals(NumericClass::Uint8, 1, 2, [0., 1.].into_iter())
                    .unwrap(),
            ));
            let map_val =
                Value::Matrix(Matrix::from_column_vec(2, 3, vec![0., 1., 0., 1., 0., 1.]).unwrap());
            let mode = Value::Text("append".into());
            let res = imwrite(
                &engine,
                &val,
                Some(&map_val),
                &[("WriteMode".into(), &mode)],
                &fifo_path,
                1 << 28,
            );
            let _ = tx.send(res.err().unwrap_or_default());
        });

        let err = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("imwrite append hung on FIFO");
        assert!(err.contains("is not a regular file"), "unexpected: {err}");
    }

    #[test]
    fn lzw_end_code_bumps_width_at_power_of_two_table_size() {
        let engine = Engine::default();
        let indices = [0u8, 2, 2, 1, 3, 0, 3, 2, 3, 1, 0];
        let encoded = lzw_encode(&engine, &indices, 2).unwrap();
        assert_eq!(lzw_decode_test(&encoded, 2).unwrap(), indices);
        // The old buggy stream (end code written 1 bit short) must fail the strict decoder.
        assert!(lzw_decode_test(&[0x84, 0x14, 0x03, 0x23, 0x13, 0x50], 2).is_err());
    }

    #[test]
    fn append_error_mapping_preserves_cancel_and_frame_limit() {
        let dir = tempfile::tempdir().unwrap();
        let val = Value::Container(crate::Array::Typed(
            crate::TypedArray::from_reals(NumericClass::Uint8, 1, 1, [0.].into_iter()).unwrap(),
        ));
        let map_val = Value::Matrix(Matrix::from_column_vec(1, 3, vec![0., 0., 0.]).unwrap());
        let mode = Value::Text("append".into());

        // 1. Cancellation during parse passes through (not "not a valid GIF file").
        let cancel_path = dir.path().join("cancel.gif");
        let valid = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00;";
        fs::write(&cancel_path, valid).unwrap();
        let cancel_engine = Engine::default();
        // indexed polls once (r=0); lzw_encode for new_frame polls once (i=0);
        // parse polls on the first block (poll 3 -> cancel).
        let _guard = cancel_at(&cancel_engine.cancel, 3);
        let err = imwrite(
            &cancel_engine,
            &val,
            Some(&map_val),
            &[("WriteMode".into(), &mode)],
            &cancel_path,
            1 << 28,
        )
        .unwrap_err();
        assert!(err.to_ascii_lowercase().contains("cancel"), "{err}");
        assert!(!err.contains("not a valid GIF file"), "{err}");

        // 2. A 3000-frame GIF hits the append frame limit with its own message.
        let limit_path = dir.path().join("max3000.gif");
        let mut gif3000 = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();
        let frame = b"\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00";
        for _ in 0..MAX_FRAMES {
            gif3000.extend_from_slice(frame);
        }
        gif3000.push(0x3B);
        fs::write(&limit_path, &gif3000).unwrap();
        let engine = Engine::default();
        let err = imwrite(
            &engine,
            &val,
            Some(&map_val),
            &[("WriteMode".into(), &mode)],
            &limit_path,
            1 << 28,
        )
        .unwrap_err();
        assert!(err.contains("has 3000 frames, the append limit"), "{err}");

        // 3. A 3001-frame GIF passes through parse's frame-limit message unchanged.
        let over_path = dir.path().join("over3000.gif");
        let mut gif3001 = gif3000[..gif3000.len() - 1].to_vec();
        gif3001.extend_from_slice(frame);
        gif3001.push(0x3B);
        fs::write(&over_path, &gif3001).unwrap();
        let err = imwrite(
            &engine,
            &val,
            Some(&map_val),
            &[("WriteMode".into(), &mode)],
            &over_path,
            1 << 28,
        )
        .unwrap_err();
        assert!(err.contains("more than 3000 frames"), "{err}");
        assert!(!err.contains("not a valid GIF file"), "{err}");

        // 4. A damaged file still reports "not a valid GIF file".
        let bad_path = dir.path().join("bad.gif");
        fs::write(&bad_path, b"not a gif").unwrap();
        let err = imwrite(
            &engine,
            &val,
            Some(&map_val),
            &[("WriteMode".into(), &mode)],
            &bad_path,
            1 << 28,
        )
        .unwrap_err();
        assert!(err.contains("not a valid GIF file"), "{err}");
    }

    #[test]
    fn append_charges_budget_before_reading_or_building_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("budget.gif");
        let original = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00;";
        fs::write(&path, original).unwrap();
        let engine = Engine::default();
        let val = Value::Container(crate::Array::Typed(
            crate::TypedArray::from_reals(NumericClass::Uint8, 1, 1, [0.].into_iter()).unwrap(),
        ));
        let map_val = Value::Matrix(Matrix::from_column_vec(1, 3, vec![0., 0., 0.]).unwrap());
        let mode = Value::Text("append".into());
        // Limit larger than `original.len()` (35 B) but smaller than old + new + replacement.
        let err = imwrite(
            &engine,
            &val,
            Some(&map_val),
            &[("WriteMode".into(), &mode)],
            &path,
            100,
        )
        .unwrap_err();
        assert!(err.contains("exceeds the 100-byte limit"), "{err}");
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn before_persist_failure_leaves_destination_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dest.gif");
        fs::write(&path, b"original-bytes").unwrap();
        let err = crate::files::atomic_write_checked_with(
            &path,
            b"replacement-bytes",
            None,
            Some(&|| Err("simulated pre-persist failure".into())),
            || Ok(()),
        )
        .unwrap_err();
        assert!(err.contains("simulated pre-persist failure"), "{err}");
        assert_eq!(fs::read(&path).unwrap(), b"original-bytes");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn imfinfo_background_color_empty_without_global_table() {
        let engine = Engine::default();
        // Global colour table flag clear (packed = 0x00), background byte = 5 (ignored),
        // 1x1 frame with a 2-entry local colour table.
        let no_gct = b"GIF89a\x01\x00\x01\x00\x00\x05\x00\
                       \x2c\x00\x00\x00\x00\x01\x00\x01\x00\x80\x00\x00\x00\xff\xff\xff\
                       \x02\x02\x44\x01\x00;";
        let (names, rows) = info(&engine, no_gct).unwrap();
        let bg_idx = names.iter().position(|&n| n == "BackgroundColor").unwrap();
        assert_eq!(rows[0][bg_idx].dims().as_ref(), &[0, 0]);

        // With global colour table flag set (packed = 0x80) and background byte = 1 -> 2 (1-based).
        let with_gct = b"GIF89a\x01\x00\x01\x00\x80\x01\x00\x00\x00\x00\xff\xff\xff\
                         \x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00;";
        let (_, rows2) = info(&engine, with_gct).unwrap();
        assert_eq!(numbers(&rows2[0][bg_idx]).unwrap(), vec![2.]);
    }

    #[test]
    fn disposal_method_round_trips_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::default();
        let val = Value::Container(crate::Array::Typed(
            crate::TypedArray::from_reals(NumericClass::Uint8, 1, 1, [0.].into_iter()).unwrap(),
        ));
        let map_val = Value::Matrix(Matrix::from_column_vec(1, 3, vec![0., 0., 0.]).unwrap());
        for expected in DISPOSAL {
            let path = dir.path().join(format!("{expected}.gif"));
            // Write using imfinfo's exact casing, then lowercase, then verify imfinfo matches.
            let v_info = Value::Text(expected.into());
            imwrite(
                &engine,
                &val,
                Some(&map_val),
                &[("DisposalMethod".into(), &v_info)],
                &path,
                1 << 28,
            )
            .unwrap();
            let (names, rows) = info(&engine, &fs::read(&path).unwrap()).unwrap();
            let idx = names.iter().position(|&n| n == "DisposalMethod").unwrap();
            assert_eq!(text(&engine, &rows[0][idx]).as_deref(), Some(expected));

            let v_lower = Value::Text(expected.to_ascii_lowercase());
            imwrite(
                &engine,
                &val,
                Some(&map_val),
                &[("DisposalMethod".into(), &v_lower)],
                &path,
                1 << 28,
            )
            .unwrap();
            let (_, rows2) = info(&engine, &fs::read(&path).unwrap()).unwrap();
            assert_eq!(text(&engine, &rows2[0][idx]).as_deref(), Some(expected));
        }
    }

    #[cfg(unix)]
    #[test]
    fn append_toctou_guard_checks_dev_and_inode() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.gif");
        let b = dir.path().join("b.gif");
        fs::write(&a, b"same-size-bytes").unwrap();
        fs::write(&b, b"same-size-bytes").unwrap();
        let ma = fs::symlink_metadata(&a).unwrap();
        let mb = fs::symlink_metadata(&b).unwrap();
        assert!(same_append_target(&ma, &ma));
        assert!(!same_append_target(&ma, &mb));
    }

    #[cfg(unix)]
    #[test]
    fn imwrite_strips_special_mode_bits_on_overwrite_and_append() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("special.gif");
        let engine = Engine::default();
        let val = Value::Container(crate::Array::Typed(
            crate::TypedArray::from_reals(NumericClass::Uint8, 1, 1, [0.].into_iter()).unwrap(),
        ));
        let map_val = Value::Matrix(Matrix::from_column_vec(1, 3, vec![0., 0., 0.]).unwrap());

        imwrite(&engine, &val, Some(&map_val), &[], &path, 1 << 28).unwrap();
        if fs::set_permissions(&path, fs::Permissions::from_mode(0o6755)).is_err() {
            return;
        }
        if fs::metadata(&path).unwrap().permissions().mode() & 0o6000 == 0 {
            return;
        }

        // Overwrite must strip setuid/setgid/sticky bits and keep 0o755.
        imwrite(&engine, &val, Some(&map_val), &[], &path, 1 << 28).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            0o755
        );

        // Append must also strip setuid/setgid/sticky bits and keep 0o755.
        if fs::set_permissions(&path, fs::Permissions::from_mode(0o6755)).is_err() {
            return;
        }
        if fs::metadata(&path).unwrap().permissions().mode() & 0o6000 == 0 {
            return;
        }
        let append = Value::Text("append".into());
        imwrite(
            &engine,
            &val,
            Some(&map_val),
            &[("WriteMode".into(), &append)],
            &path,
            1 << 28,
        )
        .unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            0o755
        );
    }

    #[cfg(unix)]
    #[test]
    fn default_new_file_mode_falls_back_to_0600_when_proc_status_unreadable() {
        assert_eq!(default_new_file_mode_from_proc_status(None), 0o600);
        assert_eq!(
            default_new_file_mode_from_proc_status(Some("Name:\tmatrust\n")),
            0o600
        );
        assert_eq!(
            default_new_file_mode_from_proc_status(Some("Umask:\tinvalid\n")),
            0o600
        );
        assert_eq!(
            default_new_file_mode_from_proc_status(Some("Name:\tmatrust\nUmask:\t0022\n")),
            0o644
        );
        assert_eq!(
            default_new_file_mode_from_proc_status(Some("Umask:\t0077\n")),
            0o600
        );
    }
}
