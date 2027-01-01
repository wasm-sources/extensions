const WIDTH: usize = 256;
const CHUNKS: usize = 6;
const WIDTH_F: f64 = 256.0;
const DIGITS: i32 = 52;
const MASK: usize = WIDTH - 1;

pub(crate) struct SeedRandom {
    arc4: Arc4,
}

impl SeedRandom {
    #[must_use]
    pub(crate) fn new(seed: &str) -> Self {
        Self {
            arc4: Arc4::new(&mixkey(seed)),
        }
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "the generator is defined over doubles; the mixed values stay below 2^53"
    )]
    pub(crate) fn next_double(&mut self) -> f64 {
        let mut n = self.arc4.g(CHUNKS) as f64;
        let mut d = WIDTH_F.powi(i32::try_from(CHUNKS).unwrap_or(6));
        let significance = 2f64.powi(DIGITS);
        let overflow = significance * 2.0;
        let mut x: i64 = 0;
        while n < significance {
            n = (n + x as f64) * WIDTH_F;
            d *= WIDTH_F;
            x = self.arc4.g(1);
        }
        while n >= overflow {
            n /= 2.0;
            d /= 2.0;
            x >>= 1;
        }
        (n + x as f64) / d
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        reason = "floor of a value in [0, len) is a valid index"
    )]
    pub(crate) fn shuffle(&mut self, len: usize) -> Vec<usize> {
        let mut keys: Vec<usize> = (0..len).collect();
        let mut shuffled = Vec::with_capacity(len);
        for _ in 0..len {
            let scaled = self.next_double() * keys.len() as f64;
            let index = (scaled.floor() as usize).min(keys.len().saturating_sub(1));
            shuffled.push(keys.remove(index));
        }
        shuffled
    }
}

#[expect(
    clippy::indexing_slicing,
    reason = "The key buffer has WIDTH slots and the slot index is masked with WIDTH - 1"
)]
fn mixkey(seed: &str) -> Vec<usize> {
    let units: Vec<u16> = seed.encode_utf16().collect();
    let mut key = [0usize; WIDTH];
    let mut smear: i32 = 0;
    for (j, unit) in units.iter().enumerate() {
        let slot = j & MASK;
        let current = i32::try_from(key[slot]).unwrap_or(0);
        smear ^= current.wrapping_mul(19);
        let mixed = smear.wrapping_add(i32::from(*unit)) & i32::try_from(MASK).unwrap_or(255);
        key[slot] = usize::try_from(mixed).unwrap_or(0);
    }
    key[..units.len().min(WIDTH)].to_vec()
}

struct Arc4 {
    i: usize,
    j: usize,
    s: [usize; WIDTH],
}

impl Arc4 {
    #[expect(
        clippy::indexing_slicing,
        reason = "Seed indices are masked to the 256-slot state and the effective key is never empty"
    )]
    fn new(key: &[usize]) -> Self {
        let effective: Vec<usize> = if key.is_empty() {
            vec![0]
        } else {
            key.to_vec()
        };
        let mut s = [0usize; WIDTH];
        for (index, slot) in s.iter_mut().enumerate() {
            *slot = index;
        }
        let mut j = 0usize;
        for k in 0..WIDTH {
            let t = s[k];
            j = (j + effective[k % effective.len()] + t) & MASK;
            s[k] = s[j];
            s[j] = t;
        }
        let mut arc4 = Self { i: 0, j: 0, s };
        arc4.g(WIDTH);
        arc4
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "The generator masks each index to the width of the 256-entry state"
    )]
    fn g(&mut self, count: usize) -> i64 {
        let mut r: i64 = 0;
        for _ in 0..count {
            self.i = (self.i + 1) & MASK;
            let t = self.s[self.i];
            self.j = (self.j + t) & MASK;
            let sj = self.s[self.j];
            self.s[self.i] = sj;
            self.s[self.j] = t;
            let output = i64::try_from(self.s[(sj + t) & MASK]).unwrap_or(0);
            r = r.wrapping_mul(256).wrapping_add(output);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_shuffle() {
        let first = SeedRandom::new("abc").shuffle(8);
        let second = SeedRandom::new("abc").shuffle(8);
        assert_eq!(first, second);
        let mut sorted = first;
        sorted.sort_unstable();
        assert_eq!(sorted, (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn doubles_are_in_the_unit_range() {
        let mut rng = SeedRandom::new("seed");
        for _ in 0..100 {
            let value = rng.next_double();
            assert!((0.0..1.0).contains(&value));
        }
    }
}
