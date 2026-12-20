//! Tag names and the constant structures of the Tiff object.
//!
//! Numbers are those of the TIFF 6.0 specification, its supplements
//! (TIFF Technical Notes, Adobe PageMaker 6.0 TIFF notes), the GeoTIFF 1.0
//! specification and the LibTIFF pseudo-tag range (65536 and above).

/// Tag names in tag-number order, as `Tiff.getTagNames` lists them.
pub(super) const TAGS: [(&str, u32); 74] = [
    ("SubFileType", 254),
    ("ImageWidth", 256),
    ("ImageLength", 257),
    ("BitsPerSample", 258),
    ("Compression", 259),
    ("Photometric", 262),
    ("Thresholding", 263),
    ("FillOrder", 266),
    ("DocumentName", 269),
    ("ImageDescription", 270),
    ("Make", 271),
    ("Model", 272),
    ("StripOffsets", 273),
    ("Orientation", 274),
    ("SamplesPerPixel", 277),
    ("RowsPerStrip", 278),
    ("StripByteCounts", 279),
    ("MinSampleValue", 280),
    ("MaxSampleValue", 281),
    ("XResolution", 282),
    ("YResolution", 283),
    ("PlanarConfiguration", 284),
    ("PageName", 285),
    ("XPosition", 286),
    ("YPosition", 287),
    ("Group3Options", 292),
    ("Group4Options", 293),
    ("ResolutionUnit", 296),
    ("PageNumber", 297),
    ("TransferFunction", 301),
    ("Software", 305),
    ("DateTime", 306),
    ("Artist", 315),
    ("HostComputer", 316),
    ("WhitePoint", 318),
    ("PrimaryChromaticities", 319),
    ("ColorMap", 320),
    ("HalfToneHints", 321),
    ("TileWidth", 322),
    ("TileLength", 323),
    ("TileOffsets", 324),
    ("TileByteCounts", 325),
    ("SubIFD", 330),
    ("InkSet", 332),
    ("InkNames", 333),
    ("NumberOfInks", 334),
    ("DotRange", 336),
    ("TargetPrinter", 337),
    ("ExtraSamples", 338),
    ("SampleFormat", 339),
    ("SMinSampleValue", 340),
    ("SMaxSampleValue", 341),
    ("YCbCrCoefficients", 529),
    ("YCbCrSubSampling", 530),
    ("YCbCrPositioning", 531),
    ("ReferenceBlackWhite", 532),
    ("XMP", 700),
    ("ImageDepth", 32997),
    ("Copyright", 33432),
    ("ModelPixelScaleTag", 33550),
    ("RichTIFFIPTC", 33723),
    ("ModelTiepointTag", 33922),
    ("ModelTransformationMatrixTag", 34264),
    ("Photoshop", 34377),
    ("ICCProfile", 34675),
    ("GeoKeyDirectoryTag", 34735),
    ("GeoDoubleParamsTag", 34736),
    ("GeoASCIIParamsTag", 34737),
    ("SToNits", 37439),
    ("RPCCoefficientTag", 50844),
    ("JPEGQuality", 65537),
    ("JPEGColorMode", 65538),
    ("ZipQuality", 65557),
    ("SGILogDataFmt", 65560),
];

const COMPRESSION: &[(&str, u32)] = &[
    ("None", 1),
    ("CCITTRLE", 2),
    ("CCITTFax3", 3),
    ("CCITTFax4", 4),
    ("LZW", 5),
    ("OJPEG", 6),
    ("JPEG", 7),
    ("AdobeDeflate", 8),
    ("Next", 32766),
    ("CCITTRLEW", 32771),
    ("PackBits", 32773),
    ("Thunderscan", 32809),
    ("IT8CTPad", 32895),
    ("IT8LW", 32896),
    ("IT8MP", 32897),
    ("IT8BL", 32898),
    ("PixarFilm", 32908),
    ("PixarLog", 32909),
    ("Deflate", 32946),
    ("DCS", 32947),
    ("JBIG", 34661),
    ("SGILog", 34676),
    ("SGILog24", 34677),
    ("JPEG2000", 34712),
    ("JPEG2000_SVS_YCbCr", 33003),
    ("JPEG2000_SVS_RGB", 33005),
];

const PHOTOMETRIC: &[(&str, u32)] = &[
    ("MinIsWhite", 0),
    ("MinIsBlack", 1),
    ("RGB", 2),
    ("Palette", 3),
    ("Mask", 4),
    ("Separated", 5),
    ("YCbCr", 6),
    ("CIELab", 8),
    ("ICCLab", 9),
    ("ITULab", 10),
    ("LogL", 32844),
    ("LogLUV", 32845),
    ("CFA", 32803),
    ("LinearRaw", 34892),
];

/// The constant structures other than TagID, in the order of the class page.
const CONSTANTS: &[(&str, &[(&str, u32)])] = &[
    ("Compression", COMPRESSION),
    (
        "ExtraSamples",
        &[
            ("Unspecified", 0),
            ("AssociatedAlpha", 1),
            ("UnassociatedAlpha", 2),
        ],
    ),
    (
        "Group3Options",
        &[("Encoding2D", 1), ("Uncompressed", 2), ("FillBits", 4)],
    ),
    ("InkSet", &[("CMYK", 1), ("MultiInk", 2)]),
    ("JPEGColorMode", &[("Raw", 0), ("RGB", 1)]),
    (
        "Orientation",
        &[
            ("TopLeft", 1),
            ("TopRight", 2),
            ("BottomRight", 3),
            ("BottomLeft", 4),
            ("LeftTop", 5),
            ("RightTop", 6),
            ("RightBottom", 7),
            ("LeftBottom", 8),
        ],
    ),
    ("Photometric", PHOTOMETRIC),
    ("PlanarConfiguration", &[("Chunky", 1), ("Separate", 2)]),
    (
        "ResolutionUnit",
        &[("None", 1), ("Inch", 2), ("Centimeter", 3)],
    ),
    ("SampleFormat", &[("UInt", 1), ("Int", 2), ("IEEEFP", 3)]),
    ("SGILogDataFmt", &[("Float", 0), ("Bits8", 3)]),
    (
        "SubFileType",
        &[
            ("Default", 0),
            ("ReducedImage", 1),
            ("Page", 2),
            ("Mask", 4),
        ],
    ),
    (
        "Thresholding",
        &[("BiLevel", 1), ("HalfTone", 2), ("ErrorDiffuse", 3)],
    ),
    ("YCbCrPositioning", &[("Centered", 1), ("Cosited", 2)]),
];

/// Names of the constant structures (`Tiff.<name>`), TagID included.
pub(super) fn constant_names() -> impl Iterator<Item = &'static str> {
    CONSTANTS
        .iter()
        .map(|(name, _)| *name)
        .chain(std::iter::once("TagID"))
}

/// Field names and values of `Tiff.<name>`.
pub(super) fn constant(name: &str) -> Option<&'static [(&'static str, u32)]> {
    if name == "TagID" {
        return Some(&TAGS);
    }
    CONSTANTS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, fields)| *fields)
}

/// The number of a tag name (letter case ignored).
pub(super) fn tag_id(name: &str) -> Option<u32> {
    TAGS.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|&(_, id)| id)
}

pub(super) fn tag_name(id: u32) -> Option<&'static str> {
    TAGS.iter().find(|&&(_, n)| n == id).map(|&(name, _)| name)
}

/// `Tiff.<structure>.<field>` for a value of one of the constant structures.
pub(super) fn constant_label(structure: &str, value: u32) -> Option<String> {
    constant(structure)?
        .iter()
        .find(|&&(_, v)| v == value)
        .map(|(field, _)| format!("Tiff.{structure}.{field}"))
}

pub(super) fn compression_name(value: u32) -> String {
    COMPRESSION.iter().find(|&&(_, v)| v == value).map_or_else(
        || value.to_string(),
        |(name, _)| format!("{name} ({value})"),
    )
}
