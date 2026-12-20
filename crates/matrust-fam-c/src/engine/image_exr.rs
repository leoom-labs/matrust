//! OpenEXR files: exrinfo, exrread and exrwrite.
//! Behaviour comes from the public MathWorks function pages only; the codec is the
//! `exr` crate (BSD-3-Clause), compiled with the `openexr` feature (desktop build).
//! Fixtures and expected values: tool/refs/image/image_exr.py (OpenEXR reference
//! library via its Python binding, NumPy casts; YC -> RGB per the OpenEXR
//! TechnicalIntroduction). Reads decode only the requested part at its highest
//! resolution level, block by block, polling the cancellation flag; every output is
//! bounded by the memory budget before it is allocated.
use super::{Engine, Execution, Value};
use crate::Result;

pub fn handles(name: &str) -> bool {
    matches!(name, "exrinfo" | "exrread" | "exrwrite")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let max = match name {
        "exrread" => 2,
        "exrinfo" => 1,
        _ => 0,
    };
    // Statement calls arrive with count 1 even for exrwrite; a real output is refused below.
    if count > max.max(1) {
        return Err(format!("{name}: too many output arguments"));
    }
    #[cfg(feature = "openexr")]
    {
        let values = codec::call(e, name, a, count)?;
        e.check_cancel()?;
        Ok(values)
    }
    #[cfg(not(feature = "openexr"))]
    {
        let _ = a;
        Err(format!(
            "{name}: OpenEXR files need the desktop build; this build has no EXR codec"
        ))
    }
}

#[cfg(feature = "openexr")]
mod codec {
    use super::super::image_basic as basic;
    use super::super::limits;
    use super::{Engine, Value};
    use crate::table_array::{TableArray, TableParts};
    use crate::{
        Array, LogicalMatrix, Matrix, NumericClass, Result, StringArray, StructArray, TypedArray,
    };
    use exr::block::BlockIndex;
    use exr::block::chunk::TileCoordinates;
    use exr::block::reader::ChunksReader;
    use exr::image::{
        AnyChannel, AnyChannels, Blocks, Encoding, FlatSamples, Image, Layer, Levels,
    };
    use exr::math::{RoundingMode, Vec2};
    use exr::meta::attribute::{
        AttributeValue, ChannelDescription, Chromaticities, IntegerBounds, LevelMode, LineOrder,
        SampleType, Text,
    };
    use exr::meta::header::{Header, ImageAttributes, LayerAttributes};
    use exr::meta::{BlockDescription, MetaData};
    use exr::prelude::{Compression, SmallVec, f16};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    /// Largest width or height accepted for a written image or tile.
    const MAX_SIDE: usize = 1 << 24;
    /// Most channels per part accepted on write.
    const MAX_CHANNELS: usize = 1024;

    type Channels = AnyChannels<Levels<FlatSamples>>;

    pub(super) fn call(
        e: &mut Engine,
        name: &str,
        a: &[Value],
        count: usize,
    ) -> Result<Vec<Value>> {
        match name {
            "exrinfo" => Ok(vec![exrinfo(e, a)?]),
            "exrread" => exrread(e, a, count),
            _ => {
                exrwrite(e, a)?;
                Ok(vec![Value::Void])
            }
        }
    }

    // ------------------------------------------------------------- helpers ---

    fn text(e: &Engine, name: &str, what: &str, v: &Value) -> Result<String> {
        basic::text(e, v)
            .ok_or_else(|| format!("{name}: {what} must be a character vector or string scalar"))
    }

    fn texts(e: &Engine, name: &str, what: &str, v: &Value) -> Result<Vec<String>> {
        basic::text_list(e, v).ok_or_else(|| {
            format!("{name}: {what} must be text, a string array or a cell array of text")
        })
    }

    /// Name-value pairs; names are matched case-insensitively.
    fn pairs<'a>(e: &Engine, name: &str, a: &'a [Value]) -> Result<Vec<(String, &'a Value)>> {
        if !a.len().is_multiple_of(2) {
            return Err(format!("{name}: expected name-value pairs"));
        }
        a.chunks(2)
            .map(|p| {
                let key = basic::text(e, &p[0])
                    .ok_or_else(|| format!("{name}: expected a parameter name"))?;
                Ok((key.to_ascii_lowercase(), &p[1]))
            })
            .collect()
    }

    fn string(s: &str) -> Result<Array> {
        Ok(Array::Str(StringArray::scalar(s)?))
    }

    fn strings(list: &[String]) -> Result<Array> {
        StringArray::new(
            list.len(),
            1,
            list.iter()
                .map(|s| Some(Arc::<str>::from(s.as_str())))
                .collect(),
        )
        .map(Array::Str)
    }

    fn row(values: &[f64]) -> Result<Array> {
        Ok(Array::Numeric(Matrix::from_column_vec(
            1,
            values.len(),
            values.to_vec(),
        )?))
    }

    fn scalar(x: f64) -> Result<Array> {
        row(&[x])
    }

    fn structure(e: &Engine, fields: Vec<(String, Array)>) -> Result<Array> {
        let (names, slots): (Vec<_>, Vec<_>) =
            fields.into_iter().map(|(n, v)| (n, Arc::new(v))).unzip();
        Ok(Array::Struct(StructArray::from_slots(
            1, 1, names, slots, &e.cancel,
        )?))
    }

    fn txt(t: &Text) -> String {
        String::from_utf8_lossy(t.bytes()).into_owned()
    }

    fn missing(name: &str, filename: &str, path: &Path) -> Result<()> {
        if path.is_file() {
            Ok(())
        } else {
            Err(format!("{name}: unable to find file '{filename}'"))
        }
    }

    fn read_meta(name: &str, filename: &str, path: &Path) -> Result<MetaData> {
        missing(name, filename, path)?;
        MetaData::read_from_file(path, false)
            .map_err(|err| format!("{name}: '{filename}' is not a readable OpenEXR file ({err})"))
    }

    fn window(b: IntegerBounds) -> [f64; 4] {
        let (x, y) = (f64::from(b.position.x()), f64::from(b.position.y()));
        [x, y, x + b.size.x() as f64 - 1., y + b.size.y() as f64 - 1.]
    }

    fn compression_name(c: Compression) -> &'static str {
        match c {
            Compression::Uncompressed => "None",
            Compression::RLE => "RLE",
            Compression::ZIP1 => "ZIPS",
            Compression::ZIP16 => "ZIP",
            Compression::PIZ => "PIZ",
            Compression::PXR24 => "PXR24",
            Compression::B44 => "B44",
            Compression::B44A => "B44A",
            Compression::DWAA(_) => "DWAA",
            Compression::DWAB(_) => "DWAB",
            Compression::HTJ2K32 => "HTJ2K32",
            Compression::HTJ2K256 => "HTJ2K256",
        }
    }

    fn pixel_type(t: SampleType) -> &'static str {
        match t {
            SampleType::F16 => "half",
            SampleType::F32 => "single",
            SampleType::U32 => "uint32",
        }
    }

    fn part_name(h: &Header) -> String {
        h.own_attributes
            .layer_name
            .as_ref()
            .map(txt)
            .unwrap_or_default()
    }

    // ------------------------------------------------------------- exrinfo ---

    fn exrinfo(e: &Engine, a: &[Value]) -> Result<Value> {
        const NAME: &str = "exrinfo";
        if a.len() != 1 {
            return Err(format!("{NAME}: expected exactly one input, the file name"));
        }
        let filename = text(e, NAME, "filename", &a[0])?;
        let path = e.files_read_path(&filename, "")?;
        let meta = read_meta(NAME, &filename, &path)?;
        let full = std::fs::canonicalize(&path).unwrap_or(path);
        let full = full.to_string_lossy().into_owned();
        let parts = meta.headers.len();
        let mut names = Vec::new();
        let mut slots = Vec::new();
        for header in meta.headers.iter() {
            e.check_cancel()?;
            let fields = part_info(e, header, &full)?;
            if names.is_empty() {
                names = fields.iter().map(|(n, _)| n.clone()).collect();
            }
            slots.extend(fields.into_iter().map(|(_, v)| Arc::new(v)));
        }
        Ok(Value::Container(Array::Struct(StructArray::from_slots(
            parts, 1, names, slots, &e.cancel,
        )?)))
    }

    fn part_info(e: &Engine, h: &Header, full: &str) -> Result<Vec<(String, Array)>> {
        let own = &h.own_attributes;
        let shared = &h.shared_attributes;
        let part_type = match h.blocks {
            BlockDescription::ScanLines => "Scanline",
            BlockDescription::Tiles(_) => "Tiled",
        };
        let line_order = match h.line_order {
            LineOrder::Increasing => "TopDown",
            LineOrder::Decreasing => "BottomUp",
            LineOrder::Unspecified => "Random",
        };
        let views: Vec<String> = match (&own.view_name, &own.multi_view_names) {
            (Some(v), _) => vec![txt(v)],
            (None, Some(list)) if !list.is_empty() => list.iter().map(txt).collect(),
            _ => vec![String::new()],
        };
        let tile = match h.blocks {
            BlockDescription::ScanLines => string("")?,
            BlockDescription::Tiles(t) => structure(
                e,
                vec![
                    ("TileWidth".into(), scalar(t.tile_size.x() as f64)?),
                    ("TileHeight".into(), scalar(t.tile_size.y() as f64)?),
                    (
                        "LevelMode".into(),
                        string(match t.level_mode {
                            LevelMode::Singular => "SingleLevel",
                            LevelMode::MipMap => "MipMapLevels",
                            LevelMode::RipMap => "RipMapLevels",
                        })?,
                    ),
                    (
                        "LevelRoundingMode".into(),
                        string(match t.rounding_mode {
                            RoundingMode::Down => "RoundDown",
                            RoundingMode::Up => "RoundUp",
                        })?,
                    ),
                ],
            )?,
        };
        let data = IntegerBounds::new(own.layer_position, h.layer_size);
        Ok(vec![
            ("FileName".into(), string(full)?),
            ("PartName".into(), string(&part_name(h))?),
            ("PartType".into(), string(part_type)?),
            ("DisplayWindow".into(), row(&window(shared.display_window))?),
            ("DataWindow".into(), row(&window(data))?),
            ("LineOrder".into(), string(line_order)?),
            ("Views".into(), strings(&views)?),
            ("ChannelInfo".into(), channel_table(&h.channels.list)?),
            (
                "Compression".into(),
                string(compression_name(h.compression))?,
            ),
            (
                "ScreenWindowWidth".into(),
                scalar(f64::from(own.screen_window_width))?,
            ),
            (
                "ScreenWindowCenter".into(),
                row(&[
                    f64::from(own.screen_window_center.x()),
                    f64::from(own.screen_window_center.y()),
                ])?,
            ),
            (
                "PixelAspectRatio".into(),
                scalar(f64::from(shared.pixel_aspect))?,
            ),
            ("TileInfo".into(), tile),
            (
                "IsDeepData".into(),
                Array::Logical(LogicalMatrix::from_column_vec(
                    1,
                    1,
                    vec![u8::from(h.deep)],
                    &e.cancel,
                )?),
            ),
            ("AttributeInfo".into(), attribute_info(e, h)?),
        ])
    }

    fn channel_table(list: &[ChannelDescription]) -> Result<Array> {
        let n = list.len();
        let types: Vec<String> = list
            .iter()
            .map(|c| pixel_type(c.sample_type).into())
            .collect();
        let column = |f: &dyn Fn(&ChannelDescription) -> f64| {
            Matrix::from_column_vec(n, 1, list.iter().map(f).collect()).map(Array::Numeric)
        };
        let columns = vec![
            strings(&types)?,
            column(&|c| c.sampling.x() as f64)?,
            column(&|c| c.sampling.y() as f64)?,
        ];
        let mut parts = TableParts::new(
            vec![
                "PixelType".into(),
                "XSubSampling".into(),
                "YSubSampling".into(),
            ],
            columns,
            n,
        );
        parts.row_names = Some(list.iter().map(|c| txt(&c.name)).collect());
        Ok(Array::Table(TableArray::new(parts)?))
    }

    /// A struct field name from an attribute name: invalid characters become '_'.
    fn field_name(raw: &str) -> String {
        let mut s: String = raw
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if !s.starts_with(|c: char| c.is_ascii_alphabetic()) {
            s.insert(0, 'x');
        }
        s.truncate(63);
        s
    }

    /// Optional attributes with plain values (text, numbers, 2-vectors, boxes).
    fn attribute_info(e: &Engine, h: &Header) -> Result<Array> {
        let own = &h.own_attributes;
        let mut fields: Vec<(String, Array)> = Vec::new();
        let mut put = |name: &str, value: Array| {
            let key = field_name(name);
            if !fields.iter().any(|(k, _)| *k == key) {
                fields.push((key, value));
            }
        };
        if let Some(t) = &own.owner {
            put("owner", string(&txt(t))?);
        }
        if let Some(t) = &own.comments {
            put("comments", string(&txt(t))?);
        }
        if let Some(t) = &own.capture_date {
            put("capDate", string(&txt(t))?);
        }
        for (label, v) in [
            ("utcOffset", own.utc_offset),
            ("longitude", own.longitude),
            ("latitude", own.latitude),
            ("altitude", own.altitude),
            ("focus", own.focus),
            ("expTime", own.exposure),
            ("aperture", own.aperture),
            ("isoSpeed", own.iso_speed),
            ("whiteLuminance", own.white_luminance),
        ] {
            if let Some(v) = v {
                put(label, scalar(f64::from(v))?);
            }
        }
        if let Some(c) = &h.shared_attributes.chromaticities {
            put(
                "chromaticities",
                row(&[
                    c.red.x(),
                    c.red.y(),
                    c.green.x(),
                    c.green.y(),
                    c.blue.x(),
                    c.blue.y(),
                    c.white.x(),
                    c.white.y(),
                ]
                .map(f64::from))?,
            );
        }
        let mut other: Vec<(&Text, &AttributeValue)> = own
            .other
            .iter()
            .chain(h.shared_attributes.other.iter())
            .collect();
        other.sort_by(|a, b| a.0.bytes().cmp(b.0.bytes()));
        for (key, value) in other {
            let value = match value {
                AttributeValue::Text(t) => string(&txt(t))?,
                AttributeValue::F32(v) => scalar(f64::from(*v))?,
                AttributeValue::F64(v) => scalar(*v)?,
                AttributeValue::I32(v) => scalar(f64::from(*v))?,
                AttributeValue::IntVec2(v) => row(&[f64::from(v.x()), f64::from(v.y())])?,
                AttributeValue::FloatVec2(v) => row(&[f64::from(v.x()), f64::from(v.y())])?,
                AttributeValue::IntegerBounds(b) => row(&window(*b))?,
                _ => continue,
            };
            put(&txt(key), value);
        }
        structure(e, fields)
    }

    // ------------------------------------------------------------- exrread ---

    fn exrread(e: &mut Engine, a: &[Value], count: usize) -> Result<Vec<Value>> {
        const NAME: &str = "exrread";
        if a.is_empty() {
            return Err(format!("{NAME}: expected a file name"));
        }
        let filename = text(e, NAME, "filename", &a[0])?;
        let mut channels: Option<Vec<String>> = None;
        let mut part_id: Option<&Value> = None;
        for (key, v) in pairs(e, NAME, &a[1..])? {
            match key.as_str() {
                "channels" => channels = Some(texts(e, NAME, "Channels", v)?),
                "partidentifier" => part_id = Some(v),
                _ => {
                    return Err(format!(
                        "{NAME}: unknown parameter '{key}' (expected Channels or PartIdentifier)"
                    ));
                }
            }
        }
        let path = e.files_read_path(&filename, "")?;
        missing(NAME, &filename, &path)?;
        let file = std::fs::File::open(&path)
            .map_err(|err| format!("{NAME}: unable to open '{filename}' ({err})"))?;
        let reader = exr::block::read(std::io::BufReader::new(file), false).map_err(|err| {
            format!("{NAME}: '{filename}' is not a readable OpenEXR file ({err})")
        })?;
        let headers = reader.headers();
        let part = select_part(e, headers, part_id)?;
        let h = &headers[part].clone();
        if h.deep {
            return Err(format!(
                "{NAME}: part {} holds deep data, which exrread does not read",
                part + 1
            ));
        }
        if let Some(c) = h.channels.list.iter().find(|c| c.sampling != Vec2(1, 1)) {
            return Err(format!(
                "{NAME}: channel '{}' is subsampled ({}x{}); subsampled channels are not supported",
                txt(&c.name),
                c.sampling.x(),
                c.sampling.y()
            ));
        }
        let find = |n: &str| h.channels.list.iter().position(|c| c.name == *n);
        let has = |n: &str| find(n).is_some();
        // Output slots: channel index in the part for each output plane.
        let explicit = channels.is_some();
        let mut yc = false;
        let wanted: Vec<String> = match channels {
            Some(list) => {
                if list.is_empty() {
                    return Err(format!("{NAME}: Channels must name at least one channel"));
                }
                for n in &list {
                    if !has(n) {
                        let names: Vec<String> =
                            h.channels.list.iter().map(|c| txt(&c.name)).collect();
                        return Err(format!(
                            "{NAME}: channel '{n}' is not in part {}; its channels are {}",
                            part + 1,
                            names.join(", ")
                        ));
                    }
                }
                list
            }
            None if has("R") && has("G") && has("B") => vec!["R".into(), "G".into(), "B".into()],
            None if has("Y") && has("RY") && has("BY") => {
                if part != 0 {
                    return Err(format!(
                        "{NAME}: part {} holds luminance/chroma (Y, RY, BY) data; specify Channels to read it",
                        part + 1
                    ));
                }
                yc = true;
                vec!["Y".into(), "RY".into(), "BY".into()]
            }
            None if has("Y") => vec!["Y".into()],
            None => {
                return Err(format!(
                    "{NAME}: part {} contains none of the channels R, G, B or Y; specify Channels",
                    part + 1
                ));
            }
        };
        let alpha = !explicit && has("A");
        let sources: Vec<usize> = wanted.iter().map(|n| find(n).unwrap_or(0)).collect();
        let types: Vec<SampleType> = sources
            .iter()
            .map(|&i| h.channels.list[i].sample_type)
            .collect();
        let is_uint = types[0] == SampleType::U32;
        if types.iter().any(|t| (*t == SampleType::U32) != is_uint) {
            return Err(format!(
                "{NAME}: the requested channels mix unsigned-integer and floating-point data; read them separately"
            ));
        }
        let (width, height) = (h.layer_size.x(), h.layer_size.y());
        let planes = sources.len() + usize::from(alpha);
        let units = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(planes))
            .ok_or_else(|| format!("{NAME}: image size overflows"))?;
        if units > limits::memory_units(&e.limits) {
            return Err(limits::memory_error(
                &format!("{NAME}: the {height}-by-{width}-by-{planes} image"),
                &e.limits,
            ));
        }
        basic::admit(NAME, height, width, sources.len())?;
        let mut slot_of = vec![usize::MAX; h.channels.list.len()];
        for (slot, &src) in sources.iter().enumerate() {
            if slot_of[src] == usize::MAX {
                slot_of[src] = slot;
            }
        }
        let alpha_src = if alpha { find("A") } else { None };
        let chroma = h.shared_attributes.chromaticities;
        let mut out = vec![vec![0f64; width * height]; sources.len()];
        let mut alpha_out = alpha_src.map(|_| vec![0f64; width * height]);
        let filtered = reader
            .filter_chunks(false, |_, tile: TileCoordinates, block: BlockIndex| {
                block.layer == part && tile.level_index == Vec2(0, 0)
            })
            .map_err(|err| format!("{NAME}: '{filename}' is damaged ({err})"))?;
        let mut blocks = filtered.sequential_decompressor(false);
        let sample_types: Vec<SampleType> = h.channels.list.iter().map(|c| c.sample_type).collect();
        for block in &mut blocks {
            e.check_cancel()?;
            let block = block
                .map_err(|err| format!("{NAME}: '{filename}' could not be decoded ({err})"))?;
            let BlockIndex {
                pixel_position: p,
                pixel_size: s,
                ..
            } = block.index;
            if p.x() + s.x() > width || p.y() + s.y() > height {
                return Err(format!(
                    "{NAME}: '{filename}' has a block outside its data window"
                ));
            }
            let line_bytes: usize = sample_types
                .iter()
                .map(|t| t.bytes_per_sample() * s.x())
                .sum();
            if block.data.len() != line_bytes * s.y() {
                return Err(format!(
                    "{NAME}: '{filename}' has a block of unexpected size"
                ));
            }
            let mut at = 0;
            for line in 0..s.y() {
                let yy = p.y() + line;
                for (ch, &t) in sample_types.iter().enumerate() {
                    let bytes = t.bytes_per_sample();
                    let slot = slot_of[ch];
                    let is_alpha = alpha_src == Some(ch);
                    if slot == usize::MAX && !is_alpha {
                        at += bytes * s.x();
                        continue;
                    }
                    for i in 0..s.x() {
                        let raw = &block.data[at..at + bytes];
                        at += bytes;
                        let v = match t {
                            SampleType::F16 => {
                                f16::from_bits(u16::from_ne_bytes([raw[0], raw[1]])).to_f64()
                            }
                            SampleType::F32 => {
                                f64::from(f32::from_ne_bytes([raw[0], raw[1], raw[2], raw[3]]))
                            }
                            SampleType::U32 => {
                                f64::from(u32::from_ne_bytes([raw[0], raw[1], raw[2], raw[3]]))
                            }
                        };
                        let index = (p.x() + i) * height + yy;
                        if slot != usize::MAX {
                            out[slot][index] = v;
                        }
                        if is_alpha && let Some(al) = alpha_out.as_mut() {
                            al[index] = v;
                        }
                    }
                }
            }
        }
        // Channels named twice in Channels share one source plane.
        for (slot, &src) in sources.iter().enumerate() {
            let first = slot_of[src];
            if first != slot {
                out[slot] = out[first].clone();
            }
        }
        if yc {
            out = yc_to_rgb(out, chroma);
        }
        let class = if is_uint {
            NumericClass::Uint32
        } else {
            NumericClass::Single
        };
        let c = out.len();
        let image = typed(class, height, width, c, out.into_iter().flatten())?;
        let mut values = vec![image];
        if count > 1 {
            values.push(match alpha_out {
                Some(al) => typed(class, height, width, 1, al.into_iter())?,
                None => Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new())?),
            });
        }
        Ok(values)
    }

    fn typed(
        class: NumericClass,
        h: usize,
        w: usize,
        c: usize,
        data: impl Iterator<Item = f64>,
    ) -> Result<Value> {
        let t = TypedArray::from_reals(class, h, w * c, data)?;
        let t = if c > 1 { t.with_dims(&[h, w, c])? } else { t };
        Ok(Value::Container(Array::Typed(t)))
    }

    fn select_part(e: &Engine, headers: &[Header], id: Option<&Value>) -> Result<usize> {
        const NAME: &str = "exrread";
        let p = headers.len();
        let Some(id) = id else { return Ok(0) };
        if let Some(name) = basic::text(e, id) {
            let hits: Vec<usize> = (0..p).filter(|&i| part_name(&headers[i]) == name).collect();
            return match hits.as_slice() {
                [one] => Ok(*one),
                [] => Err(format!("{NAME}: the file has no part named '{name}'")),
                _ => Err(format!(
                    "{NAME}: {} parts are named '{name}'; use a numeric PartIdentifier",
                    hits.len()
                )),
            };
        }
        let n = basic::numbers(id).filter(|n| n.len() == 1).map(|n| n[0]);
        match n {
            Some(k) if k.fract() == 0. && k >= 1. && k <= p as f64 => Ok(k as usize - 1),
            Some(_) => Err(format!(
                "{NAME}: PartIdentifier must be an integer from 1 to {p}"
            )),
            None => Err(format!(
                "{NAME}: PartIdentifier must be a part index or a part name"
            )),
        }
    }

    /// Luminance weights Yw: the Y row of the RGB -> XYZ matrix of the primaries.
    fn luminance_weights(c: Option<Chromaticities>) -> [f64; 3] {
        let (prim, white) = match c {
            Some(c) => (
                [c.red, c.green, c.blue].map(|v| (f64::from(v.x()), f64::from(v.y()))),
                (f64::from(c.white.x()), f64::from(c.white.y())),
            ),
            // Rec. ITU-R BT.709 primaries, D65 white (the OpenEXR default).
            None => ([(0.64, 0.33), (0.30, 0.60), (0.15, 0.06)], (0.3127, 0.3290)),
        };
        let m = nalgebra::Matrix3::from_fn(|r, col| {
            let (x, y) = prim[col];
            [x / y, 1., (1. - x - y) / y][r]
        });
        let w = nalgebra::Vector3::new(white.0 / white.1, 1., (1. - white.0 - white.1) / white.1);
        let s = m
            .lu()
            .solve(&w)
            .unwrap_or_else(|| nalgebra::Vector3::new(0.2126, 0.7152, 0.0722));
        [m[(1, 0)] * s[0], m[(1, 1)] * s[1], m[(1, 2)] * s[2]]
    }

    /// OpenEXR luminance/chroma to RGB: r = (RY+1)Y, b = (BY+1)Y, g = (Y - r Yw_r - b Yw_b)/Yw_g.
    fn yc_to_rgb(planes: Vec<Vec<f64>>, c: Option<Chromaticities>) -> Vec<Vec<f64>> {
        let yw = luminance_weights(c);
        let (y, ry, by) = (&planes[0], &planes[1], &planes[2]);
        let r: Vec<f64> = y.iter().zip(ry).map(|(y, ry)| (ry + 1.) * y).collect();
        let b: Vec<f64> = y.iter().zip(by).map(|(y, by)| (by + 1.) * y).collect();
        let g = (0..y.len())
            .map(|i| (y[i] - r[i] * yw[0] - b[i] * yw[2]) / yw[1])
            .collect();
        vec![r, g, b]
    }

    // ------------------------------------------------------------ exrwrite ---

    #[derive(Clone, Copy, PartialEq)]
    enum Out {
        Half,
        Single,
        Uint32,
    }

    /// Double to half, correctly rounded (nearest, ties to even) in one step; the `half`
    /// crate's `from_f64` rounds through single first, which can round twice.
    fn half(x: f64) -> f16 {
        let sign: u16 = if x.is_sign_negative() { 0x8000 } else { 0 };
        let a = x.abs();
        let bits = if a.is_nan() {
            0x7e00
        } else if a >= 65520. {
            // 65520 is halfway between 65504 (largest half) and 2^16: ties go to even, Inf.
            0x7c00
        } else if a < 2f64.powi(-14) {
            // Subnormal (or zero): units of 2^-24; 1024 units carry into the smallest normal.
            (a * 2f64.powi(24)).round_ties_even() as u16
        } else {
            let e = ((a.to_bits() >> 52) & 0x7ff) as i32 - 1023;
            let m = ((a * 2f64.powi(-e) - 1.) * 1024.).round_ties_even() as u16;
            // m == 1024 carries into the exponent field, as the bit layout intends.
            (((e + 15) as u16) << 10) + m
        };
        f16::from_bits(sign | bits)
    }

    fn samples(kind: Out, plane: &[f64], h: usize, w: usize) -> FlatSamples {
        // Row-major (y, x) from column-major (row, column).
        let at = |k: usize| plane[(k % w) * h + k / w];
        let n = h * w;
        match kind {
            Out::Half => FlatSamples::F16((0..n).map(|k| half(at(k))).collect()),
            Out::Single => FlatSamples::F32((0..n).map(|k| at(k) as f32).collect()),
            Out::Uint32 => FlatSamples::U32(
                (0..n)
                    .map(|k| {
                        let v = at(k);
                        if v.is_nan() {
                            0
                        } else {
                            v.round().clamp(0., f64::from(u32::MAX)) as u32
                        }
                    })
                    .collect(),
            ),
        }
    }

    fn window_arg(name: &str, what: &str, v: &Value) -> Result<IntegerBounds> {
        let n = basic::numbers(v).unwrap_or_default();
        if n.len() != 4
            || n.iter()
                .any(|x| x.fract() != 0. || x.abs() > f64::from(i32::MAX / 2))
        {
            return Err(format!(
                "{name}: {what} must be a 4-element vector of integers [xstart ystart xend yend]"
            ));
        }
        if n[2] < n[0] || n[3] < n[1] {
            return Err(format!(
                "{name}: {what} end coordinates must not be less than its start coordinates"
            ));
        }
        Ok(IntegerBounds::new(
            Vec2(n[0] as i32, n[1] as i32),
            Vec2((n[2] - n[0]) as usize + 1, (n[3] - n[1]) as usize + 1),
        ))
    }

    fn compression_arg(name: &str, s: &str) -> Result<Compression> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "none" => Compression::Uncompressed,
            "rle" => Compression::RLE,
            "zips" => Compression::ZIP1,
            "zip" => Compression::ZIP16,
            "piz" => Compression::PIZ,
            "pxr24" => Compression::PXR24,
            "b44" => Compression::B44,
            "b44a" => Compression::B44A,
            "dwaa" => Compression::DWAA(None),
            "dwab" => Compression::DWAB(None),
            _ => {
                return Err(format!(
                    "{name}: Compression must be one of \"ZIP\", \"None\", \"RLE\", \"ZIPS\", \"PIZ\", \"PXR24\", \"B44\", \"B44A\", \"DWAA\" or \"DWAB\""
                ));
            }
        })
    }

    fn flag(name: &str, what: &str, v: &Value) -> Result<bool> {
        match basic::numbers(v).as_deref() {
            Some([x]) if *x == 0. || *x == 1. => Ok(*x == 1.),
            _ => Err(format!("{name}: {what} must be true or false")),
        }
    }

    /// Image planes (column-major H x W) of a numeric array or a cell array of matrices.
    fn planes(e: &Engine, name: &str, v: &Value) -> Result<(usize, usize, Vec<Vec<f64>>, bool)> {
        let one = |v: &Value, what: &str| -> Result<basic::Img> {
            if matches!(v, Value::Logical(_) | Value::Container(Array::Logical(_))) {
                return Err(format!("{name}: {what} must be numeric, not logical"));
            }
            basic::image(e, name, v)
        };
        if let Value::Container(Array::Cell(cell)) = v {
            if cell.is_empty() || cell.len() > MAX_CHANNELS {
                return Err(format!(
                    "{name}: a cell array image needs 1 to {MAX_CHANNELS} matrices"
                ));
            }
            let mut out = Vec::with_capacity(cell.len());
            let mut size = None;
            for i in 0..cell.len() {
                e.check_cancel()?;
                let item = Value::from(cell.get_linear(i)?.as_ref().clone());
                let img = one(&item, "each cell")?;
                if img.c != 1 {
                    return Err(format!("{name}: each cell of I must hold a 2-D matrix"));
                }
                if size.is_some_and(|s| s != (img.h, img.w)) {
                    return Err(format!(
                        "{name}: every matrix in the cell array must have the same size"
                    ));
                }
                size = Some((img.h, img.w));
                out.push(img.data);
            }
            let (h, w) = size.unwrap_or((0, 0));
            return Ok((h, w, out, true));
        }
        let img = one(v, "I")?;
        if img.c > MAX_CHANNELS {
            return Err(format!(
                "{name}: at most {MAX_CHANNELS} channels are supported"
            ));
        }
        let plane = img.h * img.w;
        let out = (0..img.c)
            .map(|k| img.data[k * plane..(k + 1) * plane].to_vec())
            .collect();
        Ok((img.h, img.w, out, false))
    }

    fn out_type(name: &str, s: &str) -> Result<Out> {
        match s.to_ascii_lowercase().as_str() {
            "half" => Ok(Out::Half),
            "single" => Ok(Out::Single),
            "uint32" => Ok(Out::Uint32),
            _ => Err(format!(
                "{name}: OutputType must be \"half\", \"single\" or \"uint32\""
            )),
        }
    }

    fn new_text(name: &str, what: &str, s: &str) -> Result<Text> {
        Text::new_or_none(s)
            .ok_or_else(|| format!("{name}: {what} '{s}' cannot be stored in an EXR header"))
    }

    fn exrwrite(e: &mut Engine, a: &[Value]) -> Result<()> {
        const NAME: &str = "exrwrite";
        if a.len() < 2 {
            return Err(format!("{NAME}: expected an image and a file name"));
        }
        let filename = text(e, NAME, "filename", &a[1])?;
        if !Path::new(&filename)
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("exr"))
        {
            return Err(format!(
                "{NAME}: the file name must include the extension .exr"
            ));
        }
        let (h, w, mut data, from_cell) = planes(e, NAME, &a[0])?;
        if h == 0 || w == 0 {
            return Err(format!("{NAME}: the image must not be empty"));
        }
        if h > MAX_SIDE || w > MAX_SIDE {
            return Err(format!(
                "{NAME}: images wider or taller than {MAX_SIDE} pixels are not supported"
            ));
        }
        let c = data.len();
        let mut alpha = None;
        let mut channels = None;
        let mut types = None;
        let mut compression = Compression::ZIP16;
        let mut line_order = LineOrder::Increasing;
        let mut tiles = None;
        let mut display = None;
        let mut data_window = None;
        let mut append = false;
        let mut part = String::new();
        let mut view = String::new();
        for (key, v) in pairs(e, NAME, &a[2..])? {
            match key.as_str() {
                "alpha" => {
                    if !v.dims().contains(&0) {
                        if matches!(v, Value::Logical(_) | Value::Container(Array::Logical(_))) {
                            return Err(format!("{NAME}: Alpha must be numeric"));
                        }
                        let img = basic::image(e, NAME, v)?;
                        if img.c != 1 || img.h != h || img.w != w {
                            return Err(format!(
                                "{NAME}: Alpha must be a {h}-by-{w} matrix, the size of I"
                            ));
                        }
                        alpha = Some(img.data);
                    }
                }
                "channels" => {
                    let list = texts(e, NAME, "Channels", v)?;
                    channels = Some(list);
                }
                "outputtype" => {
                    let list = texts(e, NAME, "OutputType", v)?;
                    types = Some(
                        list.iter()
                            .map(|s| out_type(NAME, s))
                            .collect::<Result<Vec<_>>>()?,
                    );
                }
                "compression" => {
                    compression = compression_arg(NAME, &text(e, NAME, "Compression", v)?)?
                }
                "lineorder" => {
                    line_order = match text(e, NAME, "LineOrder", v)?.to_ascii_lowercase().as_str()
                    {
                        "topdown" => LineOrder::Increasing,
                        "bottomup" => LineOrder::Decreasing,
                        _ => {
                            return Err(format!(
                                "{NAME}: LineOrder must be \"TopDown\" or \"BottomUp\""
                            ));
                        }
                    }
                }
                "tiledimensions" => {
                    let n = basic::numbers(v).unwrap_or_default();
                    if n.len() != 2 || n.iter().any(|x| x.fract() != 0. || *x < 1.) {
                        return Err(format!(
                            "{NAME}: TileDimensions must be [tileWidth tileHeight], positive integers"
                        ));
                    }
                    if n[0] > w as f64 || n[1] > h as f64 {
                        return Err(format!(
                            "{NAME}: TileDimensions [{} {}] must not exceed the image width {w} and height {h}",
                            n[0], n[1]
                        ));
                    }
                    tiles = Some(Vec2(n[0] as usize, n[1] as usize));
                }
                "displaywindow" => display = Some(window_arg(NAME, "DisplayWindow", v)?),
                "datawindow" => data_window = Some(window_arg(NAME, "DataWindow", v)?),
                "appendtofile" => append = flag(NAME, "AppendToFile", v)?,
                "partname" => part = text(e, NAME, "PartName", v)?,
                "viewname" => view = text(e, NAME, "ViewName", v)?,
                "attributes" => {
                    if !v.dims().contains(&0) {
                        return Err(format!("{NAME}: writing Attributes is not supported yet"));
                    }
                }
                _ => {
                    return Err(format!(
                        "{NAME}: unknown parameter '{key}' (expected Alpha, Channels, Compression, DataWindow, DisplayWindow, LineOrder, OutputType, TileDimensions, AppendToFile, PartName, ViewName or Attributes)"
                    ));
                }
            }
        }
        let mut names = match channels {
            Some(list) => list,
            None if c == 1 => vec!["Y".into()],
            None if c == 3 => vec!["R".into(), "G".into(), "B".into()],
            None => {
                return Err(format!(
                    "{NAME}: I has {c} channels; specify Channels to label them"
                ));
            }
        };
        if names.len() != c {
            return Err(format!(
                "{NAME}: Channels has {} labels but I has {c} channels",
                names.len()
            ));
        }
        for (i, n) in names.iter().enumerate() {
            if n.is_empty() {
                return Err(format!("{NAME}: channel labels must be nonempty"));
            }
            if names[..i].contains(n) {
                return Err(format!(
                    "{NAME}: channel label '{n}' is repeated; labels must be unique"
                ));
            }
        }
        let mut kinds = match types {
            None => vec![Out::Half; c],
            Some(t) if t.len() == 1 => vec![t[0]; c],
            Some(t) if t.len() == c => {
                if !from_cell && t.iter().any(|k| *k != t[0]) {
                    return Err(format!(
                        "{NAME}: when I is a numeric array, all channels must have the same OutputType"
                    ));
                }
                t
            }
            Some(t) => {
                return Err(format!(
                    "{NAME}: OutputType has {} entries; give 1 or {c}",
                    t.len()
                ));
            }
        };
        if let Some(al) = alpha.take() {
            if names.iter().any(|n| n == "A") {
                return Err(format!(
                    "{NAME}: Alpha cannot be given when Channels already contains \"A\""
                ));
            }
            names.push("A".into());
            kinds.push(kinds[0]);
            data.push(al);
        }
        let data_window = match data_window {
            Some(b) if b.size != Vec2(w, h) => {
                return Err(format!(
                    "{NAME}: DataWindow describes a {}-by-{} window but I is {h}-by-{w}",
                    b.size.y(),
                    b.size.x()
                ));
            }
            Some(b) => b,
            None => IntegerBounds::new(Vec2(0, 0), Vec2(w, h)),
        };
        let mut list: SmallVec<[AnyChannel<Levels<FlatSamples>>; 4]> = SmallVec::new();
        for ((n, plane), kind) in names.iter().zip(&data).zip(&kinds) {
            e.check_cancel()?;
            list.push(AnyChannel::new(
                new_text(NAME, "channel label", n)?,
                Levels::Singular(samples(*kind, plane, h, w)),
            ));
        }
        drop(data);
        let mut attributes = LayerAttributes {
            layer_position: data_window.position,
            ..LayerAttributes::default()
        };
        if !part.is_empty() {
            attributes.layer_name = Some(new_text(NAME, "PartName", &part)?);
        }
        if !view.is_empty() {
            attributes.view_name = Some(new_text(NAME, "ViewName", &view)?);
        }
        let encoding = Encoding {
            compression,
            blocks: tiles.map_or(Blocks::ScanLines, Blocks::Tiles),
            line_order,
        };
        let layer = Layer::new(Vec2(w, h), attributes, encoding, AnyChannels::sort(list));
        let path = e.file_path(&filename, "")?;
        let (image_attributes, mut layers) = if append && path.is_file() {
            existing(e, &filename, &path, display)?
        } else {
            let display = display.unwrap_or_else(|| IntegerBounds::new(Vec2(0, 0), Vec2(w, h)));
            (ImageAttributes::new(display), SmallVec::new())
        };
        let mut layer = layer;
        if append && !layers.is_empty() {
            if layers.len() == 1 && layers[0].attributes.layer_name.is_none() {
                layers[0].attributes.layer_name = Some(Text::from("Part_0"));
            }
            if layer.attributes.layer_name.is_none() {
                layer.attributes.layer_name = Some(new_text(
                    NAME,
                    "PartName",
                    &format!("Part_{}", layers.len()),
                )?);
            }
        }
        layers.push(layer);
        e.check_cancel()?;
        let image = Image::from_layers(image_attributes, layers);
        use exr::prelude::WritableImage;
        let temp = temp_path(&path);
        let written = image
            .write()
            .non_parallel()
            .to_file(&temp)
            .map_err(|err| format!("{NAME}: unable to write '{filename}' ({err})"));
        if let Err(err) = written {
            let _ = std::fs::remove_file(&temp);
            return Err(err);
        }
        let result =
            std::fs::rename(&temp, &path).or_else(|_| std::fs::copy(&temp, &path).map(|_| ()));
        let _ = std::fs::remove_file(&temp);
        result.map_err(|err| format!("{NAME}: unable to write '{filename}' ({err})"))
    }

    fn temp_path(_path: &Path) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "matrust-exr-{}-{}.partial",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    /// The parts of an existing file, for AppendToFile (all levels kept).
    fn existing(
        e: &Engine,
        filename: &str,
        path: &Path,
        display: Option<IntegerBounds>,
    ) -> Result<(ImageAttributes, SmallVec<[Layer<Channels>; 2]>)> {
        const NAME: &str = "exrwrite";
        let meta = read_meta(NAME, filename, path)?;
        let mut units = 0usize;
        for h in meta.headers.iter() {
            if h.deep {
                return Err(format!(
                    "{NAME}: cannot append to '{filename}': it holds deep data"
                ));
            }
            // Mip/rip levels add at most 3x the full-resolution samples.
            let n = h
                .layer_size
                .area()
                .saturating_mul(h.channels.list.len())
                .saturating_mul(3);
            units = units.saturating_add(n);
        }
        if units > limits::memory_units(&e.limits) {
            return Err(limits::memory_error(
                &format!("{NAME}: appending to '{filename}'"),
                &e.limits,
            ));
        }
        use exr::prelude::{ReadChannels, ReadLayers};
        let image = exr::prelude::read()
            .no_deep_data()
            .all_resolution_levels()
            .all_channels()
            .all_layers()
            .all_attributes()
            .non_parallel()
            .from_file(path)
            .map_err(|err| format!("{NAME}: cannot append to '{filename}' ({err})"))?;
        if let Some(d) = display
            && d != image.attributes.display_window
        {
            return Err(format!(
                "{NAME}: DisplayWindow must match the display window of the existing parts of '{filename}' when appending"
            ));
        }
        Ok((image.attributes, image.layer_data))
    }
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_exr` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_exr, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_exr::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_exr::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
