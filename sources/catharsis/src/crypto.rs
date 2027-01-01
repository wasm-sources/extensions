use std::fmt::Write;
use std::io::Cursor;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use image::{GenericImage, GenericImageView, ImageFormat, RgbaImage};
use sha2::{Digest, Sha256};

const SIGNATURE_LENGTH: usize = 40;
const IV_SIZE: usize = 12;
const GRID: usize = 8;
const MIN_TILE: usize = 16;
const MIN_GUTTERED_SIZE: usize = 200;
const CW_TRAILER_SIZE: usize = 6;
const CW_TRAILER_MAGIC: [u8; 4] = [0xCA, 0x74, 0x48, 0x53];
const AEDEX_TRAILER_MAGIC: [u8; 4] = [0xAE, 0xDE, 0x58, 0x01];

pub struct ReaderSigner {
    secret: String,
    key: [u8; 32],
    proof_name: String,
    live_name: String,
    build_name: String,
    build_id: String,
    live_path: String,
}

impl ReaderSigner {
    #[must_use]
    pub fn new(prefix: &str, t: &str, s: &str) -> Self {
        let secret = hex_lower(&sha256_bytes(format!("{t}:{s}").as_bytes()));
        Self::from_secret(prefix, secret)
    }

    #[must_use]
    pub fn from_secret(prefix: &str, secret: String) -> Self {
        let key = sha256_bytes(format!("{secret}:p").as_bytes());
        Self {
            proof_name: format!("{prefix}-sig-{}", &secret[7..15]),
            live_name: format!("{prefix}-live-{}", &secret[15..23]),
            build_name: format!("{prefix}-build-{}", &secret[23..31]),
            build_id: secret[31..43].to_owned(),
            live_path: secret[43..51].to_owned(),
            secret,
            key,
        }
    }

    #[must_use]
    pub fn live_name(&self) -> &str {
        &self.live_name
    }

    #[must_use]
    pub fn build_name(&self) -> &str {
        &self.build_name
    }

    #[must_use]
    pub fn build_id(&self) -> &str {
        &self.build_id
    }

    #[must_use]
    pub fn live_path(&self) -> &str {
        &self.live_path
    }

    #[must_use]
    pub fn loader_field(&self) -> String {
        format!("_{}", &self.secret[..7])
    }

    #[must_use]
    pub fn proof(&self, scope: &str, subject: &str, time: i64) -> (String, String) {
        let message = format!("{scope}.{subject}.{time}");
        let mac = hmac_sha256(&self.key, message.as_bytes());
        let hex = hex_lower(&mac);
        (
            self.proof_name.clone(),
            format!("{time}.{}", &hex[..SIGNATURE_LENGTH]),
        )
    }

    pub fn decrypt_loader(&self, blob: &str) -> Result<String, String> {
        let bytes = URL_SAFE_NO_PAD
            .decode(blob)
            .map_err(|error| error.to_string())?;
        if bytes.len() <= IV_SIZE {
            return Err("loader blob too short".to_owned());
        }
        let key = sha256_bytes(format!("{}:h", self.secret).as_bytes());
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|error| error.to_string())?;
        let (iv, payload) = bytes
            .split_at_checked(IV_SIZE)
            .ok_or("missing image nonce")?;
        let nonce = Nonce::from_slice(iv);
        let plain = cipher
            .decrypt(nonce, payload)
            .map_err(|error| error.to_string())?;
        String::from_utf8(plain).map_err(|error| error.to_string())
    }
}

pub struct TilePlan {
    pub cols: [usize; GRID + 1],
    pub rows: [usize; GRID + 1],
    pub col_order: [usize; GRID],
    pub row_order: [usize; GRID],
}

pub fn tile_plan<F: FnMut() -> f64>(mut random: F, width: usize, height: usize) -> TilePlan {
    let cols = boundaries(&mut random, width);
    let rows = boundaries(&mut random, height);
    let col_order = permutation(&mut random);
    let row_order = permutation(&mut random);
    TilePlan {
        cols,
        rows,
        col_order,
        row_order,
    }
}

fn boundaries<F: FnMut() -> f64>(random: &mut F, total: usize) -> [usize; GRID + 1] {
    let mut bounds = [0; GRID + 1];
    bounds[GRID] = total;
    let base = total / GRID;
    let mut position = 0;
    for (i, bound) in bounds.iter_mut().skip(1).take(GRID - 1).enumerate() {
        let max = total.saturating_sub(position + (GRID - 1 - i) * MIN_TILE);
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "image dimensions fit in f64/isize"
        )]
        let delta = ((random() * 0.7 - 0.35) * base as f64).round() as isize;
        let step = base
            .saturating_add_signed(delta)
            .clamp(MIN_TILE, MIN_TILE.max(max));
        position += step;
        *bound = position;
    }
    bounds
}

fn permutation<F: FnMut() -> f64>(random: &mut F) -> [usize; GRID] {
    let mut order = [0, 1, 2, 3, 4, 5, 6, 7];
    for i in (1..GRID).rev() {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "random() is in [0, 1) and i < 8"
        )]
        let j = (random() * (i + 1) as f64) as usize;
        order.swap(i, j.min(i));
    }
    order
}

#[expect(
    clippy::indexing_slicing,
    reason = "The order is a permutation of the GRID tiles with GRID + 1 boundaries"
)]
fn offsets(bounds: &[usize; GRID + 1], order: &[usize; GRID]) -> [usize; GRID + 1] {
    let mut out = [0; GRID + 1];
    for i in 0..GRID {
        out[i + 1] = out[i] + bounds[order[i] + 1] - bounds[order[i]];
    }
    out
}

#[expect(
    clippy::indexing_slicing,
    reason = "The tile plan contains GRID entries and GRID + 1 boundary coordinates per axis"
)]
pub fn descramble_webp<F>(bytes: &[u8], gutter: usize, plan: F) -> Result<Vec<u8>, String>
where
    F: FnOnce(usize, usize) -> TilePlan,
{
    let img = image::load_from_memory(bytes)
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let src_w = usize::try_from(img.width()).map_err(|error| error.to_string())?;
    let src_h = usize::try_from(img.height()).map_err(|error| error.to_string())?;
    let tile_gutter = if src_w.min(src_h).saturating_sub(2 * GRID * gutter) >= MIN_GUTTERED_SIZE {
        gutter
    } else {
        0
    };
    let out_w = src_w.saturating_sub(2 * GRID * tile_gutter);
    let out_h = src_h.saturating_sub(2 * GRID * tile_gutter);
    let tiles = plan(out_w, out_h);
    let src_cols = offsets(&tiles.cols, &tiles.col_order);
    let src_rows = offsets(&tiles.rows, &tiles.row_order);

    let mut output = RgbaImage::new(
        u32::try_from(out_w).map_err(|error| error.to_string())?,
        u32::try_from(out_h).map_err(|error| error.to_string())?,
    );
    for row in 0..GRID {
        for col in 0..GRID {
            let width = tiles.cols[col + 1] - tiles.cols[col];
            let height = tiles.rows[row + 1] - tiles.rows[row];
            let col_pos = tiles
                .col_order
                .iter()
                .position(|&c| c == col)
                .ok_or_else(|| "invalid col permutation".to_owned())?;
            let row_pos = tiles
                .row_order
                .iter()
                .position(|&r| r == row)
                .ok_or_else(|| "invalid row permutation".to_owned())?;
            let src_x = src_cols[col_pos] + tile_gutter * (2 * col_pos + 1);
            let src_y = src_rows[row_pos] + tile_gutter * (2 * row_pos + 1);
            let sub = img.view(
                u32::try_from(src_x).map_err(|error| error.to_string())?,
                u32::try_from(src_y).map_err(|error| error.to_string())?,
                u32::try_from(width).map_err(|error| error.to_string())?,
                u32::try_from(height).map_err(|error| error.to_string())?,
            );
            output
                .copy_from(
                    &*sub,
                    u32::try_from(tiles.cols[col]).map_err(|error| error.to_string())?,
                    u32::try_from(tiles.rows[row]).map_err(|error| error.to_string())?,
                )
                .map_err(|error| error.to_string())?;
        }
    }
    let mut encoded = Cursor::new(Vec::new());
    output
        .write_to(&mut encoded, ImageFormat::WebP)
        .map_err(|error| error.to_string())?;
    Ok(encoded.into_inner())
}

pub struct PageKeys {
    pub scramble_key: String,
    pub xor_key: u8,
    pub gutter: usize,
    pub image_size: usize,
}

#[must_use]
pub fn parse_page_keys(body: &[u8]) -> Option<PageKeys> {
    if body.len() < CW_TRAILER_SIZE {
        return None;
    }
    let trailer_start = body.len() - CW_TRAILER_SIZE;
    if *body.get(trailer_start..trailer_start + 4)? != CW_TRAILER_MAGIC {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([
        *body.get(body.len() - 2)?,
        *body.last()?,
    ]));
    let start = trailer_start.checked_sub(length)?;
    let masked = body.get(start..trailer_start)?;
    for mask in 0..=u8::MAX {
        let decoded: Vec<u8> = masked.iter().map(|&b| b ^ mask).collect();
        let Ok(text) = String::from_utf8(decoded) else {
            continue;
        };
        let mut parts = text.split('|');
        let (Some(key), Some(xor_str), Some(gutter_str), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if !key.is_empty()
            && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && (1..=3).contains(&xor_str.len())
            && xor_str.bytes().all(|b| b.is_ascii_digit())
            && (1..=2).contains(&gutter_str.len())
            && gutter_str.bytes().all(|b| b.is_ascii_digit())
            && let (Ok(xor_key), Ok(gutter)) = (xor_str.parse::<u8>(), gutter_str.parse::<usize>())
        {
            return Some(PageKeys {
                scramble_key: key.to_owned(),
                xor_key,
                gutter,
                image_size: start,
            });
        }
    }
    None
}

pub fn scramble_random(key: &str) -> impl FnMut() -> f64 {
    let mut hash_a: u32 = 0x811C_9DC5;
    let mut hash_r: u32 = 314_159_269;
    for ch in key.encode_utf16() {
        let code = u32::from(ch);
        hash_a = (hash_a ^ code).wrapping_mul(16_777_619);
        hash_r = (hash_r ^ code.rotate_left(5)).wrapping_mul(1_540_483_477);
    }
    let mut state = hash_a ^ (hash_r >> 16);
    let increment = (hash_r ^ 0x6D2B_79F5) | 1;
    let shift_a = 13 + (hash_a >> 3) % 5;
    let shift_b = 6 + (hash_r >> 5) % 4;
    let shift_c = 12 + ((hash_a ^ hash_r) >> 7) % 5;
    let mask_p = ((hash_r >> 2) & 0x0e) | 1;
    let mask_q = ((hash_a >> 4) & 0x7e) | 1;
    move || {
        state = state.wrapping_add(increment);
        let mut mixed = state;
        mixed = (mixed ^ (mixed >> shift_a)).wrapping_mul(mixed | mask_p);
        mixed ^= mixed.wrapping_add((mixed ^ (mixed >> shift_b)).wrapping_mul(mixed | mask_q));
        f64::from(mixed ^ (mixed >> shift_c)) / 4_294_967_296.0
    }
}

pub fn mulberry32(seed: u32) -> impl FnMut() -> f64 {
    let mut state = seed;
    move || {
        state = state.wrapping_add(0x6D2B_79F5);
        let mut mixed = state;
        mixed = (mixed ^ (mixed >> 15)).wrapping_mul(mixed | 1);
        mixed ^= mixed.wrapping_add((mixed ^ (mixed >> 7)).wrapping_mul(mixed | 0x3d));
        f64::from(mixed ^ (mixed >> 14)) / 4_294_967_296.0
    }
}

#[must_use]
pub fn is_image_header(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF")
        || bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF")
        || bytes.get(4..8) == Some(b"ftyp")
}

pub struct PageTrailer {
    pub key: String,
    pub xor_key: u8,
    pub gutter: usize,
}

#[must_use]
pub fn parse_page_trailer(body: &[u8], token: &str, handle: &str) -> Option<PageTrailer> {
    if body.len() < 2 {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([
        *body.get(body.len() - 2)?,
        *body.last()?,
    ]));
    let mut mask = Vec::with_capacity(64);
    mask.extend_from_slice(&sha256_bytes(format!("{token}:m0:{handle}").as_bytes()));
    mask.extend_from_slice(&sha256_bytes(format!("{token}:m1:{handle}").as_bytes()));
    if length < AEDEX_TRAILER_MAGIC.len() + 3 || length > mask.len().min(body.len() - 2) {
        return None;
    }
    let start = body.len() - 2 - length;
    let data: Vec<u8> = body
        .get(start..body.len() - 2)?
        .iter()
        .zip(&mask)
        .map(|(&b, &m)| b ^ m)
        .collect();
    if *data.get(..4)? != AEDEX_TRAILER_MAGIC {
        return None;
    }
    let key_len = usize::from(*data.get(6)?);
    if 7 + key_len > length {
        return None;
    }
    let key = String::from_utf8(data.get(7..7 + key_len)?.to_vec()).ok()?;
    Some(PageTrailer {
        key,
        xor_key: *data.get(4)?,
        gutter: usize::from(*data.get(5)?),
    })
}

#[must_use]
pub fn solve_cap(token: &str, count: usize, salt_size: usize, difficulty: usize) -> Vec<u32> {
    (1..=count)
        .map(|i| {
            let salt = cap_prng(&format!("{token}{i}"), salt_size);
            let target = cap_prng(&format!("{token}{i}d"), difficulty);
            (0..=u32::MAX)
                .find(|nonce| {
                    hex_lower(&sha256_bytes(format!("{salt}{nonce}").as_bytes()))
                        .starts_with(&target)
                })
                .unwrap_or(0)
        })
        .collect()
}

fn cap_prng(seed: &str, length: usize) -> String {
    let mut state: u32 = seed.encode_utf16().fold(0x811C_9DC5_u32, |hash, ch| {
        (hash ^ u32::from(ch)).wrapping_mul(0x0100_0193)
    });
    let mut out = String::with_capacity(length + 8);
    while out.len() < length {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let _formatted = write!(out, "{state:08x}");
    }
    out.truncate(length);
    out
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(data);
    let mut out = [0_u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0_u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&sha256_bytes(key));
    } else {
        for (dest, &byte) in block.iter_mut().zip(key) {
            *dest = byte;
        }
    }
    let mut ipad = [0x36_u8; 64];
    let mut opad = [0x5C_u8; 64];
    for ((inner, outer), byte) in ipad.iter_mut().zip(&mut opad).zip(block) {
        *inner ^= byte;
        *outer ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let outer_hash = outer.finalize();
    let mut out = [0_u8; 32];
    out.copy_from_slice(&outer_hash);
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _formatted = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_signer_derives_deterministic_headers_and_proof() {
        let signer = ReaderSigner::new("cw", "0123456789abcdef0123456789abcdef", "seed123");
        assert!(signer.live_name().starts_with("cw-live-"));
        assert!(signer.build_name().starts_with("cw-build-"));
        assert_eq!(signer.build_id().len(), 12);
        assert_eq!(signer.live_path().len(), 8);
        assert_eq!(signer.loader_field().len(), 8);
        let (header, value) = signer.proof("p", "tok", 1_700_000_000_000);
        assert!(header.starts_with("cw-sig-"));
        assert!(value.starts_with("1700000000000."));
        assert_eq!(value.len(), "1700000000000.".len() + SIGNATURE_LENGTH);
    }

    #[test]
    fn page_keys_parses_masked_trailer() {
        let payload = b"deadbeef|42|4";
        let mask = 0x5A_u8;
        let mut body = vec![1, 2, 3, 4];
        body.extend(payload.iter().map(|b| b ^ mask));
        body.extend_from_slice(&CW_TRAILER_MAGIC);
        body.extend_from_slice(&(u16::try_from(payload.len()).unwrap()).to_be_bytes());
        let keys = parse_page_keys(&body).unwrap();
        assert_eq!(keys.scramble_key, "deadbeef");
        assert_eq!(keys.xor_key, 42);
        assert_eq!(keys.gutter, 4);
        assert_eq!(keys.image_size, 4);
    }

    #[test]
    fn cap_pow_finds_valid_nonce() {
        let solutions = solve_cap("test-token", 1, 8, 2);
        assert_eq!(solutions.len(), 1);
        let salt = cap_prng("test-token1", 8);
        let target = cap_prng("test-token1d", 2);
        let digest = hex_lower(&sha256_bytes(
            format!("{salt}{}", *solutions.first().unwrap()).as_bytes(),
        ));
        assert!(digest.starts_with(&target));
    }

    #[test]
    fn image_header_detects_known_formats() {
        assert!(is_image_header(b"RIFF1234WEBP"));
        assert!(is_image_header(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A]));
        assert!(is_image_header(&[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(is_image_header(b"GIF89a"));
        assert!(is_image_header(b"\0\0\0\x18ftypavif"));
        assert!(!is_image_header(b"not-an-image"));
    }
}
