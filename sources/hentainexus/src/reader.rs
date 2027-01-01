use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const HOSTNAME: &[u8] = b"hentainexus.com";
const PRIMES: [u16; 8] = [2, 3, 5, 7, 11, 13, 17, 19];
const PRIME_IDX_XOR_MASK: u8 = 12;

pub(crate) fn init_reader_data(script: &str) -> Option<String> {
    let after = script.split_once("initReader(\"")?.1;
    let encoded = after.split_once("\",").map_or(after, |(head, _)| head);
    decrypt(encoded)
}

#[expect(
    clippy::indexing_slicing,
    reason = "Every permutation index is reduced modulo the 256-byte state length"
)]
fn decrypt(encoded: &str) -> Option<String> {
    let mut data = STANDARD.decode(encoded.trim()).ok()?;
    if data.len() < 64 {
        return None;
    }
    for (slot, byte) in data.iter_mut().zip(HOSTNAME) {
        *slot ^= byte;
    }
    let key_stream = data.get(..64)?;
    let ciphertext = data.get(64..)?;

    let mut digest: Vec<u8> = (0..=255u8).collect();

    let mut prime_idx: u8 = 0;
    for byte in key_stream {
        prime_idx ^= *byte;
        for _ in 0..8 {
            prime_idx = if prime_idx & 1 != 0 {
                (prime_idx >> 1) ^ PRIME_IDX_XOR_MASK
            } else {
                prime_idx >> 1
            };
        }
    }
    let prime = *PRIMES.get(usize::from(prime_idx & 7))?;

    let mut key = 0usize;
    for index in 0..256 {
        key = (key + usize::from(*digest.get(index)?) + usize::from(*key_stream.get(index % 64)?))
            % 256;
        digest.swap(index, key);
    }

    let prime = usize::from(prime);
    let mut k = 0usize;
    let mut n = 0usize;
    let mut p = 0usize;
    let mut xor_key = 0usize;
    let mut out = Vec::with_capacity(ciphertext.len());
    for byte in ciphertext {
        k = (k + prime) % 256;
        n = (p + usize::from(digest[(n + usize::from(*digest.get(k)?)) % 256])) % 256;
        p = (p + k + usize::from(*digest.get(k)?)) % 256;
        digest.swap(k, n);
        xor_key = usize::from(
            digest[(n + usize::from(
                digest[(k + usize::from(*digest.get((xor_key + p) % 256)?)) % 256],
            )) % 256],
        );
        out.push(byte ^ u8::try_from(xor_key).unwrap_or_default());
    }
    Some(out.into_iter().map(char::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_reader_data_needs_the_reader_call() {
        assert!(init_reader_data("<script>nothing here</script>").is_none());
        assert!(init_reader_data("initReader(\"not base64!\")").is_none());
    }
}
