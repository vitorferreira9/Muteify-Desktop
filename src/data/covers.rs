//! Covers kept on disk, so they show offline and are not downloaded again, and the color a
//! screen takes from one.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use crate::core::http;

const CACHE_BYTES: u64 = 256 << 20;
const MAX_COVER_BYTES: usize = 8 << 20;

pub struct Covers {
    dir: PathBuf,
    tints: Mutex<HashMap<String, Option<(u8, u8, u8)>>>,
}

impl Covers {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let covers = Self { dir, tints: Mutex::default() };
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

    /// The image at `url`, from disk or the network; None when it cannot be had.
    pub async fn get(&self, url: &str) -> Option<Vec<u8>> {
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

    #[test]
    fn a_vivid_spot_wins_over_gray() {
        let image = image::RgbImage::from_fn(100, 100, |x, _| image::Rgb(if x < 25 { [220, 40, 40] } else { [128, 128, 128] }));
        let (r, g, b) = dominant(&image.into()).unwrap();
        assert!(r > 90 && g < 60 && b < 60, "{r} {g} {b}");
    }
}
