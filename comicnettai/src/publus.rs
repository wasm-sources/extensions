use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const CONFIG_FILENAME: &str = "configuration_pack.json";
const LOW_BITS_MASK: i32 = 4_194_296;

struct State {
    payload: Vec<i32>,
    key1: [i32; 32],
    key2: [i32; 32],
    key3: [i32; 32],
}

pub struct Decoded {
    pub json: String,
    pub keys: Vec<[i32; 32]>,
}

pub fn decode(data: &str) -> Result<Decoded, String> {
    let mut state = base64_decode(data)?;
    let filename_key = filename_key();
    mutate(0, &mut state);
    xor_loop(&filename_key, &mut state);
    shuffle_a(&filename_key, &mut state);
    shuffle_b(&filename_key, &mut state);
    mix(&mut state);
    update_keys(&filename_key, &mut state);
    mutate(1, &mut state);
    mutate(2, &mut state);
    mutate(3, &mut state);
    let json = decrypt(&filename_key, &state);
    Ok(Decoded {
        json,
        keys: vec![state.key1, state.key2, state.key3],
    })
}

fn filename_key() -> Vec<i32> {
    CONFIG_FILENAME
        .as_bytes()
        .iter()
        .map(|byte| i32::from(*byte))
        .collect()
}

fn b64_value(byte: u8) -> i32 {
    B64_ALPHABET
        .iter()
        .position(|candidate| *candidate == byte)
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1)
}

fn base64_decode(data: &str) -> Result<State, String> {
    let bytes = data.as_bytes();
    if bytes.len() < 128 {
        return Err("publus: header shorter than 128 characters".to_owned());
    }
    let mut key1 = [0_i32; 32];
    let mut key2 = [0_i32; 32];
    let mut key3 = [0_i32; 32];
    {
        let targets = [&mut key1, &mut key2, &mut key3];
        let mut target = 0_usize;
        let mut d_idx = 0_usize;
        let mut s = 0_usize;
        while s < 128 {
            let c1 = b64_value(bytes[s]);
            let c2 = b64_value(bytes[s + 1]);
            let c3 = b64_value(bytes[s + 2]);
            let c4 = b64_value(bytes[s + 3]);
            s += 4;
            targets[target][d_idx] = (c1 << 2) | (c2 >> 4);
            d_idx += 1;
            if s == 88 {
                target = 2;
                d_idx = 0;
            }
            targets[target][d_idx] = ((c2 & 15) << 4) | (c3 >> 2);
            d_idx += 1;
            if s == 44 {
                target = 1;
                d_idx = 0;
            }
            targets[target][d_idx] = ((c3 & 3) << 6) | c4;
            d_idx += 1;
        }
    }
    let body = STANDARD
        .decode(&bytes[128..])
        .map_err(|error| format!("publus: invalid payload: {error}"))?;
    Ok(State {
        payload: body.iter().map(|byte| i32::from(*byte)).collect(),
        key1,
        key2,
        key3,
    })
}

type ByteArrays = (Vec<i32>, usize, [i32; 32], [i32; 32], Option<[i32; 32]>);

fn select_arrays(mode: usize, state: &State) -> ByteArrays {
    match mode {
        3 => (state.key1.to_vec(), 32, state.key2, state.key3, None),
        2 => (state.key2.to_vec(), 32, state.key1, state.key3, None),
        1 => (state.key3.to_vec(), 32, state.key1, state.key2, None),
        _ => (
            state.payload.clone(),
            state.payload.len(),
            state.key1,
            state.key2,
            Some(state.key3),
        ),
    }
}

fn checksum(arrays: &[&[i32]]) -> (i32, i32) {
    let mut weight = 0_i32;
    let mut xor_sum = 0_i32;
    for array in arrays {
        for value in *array {
            weight = (weight + value) & 255;
            xor_sum ^= value;
        }
    }
    (weight, xor_sum)
}

fn mutate(mode: usize, state: &mut State) {
    let (mut values, length, h, u, p) = select_arrays(mode, state);
    let mut arrays: Vec<&[i32]> = vec![&h, &u];
    if let Some(values) = p.as_ref() {
        arrays.push(values);
    }
    let (weight, xor_sum) = checksum(&arrays);
    transform(&mut values, length, weight, xor_sum);
    match mode {
        3 => state.key1.copy_from_slice(&values),
        2 => state.key2.copy_from_slice(&values),
        1 => state.key3.copy_from_slice(&values),
        _ => state.payload = values,
    }
}

fn transform(values: &mut [i32], length: usize, weight: i32, xor_sum: i32) {
    let k_flag = (weight & 2) == 0;
    let y_flag = (weight & 4) == 0;
    let m_flag = (weight & 8) == 0;
    let shift = (xor_sum >> 5) & 0x7;
    let high_shift = 8 - shift;
    let mut cursor = 0_usize;
    let mut buffer = [0_i32; 32];
    while cursor < length {
        let mut block_end = cursor + 32;
        let is_last = block_end > length;
        let chunk = if is_last {
            block_end = length;
            block_end - cursor
        } else {
            32
        };
        let mut run_sum = weight;
        let mut run_xor = xor_sum;
        for slot in 0..chunk {
            let mut value = values[cursor + slot];
            if k_flag {
                value = ((0x55 & value) << 1) | ((value >> 1) & 0x55);
            }
            if y_flag {
                value = ((0x33 & value) << 2) | ((value >> 2) & 0x33);
            }
            if m_flag {
                value = ((0x0F & value) << 4) | ((value >> 4) & 0x0F);
            }
            buffer[slot] = value;
            run_sum = (run_sum + value) & 255;
            run_xor ^= value;
        }
        for pos in 0..chunk {
            for round in 1..=6_u32 {
                let bit = 1_i32 << round;
                let position = i32::try_from(pos).unwrap_or(i32::MAX);
                if (position & (bit - 1)) != (bit - 1) {
                    break;
                }
                if (run_sum & bit) != bit {
                    block_swap(&mut buffer, pos - (1_usize << (round - 1)), pos);
                }
            }
        }
        rotate(
            &mut values[cursor..block_end],
            &buffer,
            chunk,
            run_xor,
            shift,
            high_shift,
        );
        cursor = block_end;
    }
}

fn rotate(
    data: &mut [i32],
    buffer: &[i32; 32],
    chunk: usize,
    run_xor: i32,
    shift: i32,
    high_shift: i32,
) {
    let mut rot = run_xor >> 3;
    let last = data.len() < 32;
    if last {
        if let Ok(divisor) = i32::try_from(chunk) {
            rot %= divisor;
        }
    } else {
        rot &= 31;
    }
    let rot = usize::try_from(rot).unwrap_or(0);
    if shift == 0 {
        let mut src_idx = chunk - rot;
        if src_idx == chunk {
            src_idx = 0;
        }
        for slot in data {
            *slot = buffer[src_idx];
            src_idx += 1;
            if src_idx == chunk {
                src_idx = 0;
            }
        }
    } else {
        let mut src_idx = chunk - rot - 1;
        for slot in data {
            let mut value = (buffer[src_idx] << high_shift) & 0xFF;
            src_idx += 1;
            if src_idx == chunk {
                src_idx = 0;
            }
            value |= buffer[src_idx] >> shift;
            *slot = value & 255;
        }
    }
}

fn block_swap(values: &mut [i32], start: usize, end: usize) {
    let mut left = start;
    let mut right = end;
    while right > start {
        values.swap(left, right);
        right -= 1;
        left = left.saturating_sub(1);
    }
}

fn rc4_ksa(key: &[u8]) -> [u8; 256] {
    let mut s: [u8; 256] = [0; 256];
    for (index, value) in s.iter_mut().enumerate() {
        *value = u8::try_from(index).unwrap_or(0);
    }
    let mut j = 0_usize;
    for i in 0..256 {
        j = (j + usize::from(s[i]) + usize::from(key[i % key.len()])) % 256;
        s.swap(i, j);
    }
    s
}

fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s = rc4_ksa(key);
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0_usize;
    let mut j = 0_usize;
    for byte in data {
        i = (i + 1) % 256;
        j = (j + usize::from(s[i])) % 256;
        s.swap(i, j);
        out.push(s[(usize::from(s[i]) + usize::from(s[j])) % 256] ^ byte);
    }
    out
}

fn rc4_key(arrays: &[&[i32]]) -> Vec<u8> {
    let mut key = Vec::new();
    for array in arrays {
        key.extend(array.iter().map(|value| u8::try_from(*value).unwrap_or(0)));
    }
    key
}

fn ints_through_rc4(values: &[i32], key: &[u8]) -> [i32; 32] {
    let data: Vec<u8> = values
        .iter()
        .map(|value| u8::try_from(*value).unwrap_or(0))
        .collect();
    let mut out = [0_i32; 32];
    for (slot, byte) in out.iter_mut().zip(rc4(key, &data)) {
        *slot = i32::from(byte);
    }
    out
}

fn xor_loop(filename_key: &[i32], state: &mut State) {
    let s_box = rc4_ksa(&rc4_key(&[&state.key2, filename_key, &state.key3]));
    for (index, value) in state.payload.iter_mut().enumerate() {
        *value ^= i32::from(s_box[index % 256]);
    }
}

fn shuffle_a(filename_key: &[i32], state: &mut State) {
    let start = (i64::try_from(state.payload.len()).unwrap_or(0) | 1) - 2;
    let key = rc4_key(&[filename_key, &state.key1, &state.key2]);
    xor_keystream_down(state, start, &key);
}

fn shuffle_b(filename_key: &[i32], state: &mut State) {
    let start = (i64::try_from(state.payload.len()).unwrap_or(0) - 1) & -2;
    let key = rc4_key(&[&state.key3, filename_key, &state.key1]);
    xor_keystream_down(state, start, &key);
}

fn xor_keystream_down(state: &mut State, start: i64, key: &[u8]) {
    if start < 0 {
        return;
    }
    let length = usize::try_from(start / 2 + 1).unwrap_or(0);
    let keystream = rc4(key, &vec![0_u8; length]);
    for (index, byte) in keystream.into_iter().enumerate() {
        let position = start - 2 * i64::try_from(index).unwrap_or(0);
        if let Ok(position) = usize::try_from(position)
            && let Some(slot) = state.payload.get_mut(position)
        {
            *slot ^= i32::from(byte);
        }
    }
}

fn mix(state: &mut State) {
    let limit = state.payload.len().min(32);
    let mut key1 = state.key1;
    let mut key2 = state.key2;
    let mut key3 = state.key3;
    let mut payload = state.payload.clone();
    for s in 0..limit {
        let c = payload[s] ^ key1[s] ^ key2[s] ^ key3[s];
        let first = usize::try_from((c & 0x0C) >> 2).unwrap_or(0);
        let second = usize::try_from(c & 0x03).unwrap_or(0);
        swap_slots(
            &mut [&mut key1, &mut key2, &mut key3, &mut payload],
            first,
            second,
            s,
        );
        let third = usize::try_from((c & 0xC0) >> 6).unwrap_or(0);
        let fourth = usize::try_from((c & 0x30) >> 4).unwrap_or(0);
        swap_slots(
            &mut [&mut key1, &mut key2, &mut key3, &mut payload],
            third,
            fourth,
            s,
        );
    }
    state.key1 = key1;
    state.key2 = key2;
    state.key3 = key3;
    state.payload = payload;
}

fn swap_slots(arrays: &mut [&mut [i32]; 4], first: usize, second: usize, slot: usize) {
    let first_value = arrays[first][slot];
    let second_value = arrays[second][slot];
    arrays[second][slot] = first_value;
    arrays[first][slot] = second_value;
}

fn update_keys(filename_key: &[i32], state: &mut State) {
    let key3 = ints_through_rc4(
        &state.key3,
        &rc4_key(&[&state.key2, &state.key1, filename_key]),
    );
    let key2 = ints_through_rc4(&state.key2, &rc4_key(&[&state.key1, filename_key, &key3]));
    let key1 = ints_through_rc4(&state.key1, &rc4_key(&[filename_key, &key3, &key2]));
    state.key3 = key3;
    state.key2 = key2;
    state.key1 = key1;
}

fn decrypt(filename_key: &[i32], state: &State) -> String {
    let key = rc4_key(&[&state.key3, &state.key2, filename_key]);
    let data: Vec<u8> = state
        .payload
        .iter()
        .map(|value| u8::try_from(*value).unwrap_or(0))
        .collect();
    String::from_utf8_lossy(&rc4(&key, &data)).into_owned()
}

pub fn generate_filename(page_id: &str, keys: &[[i32; 32]], no: i32) -> String {
    if keys.len() < 3 {
        return format!("{page_id}/{no}.jpeg");
    }
    let (k1, k2, k3) = (&keys[0], &keys[1], &keys[2]);
    let b9w: Vec<i32> = k1
        .iter()
        .zip(k2)
        .zip(k3)
        .map(|((a, b), c)| a ^ b ^ c)
        .collect();
    let parent_folder = format!("{page_id}/");
    let file_name = no.to_string();
    let path_chars: Vec<i32> = format!("{parent_folder}{file_name}")
        .encode_utf16()
        .map(i32::from)
        .collect();
    let path_length = i32::try_from(path_chars.len()).unwrap_or(0);
    let table_size = (1 + path_length) << 1;
    let mut table = vec![0_i32; usize::try_from(table_size).unwrap_or(0)];
    table[0] = 0;
    table[1] = 59;
    let mut position = 2_usize;
    for unit in &path_chars {
        table[position] = unit >> 8;
        position += 1;
        table[position] = unit & 255;
        position += 1;
    }
    let file_name_length = i32::try_from(file_name.len()).unwrap_or(0);
    let mut rounds = 3_i32;
    let mut size = (file_name_length << 1) + table_size + table_size;
    while size < 256 {
        rounds += 1;
        size += table_size;
    }
    let (hash_high, hash_mid, hash_low) =
        scramble(&b9w, &table, table_size, rounds, &parent_folder);
    let hash = hash_string(hash_high, hash_mid, hash_low, &b9w);
    format!("{parent_folder}10{hash}.jpeg")
}

fn scramble(
    b9w: &[i32],
    table: &[i32],
    table_size: i32,
    rounds: i32,
    parent_folder: &str,
) -> (i32, i32, i32) {
    let (mut hash_high, mut hash_mid, mut hash_low) = (1_670_739_i32, 1_282_576_i32, 2_237_221_i32);
    let mut i = (1 + i32::try_from(parent_folder.len()).unwrap_or(0)) << 1;
    let mut j = 0_usize;
    for _ in 0..rounds {
        while i < table_size {
            let Ok(index) = usize::try_from(i) else {
                break;
            };
            hash_low ^= table[index] ^ b9w[j];
            i += 1;
            j += 1;
            let prod_low = 435_i32.wrapping_mul(hash_low);
            let prod_mid = 435_i32
                .wrapping_mul(hash_mid)
                .wrapping_add((hash_low & 7) << 18)
                .wrapping_add(ushr(prod_low, 22));
            let prod_high = 435_i32
                .wrapping_mul(hash_high)
                .wrapping_add((hash_mid & 3) << 19)
                .wrapping_add(ushr(hash_low & LOW_BITS_MASK, 3))
                .wrapping_add(ushr(prod_mid, 21));
            hash_low = prod_low & 4_194_303;
            hash_mid = prod_mid & 2_097_151;
            hash_high = prod_high & 2_097_151;
            if j >= b9w.len() {
                j = 0;
            }
        }
        i = 0;
    }
    (hash_high, hash_mid, hash_low)
}

fn hash_string(hash_high: i32, hash_mid: i32, hash_low: i32, b9w: &[i32]) -> String {
    let mut values = [0_u8; 16];
    for idx in (0..16).step_by(2) {
        let key_byte = b9w[idx / 2];
        let value = match idx {
            0 => ushr(hash_high, 13) ^ key_byte,
            2 => (ushr(hash_high, 5) & 0xFF) ^ key_byte,
            4 => (((hash_high & 31) << 3) | ushr(hash_mid, 18)) ^ key_byte,
            6 => (ushr(hash_mid, 10) & 0xFF) ^ key_byte,
            8 => (ushr(hash_mid, 2) & 0xFF) ^ key_byte,
            10 => (((hash_mid & 3) << 6) | ushr(hash_low, 16)) ^ key_byte,
            12 => (ushr(hash_low, 8) & 0xFF) ^ key_byte,
            14 => (hash_low & 0xFF) ^ key_byte,
            _ => 0,
        };
        values[idx] = u8::try_from(char_value(value >> 4)).unwrap_or(0);
        values[idx + 1] = u8::try_from(char_value(value & 15)).unwrap_or(0);
    }
    values.iter().map(|value| char::from(*value)).collect()
}

fn ushr(value: i32, bits: u32) -> i32 {
    let raw = u32::from_ne_bytes(value.to_ne_bytes());
    i32::from_ne_bytes((raw >> bits).to_ne_bytes())
}

fn char_value(value: i32) -> i32 {
    if value < 10 { 48 + value } else { 87 + value }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc4_matches_the_reference_vectors() {
        assert_eq!(
            rc4(b"Key", b"Plaintext"),
            b"\xBB\xF3\x16\xE8\xD9\x40\xAF\x0A\xD3".to_vec()
        );
        assert_eq!(rc4(b"Wiki", b"pedia"), b"\x10\x21\xBF\x04\x20".to_vec());
    }

    #[test]
    fn block_swap_reverses_the_block_before_the_end() {
        let mut values = [0, 1, 2, 3, 4, 5];
        block_swap(&mut values, 3, 5);
        assert_eq!(values, [0, 1, 4, 5, 2, 3]);
        let mut values = [0, 1, 2];
        block_swap(&mut values, 0, 1);
        assert_eq!(values, [1, 0, 2]);
    }

    #[test]
    fn filename_without_keys_is_the_plain_path() {
        assert_eq!(
            generate_filename("item/x.xhtml", &[], 3),
            "item/x.xhtml/3.jpeg"
        );
        let hashed = generate_filename("item/x.xhtml", &[[0; 32], [0; 32], [0; 32]], 0);
        assert!(hashed.starts_with("item/x.xhtml/10"));
        assert!(hashed.to_lowercase().ends_with(".jpeg"));
        assert_eq!(hashed.len(), "item/x.xhtml/10".len() + 16 + ".jpeg".len());
    }

    #[test]
    fn char_value_uses_lowercase_hex_digits() {
        assert_eq!(char_value(0), i32::from(b'0'));
        assert_eq!(char_value(9), i32::from(b'9'));
        assert_eq!(char_value(10), i32::from(b'a'));
        assert_eq!(char_value(15), i32::from(b'f'));
    }
}
