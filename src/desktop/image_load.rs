//! Bounded raster decoding on the desktop worker; no numerical-engine state.
use eframe::egui::ColorImage;
use image::{ImageDecoder, ImageFormat, ImageReader};
use matrust_core_model::Result;
use std::{
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub const MAX_FILE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_PIXELS: u64 = 32_000_000;
pub const MAX_PREVIEW_PIXELS: f64 = 8_000_000.;
/// Identity of exactly the encoded bytes consumed by the decoder. TIFF retains
/// its existing shared snapshot; other formats retain only this bounded digest.
#[derive(Clone)]
pub struct Original {
    pub digest: [u8; 32],
    pub len: usize,
    pub bytes: Option<std::sync::Arc<Vec<u8>>>,
}
impl Original {
    pub fn identity(bytes: &[u8], cancel: &AtomicBool) -> Result<Self> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err("Original document exceeds 128 MiB".into());
        }
        let mut hash = blake3::Hasher::new();
        for chunk in bytes.chunks(64 * 1024) {
            check(cancel)?;
            hash.update(chunk);
        }
        check(cancel)?;
        Ok(Self {
            digest: *hash.finalize().as_bytes(),
            len: bytes.len(),
            bytes: None,
        })
    }
}
pub struct Preview {
    pub original: Option<Original>,
    pub path: PathBuf,
    pub original_size: [u32; 2],
    pub format: &'static str,
    pub file_bytes: usize,
    pub pixels: ColorImage,
}
pub fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Cancelled".into())
    } else {
        Ok(())
    }
}
pub(super) fn dimensions(width: u32, height: u32, decoded_bytes: u64) -> Result<()> {
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > MAX_PIXELS
        || decoded_bytes > 256 * 1024 * 1024
    {
        return Err(
            "Image exceeds 8192 pixels per side, 32 million pixels, or 256 MiB decoded data".into(),
        );
    }
    Ok(())
}
pub fn read_file(path: &Path, limit: usize, cancel: &AtomicBool) -> Result<Vec<u8>> {
    check(cancel)?;
    let mut file =
        File::open(path).map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(format!(
            "Open a regular image file no larger than {} MiB",
            limit / (1024 * 1024)
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut chunk = [0; 64 * 1024];
    loop {
        check(cancel)?;
        let n = file.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > limit {
            return Err(format!(
                "Image file grew beyond {} MiB",
                limit / (1024 * 1024)
            ));
        }
        let needed = bytes.len() + n;
        if needed > bytes.capacity() {
            let capacity = needed.max(bytes.capacity().saturating_mul(2)).min(limit);
            bytes.reserve_exact(capacity - bytes.len());
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    Ok(bytes)
}
pub(super) fn filename(path: &Path) -> String {
    let name = path.file_name().map(Path::new).unwrap_or(path);
    crate::path_label::display(name)
        .to_string()
        .escape_debug()
        .to_string()
}

pub(super) fn open_error(path: &Path, error: String) -> String {
    if error == "Cancelled" {
        return error;
    }
    format!("Could not preview {}: {error}", filename(path))
}

pub fn load(path: &Path, texture_side: usize, cancel: &AtomicBool) -> Result<Preview> {
    let bytes = read_file(path, MAX_FILE_BYTES, cancel)?;
    let file_bytes = bytes.len();
    let mut reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let format = match reader.format() {
        Some(ImageFormat::Png) => "PNG",
        Some(ImageFormat::Jpeg) => "JPEG",
        Some(ImageFormat::Bmp) => "BMP",
        Some(ImageFormat::Tiff) => "TIFF (first page)",
        _ => return Err("Unrecognized image data. Expected PNG, JPEG, BMP or TIFF.".into()),
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (width, height) = decoder.dimensions();
    dimensions(width, height, decoder.total_bytes())?;
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    check(cancel)?;
    let decoded = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    let original = Original::identity(&bytes, cancel)?;
    drop(bytes);
    let mut preview = prepare(
        decoded,
        orientation,
        path,
        format,
        file_bytes,
        texture_side,
        cancel,
    )?;
    preview.original = Some(original);
    Ok(preview)
}
pub(super) fn prepare(
    mut decoded: image::DynamicImage,
    orientation: image::metadata::Orientation,
    path: &Path,
    format: &'static str,
    file_bytes: usize,
    texture_side: usize,
    cancel: &AtomicBool,
) -> Result<Preview> {
    check(cancel)?;
    decoded.apply_orientation(orientation);
    let original_size = [decoded.width(), decoded.height()];
    let side = texture_side.clamp(1, 4096) as f64;
    let scale = (side / f64::from(decoded.width()))
        .min(side / f64::from(decoded.height()))
        .min(
            (MAX_PREVIEW_PIXELS / (f64::from(decoded.width()) * f64::from(decoded.height())))
                .sqrt(),
        )
        .min(1.);
    if scale < 1. {
        decoded = decoded.thumbnail(
            (f64::from(decoded.width()) * scale).floor().max(1.) as u32,
            (f64::from(decoded.height()) * scale).floor().max(1.) as u32,
        );
    }
    check(cancel)?;
    let size = [decoded.width() as usize, decoded.height() as usize];
    let pixels = match decoded {
        image::DynamicImage::ImageRgb8(rgb) => ColorImage::from_rgb(size, rgb.as_raw()),
        image::DynamicImage::ImageLuma8(gray) => ColorImage::from_gray(size, gray.as_raw()),
        other => {
            let rgba = other.into_rgba8();
            ColorImage::from_rgba_unmultiplied(size, rgba.as_raw())
        }
    };
    check(cancel)?;
    Ok(Preview {
        original: None,
        path: path.to_owned(),
        original_size,
        format,
        file_bytes,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raster_preview_decodes_export_formats_and_preserves_alpha() {
        let dir = tempfile::tempdir().unwrap();
        for (ext, format) in [
            ("png", ImageFormat::Png),
            ("jpg", ImageFormat::Jpeg),
            ("bmp", ImageFormat::Bmp),
            ("tiff", ImageFormat::Tiff),
        ] {
            let path = dir.path().join(format!("solid.{ext}"));
            let image = image::RgbImage::from_pixel(64, 32, image::Rgb([12, 80, 200]));
            image.save_with_format(&path, format).unwrap();
            let preview = load(&path, 4096, &AtomicBool::new(false)).unwrap();
            assert_eq!(preview.original_size, [64, 32]);
            assert_eq!(preview.pixels.size, [64, 32]);
            for pixel in &preview.pixels.pixels {
                let actual = pixel.to_srgba_unmultiplied();
                for (a, b) in actual.into_iter().zip([12, 80, 200, 255]) {
                    assert!(a.abs_diff(b) <= if format == ImageFormat::Jpeg { 3 } else { 0 });
                }
            }
            let reduced = load(&path, 32, &AtomicBool::new(false)).unwrap();
            assert_eq!(reduced.original_size, [64, 32]);
            assert_eq!(reduced.pixels.size, [32, 16]);
        }
        let path = dir.path().join("alpha.png");
        image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 128]))
            .save(&path)
            .unwrap();
        assert_eq!(
            load(&path, 2048, &AtomicBool::new(false))
                .unwrap()
                .pixels
                .pixels[0]
                .to_srgba_unmultiplied(),
            [255, 0, 0, 128]
        );
        let gray = dir.path().join("gray.png");
        image::GrayImage::from_raw(16, 16, (0..=255).collect())
            .unwrap()
            .save(&gray)
            .unwrap();
        let preview = load(&gray, 2048, &AtomicBool::new(false)).unwrap();
        for (i, pixel) in preview.pixels.pixels.iter().enumerate() {
            assert_eq!(*pixel, eframe::egui::Color32::from_gray(i as u8));
        }
        let high = dir.path().join("high.png");
        image::ImageBuffer::<image::Luma<u16>, _>::from_raw(2, 1, vec![0, 65535])
            .unwrap()
            .save(&high)
            .unwrap();
        assert_eq!(
            load(&high, 2048, &AtomicBool::new(false))
                .unwrap()
                .pixels
                .pixels,
            vec![eframe::egui::Color32::BLACK, eframe::egui::Color32::WHITE]
        );
    }
    #[test]
    fn raster_preview_bounds_and_cancellation_reject_before_publication() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        assert!(matches!(load(&path,4096,&AtomicBool::new(true)),Err(e) if e=="Cancelled"));
        std::fs::write(&path, b"invalid image").unwrap();
        assert!(load(&path, 4096, &AtomicBool::new(false)).is_err());
        let file = File::create(&path).unwrap();
        file.set_len(MAX_FILE_BYTES as u64 + 1).unwrap();
        assert!(matches!(load(&path,4096,&AtomicBool::new(false)),Err(e) if e.contains("128 MiB")));
        drop(file);
        image::RgbImage::new(8193, 1).save(&path).unwrap();
        assert!(load(&path, 4096, &AtomicBool::new(false)).is_err());
        assert!(dimensions(8192, 8192, 1).is_err());
        assert!(dimensions(64, 64, 256 * 1024 * 1024 + 1).is_err());
        assert!(dimensions(8000, 4000, 256 * 1024 * 1024).is_ok());
        assert!(dimensions(0, 1, 0).is_err());
    }
    #[test]
    fn raster_preview_applies_exif_orientation_before_reporting_dimensions() {
        use image::ImageEncoder;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rotated.jpg");
        let file = File::create(&path).unwrap();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(file);
        // Little-endian TIFF IFD with one SHORT Orientation=6 (rotate 90 clockwise).
        encoder
            .set_exif_metadata(vec![
                b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0,
                0, 0,
            ])
            .unwrap();
        encoder
            .write_image(&[200; 16 * 8 * 3], 16, 8, image::ExtendedColorType::Rgb8)
            .unwrap();
        let preview = load(&path, 4096, &AtomicBool::new(false)).unwrap();
        assert_eq!(preview.original_size, [8, 16]);
        assert_eq!(preview.pixels.size, [8, 16]);
    }
}
