use std::collections::HashMap;
use std::fmt::Write as _;

use ext_common::api::SourceError;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, RgbImage};
use sha2::{Digest, Sha256};

const GRID: usize = 8;
const SALT: &str = "6a0248ad1ca4208275aed64d336e81595ecb149422a8e621f70e23b9f01b9c1c";

struct Tile {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    fn next_f64(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6D2B_79F5);
        let mut t = (self.state ^ (self.state >> 15)).wrapping_mul(self.state | 1);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 0x3d)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Preserve the upstream numeric rounding and conversion rules"
    )]
    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_f64() * f64::from(u32::try_from(bound).unwrap_or(0))) as usize
    }
}

pub(crate) fn descramble_image(bytes: &[u8], chapter_id: &str) -> Result<Vec<u8>, SourceError> {
    let decoded = image::load_from_memory(bytes)
        .map_err(|error| SourceError::Other(format!("Failed to decode image: {error}")))?
        .to_rgb8();
    let width = usize::try_from(decoded.width())
        .map_err(|_error| SourceError::Other("image width overflow".to_owned()))?;
    let height = usize::try_from(decoded.height())
        .map_err(|_error| SourceError::Other("image height overflow".to_owned()))?;
    let src = decoded.into_raw();
    let out = descramble_rgb(&src, width, height, chapter_id);

    let out_w = u32::try_from(width)
        .map_err(|_error| SourceError::Other("image width overflow".to_owned()))?;
    let out_h = u32::try_from(height)
        .map_err(|_error| SourceError::Other("image height overflow".to_owned()))?;
    let rgb = RgbImage::from_raw(out_w, out_h, out)
        .ok_or_else(|| SourceError::Other("failed to construct output image".to_owned()))?;

    let mut output = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut output, 90);
    encoder
        .encode_image(&DynamicImage::ImageRgb8(rgb))
        .map_err(|error| SourceError::Other(format!("Failed to encode image: {error}")))?;
    Ok(output)
}

fn descramble_rgb(pixels: &[u8], width: usize, height: usize, chapter_id: &str) -> Vec<u8> {
    let h1 = sha256_hex(&format!("{chapter_id}{SALT}"));
    let h2 = Sha256::digest(format!("{h1}:nxn:{GRID}:{width}x{height}").as_bytes());
    let mut seed_bytes = [0; 4];
    for (dest, byte) in seed_bytes.iter_mut().zip(h2) {
        *dest = byte;
    }
    let seed = u32::from_be_bytes(seed_bytes);
    let mut rng = Mulberry32::new(seed);

    let tiles = build_tiles(width, height);
    let classes = group_tiles(&tiles);
    let mut sources: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let mut rotations: HashMap<(usize, usize), Vec<u8>> = HashMap::new();

    for (size, members) in classes {
        let mut order = members;
        for count in (2..=order.len()).rev() {
            let j = rng.next_usize(count);
            order.swap(count - 1, j);
        }
        let rots = (0..order.len())
            .map(|_| {
                if size.0 == size.1 {
                    u8::try_from(rng.next_usize(4)).unwrap_or(0)
                } else if rng.next_f64() < 0.5 {
                    0
                } else {
                    2
                }
            })
            .collect();
        sources.insert(size, order);
        rotations.insert(size, rots);
    }

    let mut out = vec![0u8; pixels.len()];
    let mut positions: HashMap<(usize, usize), usize> = HashMap::new();
    for dst in &tiles {
        let size = (dst.w, dst.h);
        let pos = positions.entry(size).or_insert(0);
        let current = *pos;
        *pos += 1;
        if let (Some(src_list), Some(rot_list)) = (sources.get(&size), rotations.get(&size))
            && let (Some(&src_idx), Some(&rot)) = (src_list.get(current), rot_list.get(current))
            && let Some(src) = tiles.get(src_idx)
        {
            draw_tile(pixels, width, src, &mut out, dst, rot);
        }
    }
    out
}

fn build_tiles(width: usize, height: usize) -> Vec<Tile> {
    let tile_w = width / GRID;
    let tile_h = height / GRID;
    let extra_w = width - tile_w * GRID;
    let extra_h = height - tile_h * GRID;
    let mut tiles = Vec::with_capacity(GRID * GRID);
    let mut y = 0;
    for r in 0..GRID {
        let h = if r < extra_h { tile_h + 1 } else { tile_h };
        let mut x = 0;
        for c in 0..GRID {
            let w = if c < extra_w { tile_w + 1 } else { tile_w };
            tiles.push(Tile { x, y, w, h });
            x += w;
        }
        y += h;
    }
    tiles
}

fn group_tiles(tiles: &[Tile]) -> Vec<((usize, usize), Vec<usize>)> {
    let mut classes: Vec<((usize, usize), Vec<usize>)> = Vec::new();
    for (idx, tile) in tiles.iter().enumerate() {
        let size = (tile.w, tile.h);
        if let Some((_, members)) = classes.iter_mut().find(|(key, _)| *key == size) {
            members.push(idx);
        } else {
            classes.push((size, vec![idx]));
        }
    }
    classes
}

fn draw_tile(pixels: &[u8], width: usize, src: &Tile, out: &mut [u8], dst: &Tile, rotation: u8) {
    let w = dst.w;
    let h = dst.h;
    for r in 0..h {
        for c in 0..w {
            let (y, x) = match rotation {
                1 => (c, h - 1 - r),
                2 => (h - 1 - r, w - 1 - c),
                3 => (w - 1 - c, r),
                _ => (r, c),
            };
            let src_off = ((src.y + r) * width + src.x + c) * 3;
            let dst_off = ((dst.y + y) * width + dst.x + x) * 3;
            if let (Some(src_px), Some(dst_px)) = (
                pixels.get(src_off..src_off + 3),
                out.get_mut(dst_off..dst_off + 3),
            ) {
                dst_px.copy_from_slice(src_px);
            }
        }
    }
}

fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _formatted = write!(out, "{byte:02x}");
    }
    out
}
