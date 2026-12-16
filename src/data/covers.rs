//! Covers kept on disk, so they show offline and are not downloaded again, and the color a
//! screen takes from one. Images the user picks for a playlist are kept apart, for good.

use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use crate::core::http;

const CACHE_BYTES: u64 = 256 << 20;
const MAX_COVER_BYTES: usize = 8 << 20;

/// Marks, in place of a web address, the name of an image the user picked.
pub const OWN_PREFIX: &str = "own:";
/// Side of the square such an image is kept as, at most.
const OWN_SIDE: u32 = 640;

pub struct Covers {
    dir: PathBuf,
    own: PathBuf,
    tints: Mutex<HashMap<String, Option<(u8, u8, u8)>>>,
}

impl Covers {
    /// `dir` is a cache; `own` holds the images the user picked.
    pub fn new(dir: PathBuf, own: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let covers = Self { dir, own, tints: Mutex::default() };
        covers.trim();
        covers
    }

    /// Deletes the covers used longest ago when the cache is over its size.
    fn trim(&self) {
        let mut files: Vec<(SystemTime, u64, PathBuf)> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.metadata().ok()?.len(), e.path())))
            .collect();
        files.sort_by_key(|(used, ..)| *used);
        let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
        for (_, size, path) in files {
            if total <= CACHE_BYTES {
                return;
            }
            if std::fs::remove_file(path).is_ok() {
                total -= size;
            }
        }
    }

    /// Keeps the middle square of the image in `file` and returns the cover it makes. Each has
    /// a name of its own, so a changed cover is never mistaken for the one before.
    pub fn add_own(&self, file: &Path) -> anyhow::Result<String> {
        use image::ImageDecoder;
        let mut decoder = image::ImageReader::open(file)?.with_guessed_format()?.into_decoder()?;
        let turned = decoder.orientation()?;
        let mut image = image::DynamicImage::from_decoder(decoder)?;
        image.apply_orientation(turned);
        std::fs::create_dir_all(&self.own)?;
        let name = format!("{:032x}", rand::random::<u128>());
        let mut jpeg = Vec::new();
        square(&image).write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90))?;
        std::fs::write(self.own.join(&name), jpeg)?;
        Ok(format!("{OWN_PREFIX}{name}"))
    }

    /// Deletes the user's images that no playlist in `used` shows any more.
    pub fn sweep_own(&self, used: &HashSet<String>) {
        for entry in std::fs::read_dir(&self.own).into_iter().flatten().flatten() {
            if !used.contains(&format!("{OWN_PREFIX}{}", entry.file_name().to_string_lossy())) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// The image at `url`, from disk or the network; None when it cannot be had.
    pub async fn get(&self, url: &str) -> Option<Vec<u8>> {
        if let Some(name) = url.strip_prefix(OWN_PREFIX) {
            let valid = !name.is_empty() && name.bytes().all(|b| b.is_ascii_hexdigit());
            return if valid { tokio::fs::read(self.own.join(name)).await.ok() } else { None };
        }
        if !url.starts_with("https://") {
            return None;
        }
        let name: String = Sha256::digest(url).iter().take(16).map(|b| format!("{b:02x}")).collect();
        let file = self.dir.join(name);
        if let Ok(bytes) = tokio::fs::read(&file).await {
            return Some(bytes);
        }
        let response = http::client().get(url).send().await.ok()?.error_for_status().ok()?;
        let bytes = response.bytes().await.ok().filter(|b| b.len() <= MAX_COVER_BYTES)?.to_vec();
        image::guess_format(&bytes).ok()?;
        let _ = tokio::fs::write(&file, &bytes).await;
        Some(bytes)
    }

    /// The cover's color, darkened enough to sit behind white text; None for gray covers or
    /// ones that cannot be had.
    pub async fn tint(&self, url: &str) -> Option<(u8, u8, u8)> {
        if let Some(tint) = self.tints.lock().unwrap().get(url) {
            return *tint;
        }
        let bytes = self.get(url).await?;
        let tint = tokio::task::spawn_blocking(move || dominant(&image::load_from_memory(&bytes).ok()?)).await.ok()?;
        self.tints.lock().unwrap().insert(url.to_string(), tint);
        tint
    }

    /// How much to brighten or darken the cover, blurred behind the panel, so that dark ones
    /// still show color and bright ones still let white text read.
    pub async fn glow(&self, url: &str) -> Option<f32> {
        let bytes = self.get(url).await?;
        let light = tokio::task::spawn_blocking(move || Some(lightness(&image::load_from_memory(&bytes).ok()?))).await.ok()??;
        Some((0.26 / light.max(0.01)).clamp(0.28, 3.2))
    }
}

/// The middle square of `image`, no larger than covers are drawn; see-through parts turn dark.
fn square(image: &image::DynamicImage) -> image::RgbImage {
    let side = image.width().min(image.height());
    let cut = image.crop_imm((image.width() - side) / 2, (image.height() - side) / 2, side, side);
    let cut = if side > OWN_SIDE { cut.resize_exact(OWN_SIDE, OWN_SIDE, image::imageops::FilterType::Lanczos3) } else { cut };
    let mut flat = image::RgbaImage::from_pixel(cut.width(), cut.height(), image::Rgba([24, 24, 24, 255]));
    image::imageops::overlay(&mut flat, &cut.to_rgba8(), 0, 0);
    image::DynamicImage::ImageRgba8(flat).into_rgb8()
}

/// The cover's mean lightness, from 0 to 1.
fn lightness(image: &image::DynamicImage) -> f32 {
    let small = image.thumbnail(32, 32).to_luma8();
    small.pixels().map(|p| p.0[0] as f32).sum::<f32>() / small.pixels().len().max(1) as f32 / 255.0
}

/// The most present vivid color, else the most present one, kept in its hue with capped
/// saturation and a dark lightness.
fn dominant(image: &image::DynamicImage) -> Option<(u8, u8, u8)> {
    #[derive(Default, Clone, Copy)]
    struct Bucket {
        count: f32,
        sum: [f32; 3],
    }
    let small = image.thumbnail(128, 128).to_rgb8();
    let mut buckets = vec![Bucket::default(); 4096];
    for pixel in small.pixels() {
        let [r, g, b] = pixel.0;
        let bucket = &mut buckets[(r as usize >> 4) << 8 | (g as usize >> 4) << 4 | b as usize >> 4];
        bucket.count += 1.0;
        (0..3).for_each(|i| bucket.sum[i] += pixel.0[i] as f32);
    }
    let total = small.pixels().len() as f32;
    let colors = buckets.into_iter().filter(|b| b.count > 0.0).map(|b| (b.count / total, to_hsl(b.sum.map(|s| s / b.count / 255.0))));
    // Near black and near white say nothing about a cover.
    let colors: Vec<(f32, [f32; 3])> = colors.filter(|(_, [_, _, l])| (0.06..0.95).contains(l)).collect();
    let vivid = |(share, [_, s, l]): &(f32, [f32; 3])| {
        if *s < 0.35 || !(0.3..=0.7).contains(l) { 0.0 } else { share.sqrt() * (0.35 + s) }
    };
    let best = colors
        .iter()
        .filter(|c| c.0 > 0.004 && vivid(c) > 0.0)
        .max_by(|a, b| vivid(a).total_cmp(&vivid(b)))
        .or_else(|| colors.iter().max_by(|a, b| a.0.total_cmp(&b.0)))?;
    let [h, s, l] = best.1;
    Some(to_rgb([h, s.min(0.75), l.clamp(0.16, 0.34)]))
}

fn to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (l, d) = ((max + min) / 2.0, max - min);
    if d < 1e-4 {
        return [0.0, 0.0, l];
    }
    let h = if max == r { ((g - b) / d).rem_euclid(6.0) } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    [h * 60.0, d / (1.0 - (2.0 * l - 1.0).abs()), l]
}

fn to_rgb([h, s, l]: [f32; 3]) -> (u8, u8, u8) {
    let channel = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        let value = l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (value * 255.0).round() as u8
    };
    (channel(0.0), channel(8.0), channel(4.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_survive_the_trip() {
        for color in [[1.0, 0.0, 0.0], [0.2, 0.6, 0.4], [0.5, 0.5, 0.5]] {
            let (r, g, b) = to_rgb(to_hsl(color));
            assert_eq!([r, g, b], color.map(|c| (c * 255.0f32).round() as u8));
        }
    }

    #[tokio::test]
    async fn keeps_the_images_in_use() {
        let dir = std::env::temp_dir().join(format!("muteify-covers-{:x}", rand::random::<u64>()));
        let covers = Covers::new(dir.join("cache"), dir.join("own"));
        let file = dir.join("wide.png");
        image::RgbaImage::from_fn(1600, 900, |x, _| image::Rgba(if (350..1250).contains(&x) { [200, 30, 30, 255] } else { [0, 0, 255, 255] }))
            .save(&file)
            .unwrap();
        let (kept, dropped) = (covers.add_own(&file).unwrap(), covers.add_own(&file).unwrap());
        let image = image::load_from_memory(&covers.get(&kept).await.unwrap()).unwrap().to_rgb8();
        assert_eq!(image.dimensions(), (640, 640));
        assert!(image.get_pixel(4, 320).0[0] > 150, "the sides are cut off");
        covers.sweep_own(&HashSet::from([kept.clone()]));
        assert!(covers.get(&kept).await.is_some() && covers.get(&dropped).await.is_none());
        assert!(covers.get("own:../wide.png").await.is_none());
        std::fs::write(&file, "not an image").unwrap();
        assert!(covers.add_own(&file).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_vivid_spot_wins_over_gray() {
        let image = image::RgbImage::from_fn(100, 100, |x, _| image::Rgb(if x < 25 { [220, 40, 40] } else { [128, 128, 128] }));
        let (r, g, b) = dominant(&image.into()).unwrap();
        assert!(r > 90 && g < 60 && b < 60, "{r} {g} {b}");
    }
}
