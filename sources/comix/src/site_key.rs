use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ext_common::api::SourceError;
use url::Url;

const MASK_SIZE: usize = 1024;
const MATERIAL_SIZE: usize = 64 + MASK_SIZE;

const K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

#[derive(Clone)]
pub(crate) struct SiteKey {
    id: String,
    inner: [u32; 8],
    outer: [u32; 8],
    mask: [u8; MASK_SIZE],
    legacy: bool,
}

impl SiteKey {
    #[must_use]
    pub(crate) fn of(id: String, material: &[u8], legacy: bool) -> Option<Self> {
        if material.len() < MATERIAL_SIZE {
            return None;
        }
        let inner = read_words(material, 0)?;
        let outer = read_words(material, 32)?;
        let mut mask = [0u8; MASK_SIZE];
        mask.copy_from_slice(material.get(64..MATERIAL_SIZE)?);
        Some(Self {
            id,
            inner,
            outer,
            mask,
            legacy,
        })
    }

    #[must_use]
    pub(crate) fn sign(&self, url: &Url) -> String {
        let canonical_url = canonical(url);
        let (prefix, separator) = if self.legacy { ("", '.') } else { ("z|", '~') };
        let inner_digest = compress(self.inner, format!("{prefix}{canonical_url}").as_bytes());
        let digest = compress(self.outer, &inner_digest);
        let encoded = URL_SAFE_NO_PAD.encode(&digest[..12]);
        format!("{}{separator}{encoded}", self.id)
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "The mask has MASK_SIZE bytes and rotation wraps modulo MASK_SIZE"
    )]
    pub(crate) fn decrypt(&self, data: &[u8]) -> Result<String, SourceError> {
        if data.len() < 2 {
            return Err(SourceError::Other(
                "Encrypted response is too short".to_owned(),
            ));
        }
        let start = (usize::from(
            *data
                .first()
                .ok_or_else(|| SourceError::Other("invalid data index".to_owned()))?,
        ) << 8)
            | usize::from(
                *data
                    .get(1)
                    .ok_or_else(|| SourceError::Other("invalid data index".to_owned()))?,
            );
        let rotation = start % MASK_SIZE;
        let deflated: Vec<u8> = data
            .get(2..)
            .ok_or_else(|| SourceError::Other("invalid data index".to_owned()))?
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ self.mask[(rotation + index) % MASK_SIZE])
            .collect();
        let plain = if self.legacy {
            deflated
        } else {
            miniz_oxide::inflate::decompress_to_vec(&deflated)
                .map_err(|error| SourceError::Other(error.to_string()))?
        };
        String::from_utf8(plain).map_err(|error| SourceError::Other(error.to_string()))
    }
}

fn read_words(bytes: &[u8], from: usize) -> Option<[u32; 8]> {
    let mut words = [0u32; 8];
    for (index, word) in words.iter_mut().enumerate() {
        let start = from + index * 4;
        let chunk: [u8; 4] = bytes.get(start..start + 4)?.try_into().ok()?;
        *word = u32::from_be_bytes(chunk);
    }
    Some(words)
}

pub(crate) fn canonical(url: &Url) -> String {
    let path = url
        .path()
        .strip_prefix("/api/v1")
        .unwrap_or_else(|| url.path());
    let mut indexes: HashMap<String, usize> = HashMap::new();
    let mut params: Vec<(String, String, usize, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "_")
        .map(|(name, value)| {
            let base = name.split('[').next().unwrap_or(&name).to_owned();
            if name.ends_with("[]") {
                let index = *indexes.get(&base).unwrap_or(&0);
                indexes.insert(base.clone(), index + 1);
                let text = format!("{base}[{index}]={value}");
                (base, String::new(), index, text)
            } else {
                let nested = name.strip_prefix(&base).unwrap_or_default().to_owned();
                let text = format!("{name}={value}");
                (base, nested, 0, text)
            }
        })
        .collect();
    params.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    if params.is_empty() {
        return path.to_owned();
    }
    let query: Vec<&str> = params.iter().map(|p| p.3.as_str()).collect();
    format!("{path}?{}", query.join("&"))
}

fn compress(iv: [u32; 8], message: &[u8]) -> [u8; 32] {
    let blocks = (message.len() + 8) / 64 + 1;
    let mut padded = Vec::with_capacity(blocks * 64);
    padded.extend_from_slice(message);
    padded.push(0x80);
    padded.resize(blocks * 64 - 8, 0);
    let bit_length = (u64::try_from(message.len()).unwrap_or(u64::MAX) + 64) * 8;
    padded.extend_from_slice(&bit_length.to_be_bytes());

    let mut h = iv;
    for chunk in padded.as_chunks::<64>().0 {
        compress_block(&mut h, chunk);
    }

    let mut out = [0u8; 32];
    for (dest, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *dest = word.to_be_bytes();
    }
    out
}

#[expect(
    clippy::many_single_char_names,
    reason = "SHA-256 working variables follow FIPS 180-4 notation"
)]
#[expect(
    clippy::indexing_slicing,
    reason = "The fixed schedule expands words 16 through 63 from earlier words of a 64-byte block"
)]
fn compress_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut schedule = [0u32; 64];
    for (index, word) in schedule.iter_mut().take(16).enumerate() {
        let start = index * 4;
        *word = u32::from_be_bytes([
            block[start],
            block[start + 1],
            block[start + 2],
            block[start + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = schedule[i - 15].rotate_right(7)
            ^ schedule[i - 15].rotate_right(18)
            ^ (schedule[i - 15] >> 3);
        let s1 = schedule[i - 2].rotate_right(17)
            ^ schedule[i - 2].rotate_right(19)
            ^ (schedule[i - 2] >> 10);
        schedule[i] = schedule[i - 16]
            .wrapping_add(s0)
            .wrapping_add(schedule[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(schedule[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_strips_prefix_excludes_sig_and_sorts() {
        let url = Url::parse(
            "https://comix.to/api/v1/manga?order%5Bscore%5D=desc&page=1&content_rating%5B%5D=safe&content_rating%5B%5D=suggestive&limit=28&_=ignored",
        )
        .unwrap();
        assert_eq!(
            canonical(&url),
            "/manga?content_rating[0]=safe&content_rating[1]=suggestive&limit=28&order[score]=desc&page=1"
        );
    }

    #[test]
    fn canonical_without_query() {
        let url = Url::parse("https://comix.to/api/v1/manga/g2rk").unwrap();
        assert_eq!(canonical(&url), "/manga/g2rk");
    }

    #[test]
    fn decrypt_unmasks_rotated_payload() {
        let mut material = vec![0u8; MATERIAL_SIZE];
        for (i, byte) in material.get_mut(64..).unwrap().iter_mut().enumerate() {
            *byte = u8::try_from(i % 251).unwrap();
        }
        let key = SiteKey::of("kid1".to_owned(), &material, false).unwrap();
        let plain = miniz_oxide::deflate::compress_to_vec(b"{\"ok\":true}", 6);
        let start: u16 = 1030;
        let rotation = usize::from(start) % MASK_SIZE;
        let mut payload = start.to_be_bytes().to_vec();
        for (i, byte) in plain.iter().enumerate() {
            payload.push(byte ^ *material.get(64 + (rotation + i) % MASK_SIZE).unwrap());
        }
        assert_eq!(key.decrypt(&payload).unwrap(), "{\"ok\":true}");
    }
}
