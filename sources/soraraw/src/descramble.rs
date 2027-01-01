use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use ext_common::api::SourceError;
use hmac::{Hmac, KeyInit, Mac};
use image::codecs::jpeg::JpegEncoder;
use image::{ColorType, ImageEncoder, Rgba};
use sha2::{Digest, Sha256};

const CANVA_TARGET: f64 = 222.0;
const CANVA_SEG_MAX: usize = 259;
const CANVA_SEG_MIN: usize = 185;
const CANVA2_GRID: usize = 8;
const CANVA2_SALT: &str = "6a0248ad1ca4208275aed64d336e81595ecb149422a8e621f70e23b9f01b9c1c";

const SEED_WIDTH: usize = 256;
const SEED_CHUNKS: usize = 6;
const SEED_MASK: usize = SEED_WIDTH - 1;
const SEED_STARTDENOM: f64 = 281_474_976_710_656.0;
const SEED_SIGNIFICANCE: f64 = 4_503_599_627_370_496.0;
const SEED_OVERFLOW: f64 = 9_007_199_254_740_992.0;

#[derive(Clone, Copy)]
struct Tile {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

#[derive(Clone, Copy)]
struct Transform {
    rot: u8,
    flip_h: bool,
    flip_v: bool,
}

#[derive(Clone, Copy)]
struct Move {
    src: usize,
    transform: Transform,
}

pub(crate) fn descramble_image(
    bytes: &[u8],
    mode: &str,
    args: &str,
) -> Result<Vec<u8>, SourceError> {
    let img = image::load_from_memory(bytes)
        .map_err(|error| SourceError::Other(format!("Failed to decode image: {error}")))?
        .to_rgba8();
    let width =
        usize::try_from(img.width()).map_err(|error| SourceError::Other(error.to_string()))?;
    let height =
        usize::try_from(img.height()).map_err(|error| SourceError::Other(error.to_string()))?;
    let pixels: Vec<Rgba<u8>> = img.pixels().copied().collect();

    let out_pixels = if mode == "canva" {
        let (chapter_id, token) = args
            .split_once(':')
            .ok_or_else(|| SourceError::Other("Invalid canva args".to_owned()))?;
        descramble_canva(&pixels, width, height, chapter_id, token)?
    } else {
        descramble_canva2(&pixels, width, height, args)
    };

    let mut rgb = Vec::with_capacity(width * height * 3);
    for px in out_pixels {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }
    let mut jpeg_buf = Vec::new();
    let encoder = JpegEncoder::new_with_quality(Cursor::new(&mut jpeg_buf), 90);
    let w_u32 = u32::try_from(width)
        .map_err(|error| SourceError::Other(format!("image width overflow: {error}")))?;
    let h_u32 = u32::try_from(height)
        .map_err(|error| SourceError::Other(format!("image height overflow: {error}")))?;
    encoder
        .write_image(&rgb, w_u32, h_u32, ColorType::Rgb8.into())
        .map_err(|error| SourceError::Other(format!("Failed to encode JPEG: {error}")))?;
    Ok(jpeg_buf)
}

fn descramble_canva(
    pixels: &[Rgba<u8>],
    width: usize,
    height: usize,
    chapter_id: &str,
    token: &str,
) -> Result<Vec<Rgba<u8>>, SourceError> {
    let key = hmac_sha256_hex(token.as_bytes(), chapter_id.as_bytes())?;
    let mut split_rng = SeedRandom::new(&key);
    let cols = canva_split(width, &mut split_rng);
    let rows = canva_split(height, &mut split_rng);
    let tiles = build_canva_tiles(&cols, &rows);

    let mut class_order: Vec<String> = Vec::new();
    let mut classes: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, tile) in tiles.iter().enumerate() {
        let label = format!("{}x{}", tile.w, tile.h);
        if !classes.contains_key(&label) {
            class_order.push(label.clone());
        }
        classes.entry(label).or_default().push(idx);
    }

    let moves = build_canva_moves(&key, &class_order, &classes);
    let mut out = vec![Rgba([255, 255, 255, 255]); width * height];
    for (slot, mv) in moves {
        if let (Some(&dst), Some(&src)) = (tiles.get(slot), tiles.get(mv.src)) {
            draw_canva(pixels, width, src, &mut out, dst, mv.transform);
        }
    }
    Ok(out)
}

fn build_canva_tiles(cols: &[usize], rows: &[usize]) -> Vec<Tile> {
    let mut tiles = Vec::with_capacity(cols.len() * rows.len());
    let mut y = 0;
    for &h in rows {
        let mut x = 0;
        for &w in cols {
            tiles.push(Tile { x, y, w, h });
            x += w;
        }
        y += h;
    }
    tiles
}

fn build_canva_moves(
    key: &str,
    class_order: &[String],
    classes: &HashMap<String, Vec<usize>>,
) -> HashMap<usize, Move> {
    let mut moves = HashMap::new();
    let mut done = HashSet::new();
    for label_a in class_order {
        if done.contains(label_a) {
            continue;
        }
        done.insert(label_a.clone());
        let Some(members) = classes.get(label_a) else {
            continue;
        };
        let Some((width_str, height_str)) = label_a.split_once('x') else {
            continue;
        };
        let aw: usize = width_str.parse().unwrap_or(0);
        let ah: usize = height_str.parse().unwrap_or(0);
        let square = aw == ah;
        let label_b = format!("{ah}x{aw}");
        let partner = if label_b == *label_a {
            None
        } else {
            classes.get(&label_b)
        };

        if let Some(partner_members) = partner {
            done.insert(label_b.clone());
            let mut pair_rng = SeedRandom::new(&format!("{key}|pair|{label_a}|{label_b}"));
            let mut sa = members.clone();
            let mut sb = partner_members.clone();
            canva_shuffle(&mut sa, &mut pair_rng);
            canva_shuffle(&mut sb, &mut pair_rng);
            let count = sa.len().min(sb.len());
            for (i, (&a, &b)) in sa.iter().zip(&sb).enumerate() {
                let mut rng_ab = SeedRandom::new(&format!("{key}|tf|AtoB|{label_a}|{i}"));
                moves.insert(
                    a,
                    Move {
                        src: b,
                        transform: canva_transform(&mut rng_ab, true, false),
                    },
                );
            }
            for (i, (&a, &b)) in sa.iter().zip(&sb).enumerate() {
                let mut rng_ba = SeedRandom::new(&format!("{key}|tf|BtoA|{label_b}|{i}"));
                moves.insert(
                    b,
                    Move {
                        src: a,
                        transform: canva_transform(&mut rng_ba, true, false),
                    },
                );
            }
            canva_rest_moves(
                sa.split_at(count).1,
                &format!("{key}|perm|A|{label_a}"),
                &format!("{key}|tf|A|{label_a}|rest"),
                square,
                &mut moves,
            );
            canva_rest_moves(
                sb.split_at(count).1,
                &format!("{key}|perm|B|{label_b}"),
                &format!("{key}|tf|B|{label_b}|rest"),
                square,
                &mut moves,
            );
        } else {
            let mut order = members.clone();
            let mut perm_rng = SeedRandom::new(&format!("{key}|perm|{label_a}"));
            canva_shuffle(&mut order, &mut perm_rng);
            for (i, (&slot, src)) in members.iter().zip(order).enumerate() {
                let mut tf_rng = SeedRandom::new(&format!("{key}|tf|self|{label_a}|{i}"));
                moves.insert(
                    slot,
                    Move {
                        src,
                        transform: canva_transform(&mut tf_rng, false, square),
                    },
                );
            }
        }
    }
    moves
}

fn canva_rest_moves(
    rest: &[usize],
    perm_seed: &str,
    tf_seed: &str,
    square: bool,
    moves: &mut HashMap<usize, Move>,
) {
    if rest.is_empty() {
        return;
    }
    let mut order = rest.to_vec();
    let mut perm_rng = SeedRandom::new(perm_seed);
    canva_shuffle(&mut order, &mut perm_rng);
    for (i, (&slot, src)) in rest.iter().zip(order).enumerate() {
        let mut tf_rng = SeedRandom::new(&format!("{tf_seed}|{i}"));
        moves.insert(
            slot,
            Move {
                src,
                transform: canva_transform(&mut tf_rng, false, square),
            },
        );
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Preserve the upstream numeric rounding and conversion rules"
)]
fn canva_split(total: usize, rng: &mut SeedRandom) -> Vec<usize> {
    let mut count = ((total as f64 / CANVA_TARGET).round() as usize).max(1);
    while total / count > CANVA_SEG_MAX {
        count += 1;
    }
    while total / count < CANVA_SEG_MIN && count > 1 {
        count -= 1;
    }
    let base = total / count;
    let rem = total - base * count;
    let mut sizes: Vec<usize> = (0..count)
        .map(|i| if i < rem { base + 1 } else { base })
        .collect();
    canva_shuffle(&mut sizes, rng);
    sizes
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Preserve the upstream numeric rounding and conversion rules"
)]
fn canva_shuffle(list: &mut [usize], rng: &mut SeedRandom) {
    for i in (1..list.len()).rev() {
        let j = (rng.next_double() * (i + 1) as f64).floor() as usize;
        list.swap(i, j);
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Preserve the upstream numeric rounding and conversion rules"
)]
fn canva_transform(rng: &mut SeedRandom, swap: bool, square: bool) -> Transform {
    let rot = if swap {
        if rng.next_double() < 0.5 { 1 } else { 3 }
    } else if square {
        (rng.next_double() * 4.0).floor() as u8
    } else if rng.next_double() < 0.5 {
        0
    } else {
        2
    };
    Transform {
        rot,
        flip_h: rng.next_double() < 0.5,
        flip_v: rng.next_double() < 0.5,
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "Preserve the upstream numeric rounding and conversion rules"
)]
fn draw_canva(
    pixels: &[Rgba<u8>],
    width: usize,
    src: Tile,
    out: &mut [Rgba<u8>],
    dst: Tile,
    tf: Transform,
) {
    let (r00, r01, r10, r11): (isize, isize, isize, isize) = match tf.rot {
        1 => (0, 1, -1, 0),
        2 => (-1, 0, 0, -1),
        3 => (0, -1, 1, 0),
        _ => (1, 0, 0, 1),
    };
    let odd = tf.rot % 2 == 1;
    let out_w = (if odd { src.h } else { src.w }) as isize;
    let out_h = (if odd { src.w } else { src.h }) as isize;

    let sx: isize = if tf.flip_h { -1 } else { 1 };
    let sy: isize = if tf.flip_v { -1 } else { 1 };
    let a00 = r00 * sx;
    let a01 = r01 * sy;
    let a10 = r10 * sx;
    let a11 = r11 * sy;
    let t2x = if tf.flip_h { out_w } else { 0 };
    let t2y = if tf.flip_v { out_h } else { 0 };
    let (t1x, t1y) = match tf.rot {
        1 => (0, out_w),
        2 => (out_w, out_h),
        3 => (out_h, 0),
        _ => (0, 0),
    };
    let bx = r00 * t2x + r01 * t2y + t1x + if a00 + a01 < 0 { -1 } else { 0 };
    let by = r10 * t2x + r11 * t2y + t1y + if a10 + a11 < 0 { -1 } else { 0 };

    for y in 0..src.h {
        let row = (src.y + y) * width + src.x;
        let yi = y as isize;
        for x in 0..src.w {
            let xi = x as isize;
            let ox = a00 * xi + a01 * yi + bx;
            let oy = a10 * xi + a11 * yi + by;
            if ox >= 0 && ox < out_w && oy >= 0 && oy < out_h {
                let dst_idx = (dst.y + oy as usize) * width + dst.x + ox as usize;
                if let (Some(dst_px), Some(&src_px)) = (out.get_mut(dst_idx), pixels.get(row + x)) {
                    *dst_px = src_px;
                }
            }
        }
    }
}

fn descramble_canva2(
    pixels: &[Rgba<u8>],
    width: usize,
    height: usize,
    chapter_id: &str,
) -> Vec<Rgba<u8>> {
    let h1 = sha256_hex(format!("{chapter_id}{CANVA2_SALT}").as_bytes());
    let h2 = Sha256::digest(format!("{h1}:nxn:{CANVA2_GRID}:{width}x{height}").as_bytes());
    let mut seed_bytes = [0; 4];
    for (dest, byte) in seed_bytes.iter_mut().zip(h2) {
        *dest = byte;
    }
    let seed = u32::from_be_bytes(seed_bytes);
    let mut rng = Mulberry32 { state: seed };

    let tile_w = width / CANVA2_GRID;
    let tile_h = height / CANVA2_GRID;
    let extra_w = width - tile_w * CANVA2_GRID;
    let extra_h = height - tile_h * CANVA2_GRID;
    let mut tiles = Vec::with_capacity(CANVA2_GRID * CANVA2_GRID);
    let mut y = 0;
    for r in 0..CANVA2_GRID {
        let h = if r < extra_h { tile_h + 1 } else { tile_h };
        let mut x = 0;
        for c in 0..CANVA2_GRID {
            let w = if c < extra_w { tile_w + 1 } else { tile_w };
            tiles.push(Tile { x, y, w, h });
            x += w;
        }
        y += h;
    }

    let mut class_order: Vec<(usize, usize)> = Vec::new();
    let mut classes: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (idx, tile) in tiles.iter().enumerate() {
        let key = (tile.w, tile.h);
        if !classes.contains_key(&key) {
            class_order.push(key);
        }
        classes.entry(key).or_default().push(idx);
    }

    let mut sources: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let mut rotations: HashMap<(usize, usize), Vec<u8>> = HashMap::new();
    for size in class_order {
        if let Some(members) = classes.get(&size) {
            let mut order = members.clone();
            for count in (2..=order.len()).rev() {
                let j = rng.next_usize(count);
                order.swap(count - 1, j);
            }
            let rots: Vec<u8> = (0..order.len())
                .map(|_| {
                    if size.0 == size.1 {
                        u8::try_from(rng.next_usize(4)).unwrap_or(0)
                    } else if rng.next_double() < 0.5 {
                        0
                    } else {
                        2
                    }
                })
                .collect();
            sources.insert(size, order);
            rotations.insert(size, rots);
        }
    }

    let mut out = vec![Rgba([0, 0, 0, 255]); pixels.len()];
    let mut position: HashMap<(usize, usize), usize> = HashMap::new();
    for &dst in &tiles {
        let size = (dst.w, dst.h);
        let pos = *position.get(&size).unwrap_or(&0);
        position.insert(size, pos + 1);
        if let (Some(src_list), Some(rot_list)) = (sources.get(&size), rotations.get(&size))
            && let (Some(&src_idx), Some(&rot)) = (src_list.get(pos), rot_list.get(pos))
            && let Some(&src) = tiles.get(src_idx)
        {
            draw_canva2(pixels, width, src, &mut out, dst, rot);
        }
    }
    out
}

fn draw_canva2(
    pixels: &[Rgba<u8>],
    width: usize,
    src: Tile,
    out: &mut [Rgba<u8>],
    dst: Tile,
    rotation: u8,
) {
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
            let dst_idx = (dst.y + y) * width + dst.x + x;
            let src_idx = (src.y + r) * width + src.x + c;
            if let (Some(dst_px), Some(&src_px)) = (out.get_mut(dst_idx), pixels.get(src_idx)) {
                *dst_px = src_px;
            }
        }
    }
}

struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    fn next_double(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6D2B_79F5);
        let mut t = (self.state ^ (self.state >> 15)).wrapping_mul(self.state | 1);
        t = (t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 0x3d))) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Preserve the upstream numeric rounding and conversion rules"
    )]
    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_double() * bound as f64) as usize
    }
}

struct SeedRandom {
    i: usize,
    j: usize,
    s: [usize; SEED_WIDTH],
}

impl SeedRandom {
    #[expect(
        clippy::indexing_slicing,
        reason = "Seed indices are masked to the 256-slot state and the effective key is never empty"
    )]
    fn new(seed: &str) -> Self {
        let mut key = [0usize; SEED_WIDTH];
        let mut smear = 0usize;
        let units: Vec<u16> = seed.encode_utf16().collect();
        for (idx, &code) in units.iter().enumerate() {
            smear ^= key[SEED_MASK & idx].wrapping_mul(19);
            key[SEED_MASK & idx] = SEED_MASK & smear.wrapping_add(usize::from(code));
        }
        let effective_len = units.len().min(SEED_WIDTH);
        let effective_key: &[usize] = if effective_len == 0 {
            &[0]
        } else {
            &key[..effective_len]
        };

        let mut s = [0usize; SEED_WIDTH];
        for (idx, slot) in s.iter_mut().enumerate() {
            *slot = idx;
        }
        let mut j_counter = 0usize;
        for k in 0..SEED_WIDTH {
            let t = s[k];
            j_counter = SEED_MASK & (j_counter + effective_key[k % effective_key.len()] + t);
            s[k] = s[j_counter];
            s[j_counter] = t;
        }
        let mut rng = Self { i: 0, j: 0, s };
        let _ = rng.g(SEED_WIDTH);
        rng
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "The generator masks each index to the width of the 256-entry state"
    )]
    fn g(&mut self, count: usize) -> u64 {
        let mut r = 0u64;
        for _ in 0..count {
            self.i = SEED_MASK & (self.i + 1);
            let t = self.s[self.i];
            self.j = SEED_MASK & (self.j + t);
            let sj = self.s[self.j];
            self.s[self.i] = sj;
            self.s[self.j] = t;
            r = r.wrapping_mul(u64::try_from(SEED_WIDTH).unwrap_or(u64::MAX))
                + u64::try_from(self.s[SEED_MASK & (sj + t)]).unwrap_or(u64::MAX);
        }
        r
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "Preserve the upstream numeric rounding and conversion rules"
    )]
    fn next_double(&mut self) -> f64 {
        let mut n = self.g(SEED_CHUNKS) as f64;
        let mut d = SEED_STARTDENOM;
        let mut x = 0u64;
        while n < SEED_SIGNIFICANCE {
            n = (n + x as f64) * SEED_WIDTH as f64;
            d *= SEED_WIDTH as f64;
            x = self.g(1);
        }
        while n >= SEED_OVERFLOW {
            n /= 2.0;
            d /= 2.0;
            x >>= 1;
        }
        (n + x as f64) / d
    }
}

fn hmac_sha256_hex(key: &[u8], data: &[u8]) -> Result<String, SourceError> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key)
        .map_err(|error| SourceError::Other(format!("HMAC init failed: {error}")))?;
    mac.update(data);
    Ok(encode_hex(&mac.finalize().into_bytes()))
}

fn sha256_hex(data: &[u8]) -> String {
    encode_hex(&Sha256::digest(data))
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02x}"));
    }
    out
}
