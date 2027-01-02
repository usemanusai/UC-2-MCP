//! Perceptual fingerprints and visual-signature clusters for CAPTCHA
//! screenshots.
//!
//! The reinforcement-learning knowledge base has to learn every distinct
//! visual instance of a challenge family, not only its text. Two screenshots
//! of the same family share a layout and a glyph style, so a difference hash
//! (dHash) and an average hash (aHash) over an 8x8 luminance thumbnail give a
//! stable, inspectable signature. Screenshots whose dHashes sit within
//! [`CLUSTER_HAMMING_THRESHOLD`] bits of a cluster's representative are mapped
//! to that cluster; anything else opens a new one, so the knowledge base keeps
//! a complete map of every distinct visual screenshot it has seen.
//!
//! Every fingerprint also carries the SHA-256 of the PNG bytes, so the same
//! screenshot file always resolves to the same sample and OCR reading.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use uc_env::solvers::sha256_hex;

use crate::error::{ToolResult, UcMcpError};

/// Width of the luminance thumbnail the difference hash compares across.
pub const DHASH_WIDTH: usize = 9;
/// Height of the luminance thumbnail the difference hash compares across.
pub const DHASH_HEIGHT: usize = 8;
/// Side of the luminance thumbnail the average hash thresholds.
pub const AHASH_SIDE: usize = 8;
/// Largest Hamming distance (out of 64 bits) for two dHashes to count as the
/// same visual signature.
pub const CLUSTER_HAMMING_THRESHOLD: u32 = 10;
/// Largest screenshot the fingerprint decoder accepts, in pixels, so a
/// hostile or corrupt PNG cannot force an unbounded allocation.
pub const MAX_DECODE_PIXELS: u64 = 64 * 1024 * 1024;

/// A decoded PNG image with 8-bit channels.
#[derive(Debug, Clone)]
pub struct DecodedImage {
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Bytes per pixel (1 grayscale, 2 grayscale+alpha, 3 RGB, 4 RGBA).
    pub channels: u8,
    /// Row-major pixel bytes.
    pub pixels: Vec<u8>,
}

impl DecodedImage {
    /// Luminance of one pixel (`0.0..=255.0`).
    fn luma_at(&self, x: u32, y: u32) -> f64 {
        let index = (y as usize * self.width as usize + x as usize) * self.channels as usize;
        let channels = &self.pixels[index..index + self.channels as usize];
        match self.channels {
            1 | 2 => channels[0] as f64,
            3 | 4 => {
                0.299 * channels[0] as f64 + 0.587 * channels[1] as f64 + 0.114 * channels[2] as f64
            }
            _ => 0.0,
        }
    }
}

/// Decode PNG bytes into 8-bit pixels, normalising palette, 16-bit and
/// grayscale inputs through the `png` crate's transformations.
pub fn decode_png(bytes: &[u8]) -> Result<DecodedImage, String> {
    if bytes.len() < 8 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("not a PNG image (missing the 8-byte signature)".to_string());
    }
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("PNG header: {error}"))?;
    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    if width == 0 || height == 0 {
        return Err("PNG has a zero dimension".to_string());
    }
    if u64::from(width) * u64::from(height) > MAX_DECODE_PIXELS {
        return Err(format!(
            "PNG is {width}x{height}, above the {MAX_DECODE_PIXELS}-pixel fingerprint limit"
        ));
    }
    let buffer_size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG output buffer size overflowed".to_string())?;
    let mut buffer = vec![0u8; buffer_size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| format!("PNG decode: {error}"))?;
    let (color, depth) = reader.output_color_type();
    if depth != png::BitDepth::Eight {
        return Err(format!(
            "PNG decoded to {depth:?} samples; expected 8-bit channels after normalisation"
        ));
    }
    let channels = match color {
        png::ColorType::Rgba => 4u8,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        other => {
            return Err(format!(
                "PNG decoded to {other:?}; expected a non-indexed colour type after normalisation"
            ))
        }
    };
    let pixels = buffer[..info.buffer_size()].to_vec();
    let expected = info.width as usize * info.height as usize * channels as usize;
    if pixels.len() != expected {
        return Err(format!(
            "PNG decoded {} pixel bytes; expected {expected}",
            pixels.len()
        ));
    }
    Ok(DecodedImage {
        width: info.width,
        height: info.height,
        channels,
        pixels,
    })
}

/// Box-average the image into a `width` x `height` luminance thumbnail.
fn thumbnail(img: &DecodedImage, width: usize, height: usize) -> Vec<f64> {
    let source_width = img.width as usize;
    let source_height = img.height as usize;
    let mut out = Vec::with_capacity(width * height);
    for ty in 0..height {
        let y0 = ty * source_height / height;
        let y1 = (((ty + 1) * source_height) / height)
            .max(y0 + 1)
            .min(source_height);
        for tx in 0..width {
            let x0 = tx * source_width / width;
            let x1 = (((tx + 1) * source_width) / width)
                .max(x0 + 1)
                .min(source_width);
            let mut sum = 0.0;
            let mut count = 0usize;
            for y in y0..y1 {
                for x in x0..x1 {
                    sum += img.luma_at(x as u32, y as u32);
                    count += 1;
                }
            }
            out.push(if count > 0 { sum / count as f64 } else { 0.0 });
        }
    }
    out
}

fn difference_hash(img: &DecodedImage) -> String {
    let thumb = thumbnail(img, DHASH_WIDTH, DHASH_HEIGHT);
    let mut bits = 0u64;
    for y in 0..DHASH_HEIGHT {
        for x in 0..DHASH_WIDTH - 1 {
            let left = thumb[y * DHASH_WIDTH + x];
            let right = thumb[y * DHASH_WIDTH + x + 1];
            let index = (y * (DHASH_WIDTH - 1) + x) as u32;
            if left > right {
                bits |= 1u64 << (63 - index);
            }
        }
    }
    format!("{bits:016x}")
}

fn average_hash(img: &DecodedImage) -> String {
    let thumb = thumbnail(img, AHASH_SIDE, AHASH_SIDE);
    let mean = thumb.iter().sum::<f64>() / thumb.len() as f64;
    let mut bits = 0u64;
    for (index, value) in thumb.iter().enumerate() {
        if *value >= mean {
            bits |= 1u64 << (63 - index as u32);
        }
    }
    format!("{bits:016x}")
}

/// Perceptual signature of one screenshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualFingerprint {
    /// SHA-256 of the PNG bytes.
    pub sha256: String,
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// 64-bit difference hash, 16 lowercase hex characters.
    pub dhash: String,
    /// 64-bit average hash, 16 lowercase hex characters.
    pub ahash: String,
}

impl VisualFingerprint {
    /// JSON form stored on samples, OCR readings and trial records.
    pub fn to_json(&self) -> Value {
        json!({
            "sha256": self.sha256,
            "width": self.width,
            "height": self.height,
            "dhash": self.dhash,
            "ahash": self.ahash,
        })
    }

    /// Hamming distance between the two difference hashes (`0..=64`), or
    /// `None` when either hash is malformed.
    pub fn dhash_distance(&self, other: &Self) -> Option<u32> {
        let left = u64::from_str_radix(&self.dhash, 16).ok()?;
        let right = u64::from_str_radix(&other.dhash, 16).ok()?;
        Some((left ^ right).count_ones())
    }

    /// Hamming distance between the two average hashes (`0..=64`).
    pub fn ahash_distance(&self, other: &Self) -> Option<u32> {
        let left = u64::from_str_radix(&self.ahash, 16).ok()?;
        let right = u64::from_str_radix(&other.ahash, 16).ok()?;
        Some((left ^ right).count_ones())
    }
}

/// Fingerprint PNG bytes, or explain why the image cannot be fingerprinted.
pub fn fingerprint_bytes(bytes: &[u8]) -> Result<VisualFingerprint, String> {
    let img = decode_png(bytes)?;
    Ok(VisualFingerprint {
        sha256: sha256_hex(bytes),
        width: img.width,
        height: img.height,
        dhash: difference_hash(&img),
        ahash: average_hash(&img),
    })
}

/// Fingerprint one PNG file on disk.
pub fn fingerprint_file(path: &Path) -> ToolResult<VisualFingerprint> {
    let bytes = std::fs::read(path).map_err(|error| UcMcpError::io_at(path, error))?;
    fingerprint_bytes(&bytes)
        .map_err(|message| UcMcpError::InvalidArgument(format!("{}: {message}", path.display())))
}

/// One learned visual signature: the representative hashes and every real
/// sample and screenshot mapped to it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualCluster {
    /// Cluster id (`visual-0001`, ...).
    pub id: String,
    /// Representative difference hash.
    pub dhash: String,
    /// Representative average hash.
    pub ahash: String,
    /// Representative width.
    pub width: u32,
    /// Representative height.
    pub height: u32,
    /// Samples mapped to this signature.
    #[serde(default)]
    pub sample_ids: Vec<String>,
    /// Screenshot paths (workspace-relative) mapped to this signature.
    #[serde(default)]
    pub screenshots: Vec<String>,
    /// Outcome histogram.
    #[serde(default)]
    pub outcomes: BTreeMap<String, u64>,
    /// Solved samples in this cluster.
    #[serde(default)]
    pub solved: u64,
    /// Failed samples in this cluster.
    #[serde(default)]
    pub failed: u64,
    /// First sample timestamp.
    pub first_seen: String,
    /// Last sample timestamp.
    pub last_seen: String,
}

impl VisualCluster {
    /// JSON form returned by the tool.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "dhash": self.dhash,
            "ahash": self.ahash,
            "width": self.width,
            "height": self.height,
            "sample_ids": self.sample_ids,
            "screenshots": self.screenshots,
            "outcomes": self.outcomes,
            "solved": self.solved,
            "failed": self.failed,
            "first_seen": self.first_seen,
            "last_seen": self.last_seen,
        })
    }
}

/// The visual-signature map persisted at `knowledge/visuals.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualMap {
    /// Schema version.
    pub schema_version: u32,
    /// Every distinct visual signature seen for the family.
    #[serde(default)]
    pub clusters: Vec<VisualCluster>,
    /// Last update timestamp.
    #[serde(default)]
    pub updated_at: String,
}

impl Default for VisualMap {
    fn default() -> Self {
        VisualMap {
            schema_version: 1,
            clusters: Vec::new(),
            updated_at: String::new(),
        }
    }
}

impl VisualMap {
    /// Load the map, returning an empty one when the file does not exist yet.
    pub fn load(path: &Path) -> ToolResult<Self> {
        if !path.exists() {
            return Ok(VisualMap::default());
        }
        let raw = std::fs::read_to_string(path).map_err(|error| UcMcpError::io_at(path, error))?;
        let mut map: VisualMap = serde_json::from_str(&raw)?;
        if map.schema_version == 0 {
            map.schema_version = 1;
        }
        Ok(map)
    }

    /// Persist the map atomically (write a sibling file, then rename).
    pub fn save(&self, path: &Path) -> ToolResult<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| UcMcpError::io_at(parent, error))?;
        let body = format!("{}\n", serde_json::to_string_pretty(self)?);
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, body.as_bytes())
            .map_err(|error| UcMcpError::io_at(&temporary, error))?;
        std::fs::rename(&temporary, path).map_err(|error| UcMcpError::io_at(path, error))
    }

    fn next_number(&self) -> u32 {
        self.clusters
            .iter()
            .filter_map(|cluster| cluster.id.strip_prefix("visual-"))
            .filter_map(|suffix| suffix.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            + 1
    }

    /// Map a fingerprint to its nearest cluster, creating one when no
    /// representative sits within [`CLUSTER_HAMMING_THRESHOLD`].
    ///
    /// Returns the cluster id and whether the cluster was created by this
    /// call.
    pub fn assign(
        &mut self,
        fingerprint: &VisualFingerprint,
        sample_id: &str,
        screenshot: &str,
        outcome: &str,
        solved: bool,
        at: &str,
    ) -> (String, bool) {
        let mut best: Option<(usize, u32)> = None;
        for (index, cluster) in self.clusters.iter().enumerate() {
            let representative = VisualFingerprint {
                sha256: String::new(),
                width: cluster.width,
                height: cluster.height,
                dhash: cluster.dhash.clone(),
                ahash: cluster.ahash.clone(),
            };
            let Some(distance) = fingerprint.dhash_distance(&representative) else {
                continue;
            };
            if distance > CLUSTER_HAMMING_THRESHOLD {
                continue;
            }
            let secondary = fingerprint
                .ahash_distance(&representative)
                .unwrap_or(u32::MAX);
            let score = distance * 65 + secondary;
            if best.map(|(_, current)| score < current).unwrap_or(true) {
                best = Some((index, score));
            }
        }
        match best {
            Some((index, _)) => {
                let cluster = &mut self.clusters[index];
                if !cluster.sample_ids.iter().any(|id| id == sample_id) {
                    cluster.sample_ids.push(sample_id.to_string());
                }
                if !screenshot.is_empty()
                    && !cluster.screenshots.iter().any(|path| path == screenshot)
                {
                    cluster.screenshots.push(screenshot.to_string());
                }
                *cluster.outcomes.entry(outcome.to_string()).or_insert(0) += 1;
                if solved {
                    cluster.solved += 1;
                } else {
                    cluster.failed += 1;
                }
                cluster.last_seen = at.to_string();
                let id = cluster.id.clone();
                self.updated_at = at.to_string();
                (id, false)
            }
            None => {
                let id = format!("visual-{:04}", self.next_number());
                let mut outcomes = BTreeMap::new();
                outcomes.insert(outcome.to_string(), 1u64);
                self.clusters.push(VisualCluster {
                    id: id.clone(),
                    dhash: fingerprint.dhash.clone(),
                    ahash: fingerprint.ahash.clone(),
                    width: fingerprint.width,
                    height: fingerprint.height,
                    sample_ids: vec![sample_id.to_string()],
                    screenshots: if screenshot.is_empty() {
                        Vec::new()
                    } else {
                        vec![screenshot.to_string()]
                    },
                    outcomes,
                    solved: if solved { 1 } else { 0 },
                    failed: if solved { 0 } else { 1 },
                    first_seen: at.to_string(),
                    last_seen: at.to_string(),
                });
                self.updated_at = at.to_string();
                (id, true)
            }
        }
    }

    /// Number of clusters that have at least one solved sample.
    pub fn solved_clusters(&self) -> usize {
        self.clusters
            .iter()
            .filter(|cluster| cluster.solved > 0)
            .count()
    }

    /// Summary for `status` and `trigger` responses.
    pub fn summary(&self) -> Value {
        let solved: u64 = self.clusters.iter().map(|cluster| cluster.solved).sum();
        let failed: u64 = self.clusters.iter().map(|cluster| cluster.failed).sum();
        json!({
            "clusters": self.clusters.len(),
            "solved_clusters": self.solved_clusters(),
            "solved_samples": solved,
            "failed_samples": failed,
            "updated_at": self.updated_at,
            "details": self.clusters.iter().map(VisualCluster::to_json).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Encode a real RGBA PNG with the `png` crate for the tests.
    pub(crate) fn encode_png(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(pixels).unwrap();
        }
        out
    }

    fn checkerboard(width: u32, height: u32, cell: u32, invert: bool) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let dark = ((x / cell) + (y / cell)).is_multiple_of(2);
                let dark = dark != invert;
                let value = if dark { 20u8 } else { 235u8 };
                pixels.extend_from_slice(&[value, value, value, 255]);
            }
        }
        pixels
    }

    #[test]
    fn a_png_fingerprint_carries_dimensions_and_stable_hashes() {
        let pixels = checkerboard(36, 32, 4, false);
        let bytes = encode_png(36, 32, &pixels);
        let first = fingerprint_bytes(&bytes).expect("fingerprint");
        let second = fingerprint_bytes(&bytes).expect("fingerprint");
        assert_eq!(first, second);
        assert_eq!(first.width, 36);
        assert_eq!(first.height, 32);
        assert_eq!(first.dhash.len(), 16);
        assert_eq!(first.ahash.len(), 16);
        assert_eq!(first.sha256, sha256_hex(&bytes));
        assert_eq!(first.dhash_distance(&second), Some(0));
        assert_eq!(first.ahash_distance(&second), Some(0));
    }

    #[test]
    fn a_changed_image_moves_the_hash_and_a_mirrored_one_stays_close() {
        let base = encode_png(36, 32, &checkerboard(36, 32, 4, false));
        let mirrored = encode_png(36, 32, &checkerboard(36, 32, 4, true));
        let different = encode_png(
            36,
            32,
            &(0..36u32 * 32)
                .flat_map(|index| {
                    let value = ((index * 7) % 256) as u8;
                    [value, 255 - value, value / 2, 255]
                })
                .collect::<Vec<u8>>(),
        );
        let base = fingerprint_bytes(&base).unwrap();
        let mirrored = fingerprint_bytes(&mirrored).unwrap();
        let different = fingerprint_bytes(&different).unwrap();
        assert_ne!(base.dhash, different.dhash);
        assert!(base.dhash_distance(&different).unwrap() > CLUSTER_HAMMING_THRESHOLD);
        assert!(base.dhash_distance(&mirrored).unwrap() <= 64);
    }

    #[test]
    fn non_png_bytes_are_rejected_with_a_reason() {
        let error = fingerprint_bytes(b"not an image").unwrap_err();
        assert!(error.contains("PNG"), "{error}");
        let truncated = &encode_png(8, 8, &[0u8; 8 * 8 * 4])[..12];
        assert!(fingerprint_bytes(truncated).is_err());
    }

    #[test]
    fn clusters_group_similar_screenshots_and_open_new_ones_for_new_signatures() {
        let mut map = VisualMap::default();
        let base_pixels = checkerboard(36, 32, 4, false);
        let mut tweaked = base_pixels.clone();
        for pixel in (0..tweaked.len()).step_by(4 * 37) {
            tweaked[pixel] = tweaked[pixel].saturating_add(3);
        }
        let first = fingerprint_bytes(&encode_png(36, 32, &base_pixels)).unwrap();
        let second = fingerprint_bytes(&encode_png(36, 32, &tweaked)).unwrap();
        let third = fingerprint_bytes(&encode_png(
            24,
            24,
            &(0..24u32 * 24)
                .flat_map(|index| {
                    let value = ((index * 11) % 256) as u8;
                    [value, 0, 255 - value, 255]
                })
                .collect::<Vec<u8>>(),
        ))
        .unwrap();
        let (first_id, created) = map.assign(&first, "sample-0001", "a.png", "solved", true, "t0");
        assert!(created);
        assert_eq!(first_id, "visual-0001");
        let (second_id, created) =
            map.assign(&second, "sample-0002", "b.png", "rejected", false, "t1");
        assert_eq!(
            second_id, first_id,
            "a slightly changed screenshot stays in the cluster"
        );
        assert!(!created);
        let (third_id, created) = map.assign(&third, "sample-0003", "c.png", "solved", true, "t2");
        assert_ne!(third_id, first_id);
        assert!(created);
        assert_eq!(map.clusters.len(), 2);
        let cluster = &map.clusters[0];
        assert_eq!(cluster.sample_ids, vec!["sample-0001", "sample-0002"]);
        assert_eq!(cluster.solved, 1);
        assert_eq!(cluster.failed, 1);
        assert_eq!(cluster.outcomes.get("solved"), Some(&1));
        assert_eq!(cluster.outcomes.get("rejected"), Some(&1));
        assert_eq!(map.solved_clusters(), 2);
    }

    #[test]
    fn the_map_round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("knowledge/visuals.json");
        let mut map = VisualMap::default();
        let fp = fingerprint_bytes(&encode_png(16, 16, &checkerboard(16, 16, 2, false))).unwrap();
        map.assign(&fp, "sample-0001", "shot.png", "solved", true, "t0");
        map.save(&path).unwrap();
        let loaded = VisualMap::load(&path).unwrap();
        assert_eq!(loaded.clusters.len(), 1);
        assert_eq!(loaded.clusters[0].sample_ids, vec!["sample-0001"]);
    }
}
