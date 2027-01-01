use image::{RgbaImage, imageops};
use sha2::{Digest, Sha256};
use url::Url;

pub(crate) struct GridShuffle {
    pub grid_size: u32,
    pub key: String,
    pub salt: String,
}

pub(crate) fn parse_fragment(url: &str) -> Option<GridShuffle> {
    let fragment = Url::parse(url).ok()?.fragment()?.to_owned();
    let parts: Vec<&str> = fragment.splitn(3, ':').collect();
    let [grid, key, salt] = parts.as_slice() else {
        return None;
    };
    let grid_size = grid.parse::<u32>().ok().filter(|size| *size > 0)?;
    Some(GridShuffle {
        grid_size,
        key: (*key).to_owned(),
        salt: (*salt).to_owned(),
    })
}

struct Xoshiro128StarStar {
    state: [u32; 4],
}

impl Xoshiro128StarStar {
    fn new(seed: [u8; 32]) -> Self {
        let mut bytes = seed.into_iter();
        let state = std::array::from_fn(|_| {
            u32::from_le_bytes(std::array::from_fn(|_| bytes.next().unwrap_or_default()))
        });
        Self { state }
    }

    fn next_value(&mut self) -> u32 {
        let [s0, s1, s2, s3] = &mut self.state;
        let result = s1.wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = *s1 << 9;
        *s2 ^= *s0;
        *s3 ^= *s1;
        *s1 ^= *s2;
        *s0 ^= *s3;
        *s2 ^= t;
        *s3 = s3.rotate_left(11);
        result
    }

    fn next_below(&mut self, bound: u32) -> u32 {
        self.next_value() % bound
    }
}

pub(crate) fn unshuffle(image: &RgbaImage, shuffle: &GridShuffle) -> RgbaImage {
    let (width, height) = image.dimensions();
    let grid = shuffle.grid_size;
    let columns = width / grid;
    let mut out = RgbaImage::new(width, height);
    let digest = Sha256::digest(format!("{}{}", shuffle.salt, shuffle.key).as_bytes());
    let mut seed = [0_u8; 32];
    seed.copy_from_slice(&digest);
    let mut random = Xoshiro128StarStar::new(seed);
    for _ in 0..100 {
        random.next_value();
    }
    for top in (0..height).step_by(usize::try_from(grid).unwrap_or(usize::MAX)) {
        let tile_height = grid.min(height - top);
        let mut order: Vec<u32> = (0..columns).collect();
        for i in (1..columns).rev() {
            let j = random.next_below(i + 1);
            if let (Ok(i), Ok(j)) = (usize::try_from(i), usize::try_from(j)) {
                order.swap(i, j);
            }
        }
        for (shuffled, original) in (0..columns).zip(order.iter()) {
            let tile =
                imageops::crop_imm(image, shuffled * grid, top, grid, tile_height).to_image();
            imageops::replace(&mut out, &tile, i64::from(original * grid), i64::from(top));
        }
    }
    let shuffled_width = columns * grid;
    if width > shuffled_width {
        let tail =
            imageops::crop_imm(image, shuffled_width, 0, width - shuffled_width, height).to_image();
        imageops::replace(&mut out, &tail, i64::from(shuffled_width), 0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragments_carry_grid_size_key_and_salt() {
        let shuffle = parse_fragment("https://img.example/c/x.jpg?1#32:key-1:salt-2")
            .expect("shuffle fragment");
        assert_eq!(shuffle.grid_size, 32);
        assert_eq!(shuffle.key, "key-1");
        assert_eq!(shuffle.salt, "salt-2");
        assert!(parse_fragment("https://img.example/c/x.jpg").is_none());
        assert!(parse_fragment("https://img.example/c/x.jpg#0:key:salt").is_none());
        assert!(parse_fragment("https://img.example/c/x.jpg#32:key").is_none());
    }
}
