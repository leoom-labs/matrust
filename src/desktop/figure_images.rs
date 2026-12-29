//! Image objects (`image`, `imagesc`, `imshow`) on the desktop: one
//! nearest-neighbour texture per image, cached in egui memory and rebuilt only
//! when its data, colormap, CLim or orientation change. The `-batch` PNG draws
//! the same raster through `matrust::plot::screen_raster`.
use eframe::egui;
use matrust::plot::{Axes, ImageObject, screen_raster};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// The texture of one image and what it was drawn from. The data is held as
/// well: while it lives, no other image can get its memory address.
#[derive(Clone)]
struct Drawn {
    data: Arc<[f64]>,
    key: u64,
    texture: egui::TextureHandle,
}

/// The textures of one plot, by position among its images.
type Textures = Vec<Option<Drawn>>;

fn cache_id(plot_id: egui::Id) -> egui::Id {
    plot_id.with("matrust_images")
}

/// Whether row 1 lands at the bottom and column 1 at the right.
fn flips(axes: &Axes, image: &ImageObject) -> (bool, bool) {
    let (ex, ey) = image.edges();
    let row1_top = axes.extras.y_reversed == (ey[0] < ey[1]);
    (!row1_top, ex[0] > ex[1])
}

/// The pixels of an image as it lies on the screen. A picture that changes
/// often makes them away from the window's thread.
pub(super) fn pixels(axes: &Axes, image: &ImageObject) -> egui::ColorImage {
    let map = axes.extras.effective_colormap();
    let (flip_rows, flip_cols) = flips(axes, image);
    let rgb = screen_raster(
        image,
        &map,
        axes.extras.color_limits(),
        flip_rows,
        flip_cols,
    );
    egui::ColorImage::from_rgb([image.cols, image.rows], &rgb)
}

/// Adds the axes' ordinary images to the plot background.
pub(super) fn add(ui: &mut egui_plot::PlotUi<'_>, axes: &Axes, plot_id: egui::Id) {
    let extras = &axes.extras;
    let ctx = ui.ctx().clone();
    if extras.images.is_empty() {
        forget(&ctx, plot_id);
        return;
    }
    let mut textures = ctx.data_mut(|d| {
        d.remove_temp::<Textures>(cache_id(plot_id))
            .unwrap_or_default()
    });
    textures.resize(extras.images.len(), None);
    let map = extras.effective_colormap();
    let clim = extras.color_limits();
    for (k, image) in extras.images.iter().enumerate() {
        if !image.visible || image.rows == 0 || image.cols == 0 {
            continue;
        }
        let (ex, ey) = image.edges();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (image.rows, image.cols, flips(axes, image)).hash(&mut hasher);
        format!("{:?}", image.mapping).hash(&mut hasher);
        clim.map(f64::to_bits).hash(&mut hasher);
        for row in map.iter() {
            row.map(f64::to_bits).hash(&mut hasher);
        }
        let key = hasher.finish();
        let drawn = match textures[k].take() {
            Some(drawn) if drawn.key == key && Arc::ptr_eq(&drawn.data, &image.data) => drawn,
            _ => Drawn {
                data: image.data.clone(),
                key,
                texture: ctx.load_texture(
                    format!("matrust-image-{k}"),
                    pixels(axes, image),
                    egui::TextureOptions::NEAREST,
                ),
            },
        };
        let center = egui_plot::PlotPoint::new((ex[0] + ex[1]) / 2., (ey[0] + ey[1]) / 2.);
        let size = egui::vec2((ex[1] - ex[0]).abs() as f32, (ey[1] - ey[0]).abs() as f32);
        ui.image(
            egui_plot::PlotImage::new("", drawn.texture.id(), center, size).allow_hover(false),
        );
        textures[k] = Some(drawn);
    }
    ctx.data_mut(|d| d.insert_temp(cache_id(plot_id), textures));
}

/// Drops the textures of a plot that is gone or shows no image any more.
pub(super) fn forget(ctx: &egui::Context, plot_id: egui::Id) {
    ctx.data_mut(|d| d.remove::<Textures>(cache_id(plot_id)));
}

/// The data an image of a plot was last drawn from.
#[cfg(test)]
pub(super) fn drawn(ctx: &egui::Context, plot_id: egui::Id, k: usize) -> Option<Arc<[f64]>> {
    let textures = ctx.data(|d| d.get_temp::<Textures>(cache_id(plot_id)))?;
    Some(textures.get(k)?.as_ref()?.data.clone())
}

/// The texture an image of a plot was last drawn with.
#[cfg(test)]
pub(super) fn texture(ctx: &egui::Context, plot_id: egui::Id, k: usize) -> Option<egui::TextureId> {
    let textures = ctx.data(|d| d.get_temp::<Textures>(cache_id(plot_id)))?;
    Some(textures.get(k)?.as_ref()?.texture.id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrust::plot::ImageMapping;
    use std::sync::Weak;

    fn gray(value: f64) -> Arc<[f64]> {
        vec![value; 64 * 64 * 3].into()
    }

    /// Draws the pictures and returns the middle pixel of every new texture.
    fn draw(ctx: &egui::Context, images: Vec<ImageObject>) -> Vec<egui::Color32> {
        let mut axes = Axes::default();
        axes.extras.images = images;
        let id = egui::Id::new("image_cache_test");
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300., 300.),
                )),
                ..Default::default()
            },
            |ui| {
                egui_plot::Plot::new(id).show(ui, |plot| add(plot, &axes, id));
            },
        );
        output
            .textures_delta
            .set
            .iter()
            .filter(|(id, _)| **id != egui::TextureId::default())
            .flat_map(|(_, updates)| updates)
            .map(|update| {
                let egui::ImageData::Color(image) = &update.image;
                image[(32, 32)]
            })
            .collect()
    }

    fn picture(data: Arc<[f64]>) -> ImageObject {
        ImageObject::new(64, 64, data, ImageMapping::TrueColor { full_scale: 1. })
    }

    /// The first picture is freed before the second one is made. Without the
    /// data held beside the texture the second one gets its memory, and the
    /// first picture stays on the screen.
    #[test]
    fn a_new_picture_in_the_memory_of_the_old_one_is_drawn() {
        let ctx = egui::Context::default();
        let first = gray(0.);
        let address = Arc::as_ptr(&first) as *const f64 as usize;
        assert_eq!(
            draw(&ctx, vec![picture(first)]),
            [egui::Color32::from_gray(0)]
        );
        let mut held = Vec::new();
        for _ in 0..64 {
            let data = gray(1.);
            let reused = Arc::as_ptr(&data) as *const f64 as usize == address;
            held.push(data);
            if reused {
                break;
            }
        }
        let second = held.pop().unwrap();
        assert_eq!(
            draw(&ctx, vec![picture(second.clone())]),
            [egui::Color32::from_gray(255)]
        );
        // The same picture again needs no new texture.
        assert!(draw(&ctx, vec![picture(second)]).is_empty());
    }

    /// A video of 200 pictures: one picture and one texture stay, not 200.
    #[test]
    fn a_running_video_keeps_only_the_picture_on_the_screen() {
        let ctx = egui::Context::default();
        let mut frames: Vec<Weak<[f64]>> = Vec::new();
        let mut textures = 0;
        for k in 0..200 {
            let data = gray(f64::from(k % 2));
            frames.push(Arc::downgrade(&data));
            assert_eq!(draw(&ctx, vec![picture(data)]).len(), 1);
            assert_eq!(frames.iter().filter(|f| f.strong_count() > 0).count(), 1);
            let now = ctx.tex_manager().read().num_allocated();
            if k == 1 {
                textures = now;
            }
            assert!(k < 2 || now <= textures, "{now} textures after picture {k}");
        }
        // Pictures that are taken away leave nothing behind.
        draw(&ctx, vec![]);
        assert!(frames.iter().all(|f| f.strong_count() == 0));
        assert_eq!(texture(&ctx, egui::Id::new("image_cache_test"), 0), None);
    }
}
