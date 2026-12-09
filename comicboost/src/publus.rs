use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::SourceError;

const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub struct Decoded {
    pub json: String,
    pub keys: Vec<Vec<i32>>,
}

struct State {
    payload: Vec<i32>,
    length: usize,
    key1: [i32; 32],
    key2: [i32; 32],
    key3: [i32; 32],
}

pub fn decode(data: &str, filename: &str) -> Result<Decoded, SourceError> {
    let filename_key: Vec<i32> = filename.bytes().map(i32::from).collect();
    let mut state = base64_header(data)?;

    mod14_mutate(0, &mut state);
    mod6_xor_loop(&filename_key, &mut state);
    mod10_shuffle_a(&filename_key, &mut state);
    mod12_shuffle_b(&filename_key, &mut state);
    mod15_mix(&mut state);
    mod7_update_keys(&filename_key, &mut state);
    mod14_mutate(1, &mut state);
    mod14_mutate(2, &mut state);
    mod14_mutate(3, &mut state);
    let json = mod4_decrypt(&filename_key, &state)?;

    Ok(Decoded {
        json,
        keys: vec![
            state.key1.to_vec(),
            state.key2.to_vec(),
            state.key3.to_vec(),
        ],
    })
}

fn base64_header(data: &str) -> Result<State, SourceError> {
    let invalid = || SourceError::Other("invalid publus header".to_owned());
    let mut map = [-1i32; 256];
    for (index, byte) in B64_CHARS.iter().enumerate() {
        map[usize::from(*byte)] = i32::try_from(index).map_err(|_| invalid())?;
    }

    let bytes = data.as_bytes();
    let mut keys = [[0i32; 32], [0i32; 32], [0i32; 32]];
    let mut target = 0usize;
    let mut index = 0usize;
    let mut offset = 0usize;

    while offset < 128 {
        if offset >= bytes.len() {
            break;
        }
        if offset + 3 >= bytes.len() {
            return Err(invalid());
        }
        let first = map[usize::from(bytes[offset])];
        let second = map[usize::from(bytes[offset + 1])];
        let third = map[usize::from(bytes[offset + 2])];
        let fourth = map[usize::from(bytes[offset + 3])];
        offset += 4;

        let byte_one = (first << 2) | (second >> 4);
        let byte_two = ((second & 0xF) << 4) | (third >> 2);
        let byte_three = ((third & 0x3) << 6) | fourth;

        write_key(&mut keys, target, index, byte_one)?;
        index += 1;
        if offset == 88 {
            target = 2;
            index = 0;
        }
        write_key(&mut keys, target, index, byte_two)?;
        index += 1;
        if offset == 44 {
            target = 1;
            index = 0;
        }
        write_key(&mut keys, target, index, byte_three)?;
        index += 1;
    }

    let payload_bytes = data.get(128..).ok_or_else(invalid)?;
    let payload: Vec<i32> = STANDARD
        .decode(payload_bytes)
        .map_err(|_| invalid())?
        .into_iter()
        .map(i32::from)
        .collect();
    let length = payload.len();

    Ok(State {
        payload,
        length,
        key1: keys[0],
        key2: keys[1],
        key3: keys[2],
    })
}

fn write_key(
    keys: &mut [[i32; 32]; 3],
    target: usize,
    index: usize,
    value: i32,
) -> Result<(), SourceError> {
    let slot = keys
        .get_mut(target)
        .and_then(|key| key.get_mut(index))
        .ok_or_else(|| SourceError::Other("invalid publus key".to_owned()))?;
    *slot = value;
    Ok(())
}

fn rc4_ksa(key: &[u8]) -> [i32; 256] {
    let mut box_state = [0i32; 256];
    for (index, slot) in box_state.iter_mut().enumerate() {
        *slot = i32::try_from(index).unwrap_or(0);
    }
    let mut swap_index = 0usize;
    for index in 0..256 {
        let value = usize::try_from(box_state[index]).unwrap_or(0);
        swap_index = (swap_index + value + usize::from(key[index % key.len()])) % 256;
        box_state.swap(index, swap_index);
    }
    box_state
}

fn rc4_key(arrays: &[&[i32]]) -> Vec<u8> {
    let mut key = Vec::new();
    for array in arrays {
        key.extend(
            array
                .iter()
                .map(|value| u8::try_from(*value & 0xFF).unwrap_or(0)),
        );
    }
    key
}

fn rc4(data: &[u8], key: &[u8]) -> Vec<u8> {
    let mut box_state = rc4_ksa(key);
    let mut first = 0usize;
    let mut second = 0usize;
    let mut out = Vec::with_capacity(data.len());
    for byte in data {
        first = (first + 1) % 256;
        let first_value = usize::try_from(box_state[first]).unwrap_or(0);
        second = (second + first_value) % 256;
        box_state.swap(first, second);
        let left = usize::try_from(box_state[first]).unwrap_or(0);
        let right = usize::try_from(box_state[second]).unwrap_or(0);
        let stream = u8::try_from(box_state[(left + right) % 256] & 0xFF).unwrap_or(0);
        out.push(*byte ^ stream);
    }
    out
}

fn rc4_ints(data: &[i32], key: &[u8]) -> Vec<i32> {
    let raw: Vec<u8> = data
        .iter()
        .map(|value| u8::try_from(*value & 0xFF).unwrap_or(0))
        .collect();
    rc4(&raw, key).into_iter().map(i32::from).collect()
}

fn unsigned_shift(value: i32, shift: u32) -> i32 {
    let raw = u32::from_ne_bytes(value.to_ne_bytes());
    i32::from_ne_bytes(raw.wrapping_shr(shift).to_ne_bytes())
}

fn checksum(mode: u8, state: &State) -> (i32, i32) {
    let parts: [&[i32]; 3] = match mode {
        1 => [&state.key1, &state.key2, &[]],
        2 => [&state.key1, &[], &state.key3],
        3 => [&[], &state.key2, &state.key3],
        _ => [&state.key1, &state.key2, &state.key3],
    };
    let mut total = 0i32;
    let mut acc_xor = 0i32;
    for part in parts {
        for value in part.iter().take(32) {
            total = total.wrapping_add(*value) & 0xFF;
            acc_xor ^= *value;
        }
    }
    (total, acc_xor)
}

fn mod14_mutate(mode: u8, state: &mut State) {
    let (sum, acc_xor) = checksum(mode, state);
    let flags = BlockFlags {
        k_flag: (sum & 0x2) == 0,
        y_flag: (sum & 0x4) == 0,
        m_flag: (sum & 0x8) == 0,
        m: unsigned_shift(acc_xor, 5) & 0x7,
        sum,
        xor_sum: acc_xor,
    };
    if mode == 0 {
        let length = state.length;
        apply_blocks(&mut state.payload, length, &flags);
    } else {
        let target: &mut [i32] = match mode {
            1 => &mut state.key3,
            2 => &mut state.key2,
            _ => &mut state.key1,
        };
        apply_blocks(target, 32, &flags);
    }
}

struct BlockFlags {
    k_flag: bool,
    y_flag: bool,
    m_flag: bool,
    m: i32,
    sum: i32,
    xor_sum: i32,
}

fn apply_blocks(target: &mut [i32], length: usize, flags: &BlockFlags) {
    let high_shift = u32::try_from(8 - flags.m).unwrap_or(0);
    let mut position = 0usize;
    while position < length {
        let mut block_end = position + 32;
        let is_last = block_end > length;
        if is_last {
            block_end = length;
        }
        let width = block_end - position;

        let mut run_sum = flags.sum;
        let mut run_xor = flags.xor_sum;
        let mut buffer = [0i32; 32];
        for offset in 0..width {
            let mut value = target[position + offset];
            if flags.k_flag {
                value = ((0x55 & value) << 1) | (unsigned_shift(value, 1) & 0x55);
            }
            if flags.y_flag {
                value = ((0x33 & value) << 2) | (unsigned_shift(value, 2) & 0x33);
            }
            if flags.m_flag {
                value = ((0xF & value) << 4) | (unsigned_shift(value, 4) & 0xF);
            }
            buffer[offset] = value;
            run_sum = run_sum.wrapping_add(value) & 0xFF;
            run_xor ^= value;
        }

        for offset in 0..width {
            for step in 1..=6u32 {
                let mask = (1usize << step) - 1;
                if (offset & mask) != mask {
                    break;
                }
                let bit = 1i32 << step;
                if (run_sum & bit) != bit {
                    block_swap(&mut buffer, offset - (1usize << (step - 1)), offset);
                }
            }
        }

        let mut rotation = unsigned_shift(run_xor, 3);
        rotation = if is_last {
            rotation % i32::try_from(width).unwrap_or(1)
        } else {
            rotation & 0x1F
        };

        write_block(
            target,
            position,
            block_end,
            &buffer,
            width,
            flags.m,
            (rotation, high_shift),
        );
        position = block_end;
    }
}

fn write_block(
    target: &mut [i32],
    start: usize,
    end: usize,
    buffer: &[i32; 32],
    width: usize,
    m: i32,
    shift: (i32, u32),
) {
    let (rotation, high_shift) = shift;
    let width_signed = i32::try_from(width).unwrap_or(0);
    if m == 0 {
        let mut source = width_signed - rotation;
        if usize::try_from(source).unwrap_or(0) == width {
            source = 0;
        }
        let mut source = usize::try_from(source).unwrap_or(0);
        for slot in &mut target[start..end] {
            *slot = buffer[source];
            source += 1;
            if source == width {
                source = 0;
            }
        }
    } else {
        let mut source = usize::try_from(width_signed - rotation - 1).unwrap_or(0);
        for slot in &mut target[start..end] {
            let mut value = (buffer[source] << high_shift) & 0xFF;
            source += 1;
            if source == width {
                source = 0;
            }
            value |= unsigned_shift(buffer[source], u32::try_from(m).unwrap_or(0));
            *slot = value & 0xFF;
        }
    }
}

fn block_swap(buffer: &mut [i32], start: usize, end: usize) {
    let mut low = start;
    let mut high = end;
    while high > start {
        buffer.swap(low, high);
        high -= 1;
        low = low.wrapping_sub(1);
    }
}

fn mod6_xor_loop(filename_key: &[i32], state: &mut State) {
    let key = rc4_key(&[&state.key2, filename_key, &state.key3]);
    let sbox = rc4_ksa(&key);
    for index in 0..state.length {
        state.payload[index] ^= sbox[index % 256];
    }
}

fn mod10_shuffle_a(filename_key: &[i32], state: &mut State) {
    let length = i32::try_from(state.length).unwrap_or(0);
    let start = (length | 1) - 2;
    let key = rc4_key(&[filename_key, &state.key1, &state.key2]);
    xor_keystream_down(state, start, &key);
}

fn mod12_shuffle_b(filename_key: &[i32], state: &mut State) {
    let length = i32::try_from(state.length).unwrap_or(0);
    let start = (length - 1) & -2;
    let key = rc4_key(&[&state.key3, filename_key, &state.key1]);
    xor_keystream_down(state, start, &key);
}

fn xor_keystream_down(state: &mut State, start: i32, key: &[u8]) {
    if start < 0 {
        return;
    }
    let count = usize::try_from(start / 2 + 1).unwrap_or(0);
    let keystream = rc4(&vec![0u8; count], key);
    for (index, byte) in keystream.iter().enumerate() {
        let offset = start - 2 * i32::try_from(index).unwrap_or(0);
        if let Ok(offset) = usize::try_from(offset) {
            state.payload[offset] ^= i32::from(*byte);
        }
    }
}

fn read_slot(state: &State, slot: usize, index: usize) -> i32 {
    match slot {
        0 => state.key1[index],
        1 => state.key2[index],
        2 => state.key3[index],
        _ => state.payload[index],
    }
}

fn write_slot(state: &mut State, slot: usize, index: usize, value: i32) {
    match slot {
        0 => state.key1[index] = value,
        1 => state.key2[index] = value,
        2 => state.key3[index] = value,
        _ => state.payload[index] = value,
    }
}

fn swap_slots(state: &mut State, first: usize, second: usize, index: usize) {
    if first == second {
        return;
    }
    let left = read_slot(state, first, index);
    let right = read_slot(state, second, index);
    write_slot(state, first, index, right);
    write_slot(state, second, index, left);
}

fn mod15_mix(state: &mut State) {
    let limit = state.length.min(32);
    for index in 0..limit {
        let value =
            state.payload[index] ^ state.key1[index] ^ state.key2[index] ^ state.key3[index];

        let high = match value & 0xC {
            0 => 0,
            4 => 1,
            8 => 2,
            _ => 3,
        };
        let low = match value & 0x3 {
            1 => 1,
            2 => 2,
            3 => 3,
            _ => 0,
        };
        swap_slots(state, high, low, index);

        let high_second = match value & 0xC0 {
            0 => 0,
            0x40 => 1,
            0x80 => 2,
            _ => 3,
        };
        let middle = match value & 0x30 {
            0 => 0,
            0x10 => 1,
            0x20 => 2,
            _ => 3,
        };
        swap_slots(state, high_second, middle, index);
    }
}

fn mod7_update_keys(filename_key: &[i32], state: &mut State) {
    state.key3 = rc4_state_key(&state.key3, &state.key2, &state.key1, filename_key);
    let key3 = state.key3;
    state.key2 = rc4_state_key(&state.key2, &state.key1, filename_key, &key3);
    let key2 = state.key2;
    state.key1 = rc4_state_key(&state.key1, filename_key, &key3, &key2);
}

fn rc4_state_key(data: &[i32; 32], first: &[i32], second: &[i32], third: &[i32]) -> [i32; 32] {
    let key = rc4_key(&[first, second, third]);
    let values = rc4_ints(data, &key);
    let mut out = [0i32; 32];
    for (slot, value) in out.iter_mut().zip(values) {
        *slot = value;
    }
    out
}

fn mod4_decrypt(filename_key: &[i32], state: &State) -> Result<String, SourceError> {
    let key = rc4_key(&[&state.key3, &state.key2, filename_key]);
    let raw: Vec<u8> = state
        .payload
        .iter()
        .map(|value| u8::try_from(*value & 0xFF).unwrap_or(0))
        .collect();
    String::from_utf8(rc4(&raw, &key))
        .map_err(|_| SourceError::Other("invalid publus payload".to_owned()))
}

pub fn generate_filename(page_id: &str, keys: &[Vec<i32>], page_number: i32) -> String {
    let Some(key_one) = keys.first().filter(|key| !key.is_empty()) else {
        return format!("{page_id}/{page_number}.jpeg");
    };
    let empty = Vec::new();
    let key_two = keys.get(1).unwrap_or(&empty);
    let key_three = keys.get(2).unwrap_or(&empty);

    let file_name = page_number.to_string();
    let parent_folder = format!("{page_id}/");
    let key_bytes: Vec<i32> = key_one
        .iter()
        .enumerate()
        .map(|(index, value)| {
            value
                ^ key_two.get(index).copied().unwrap_or(0)
                ^ key_three.get(index).copied().unwrap_or(0)
        })
        .collect();

    let path = format!("{parent_folder}{file_name}");
    let path_codes: Vec<u32> = path.chars().map(u32::from).collect();
    let table = path_table(&path_codes);

    let mut rounds = 3i32;
    let mut total = (file_name.len() << 1) + table.len() * 2;
    while total < 256 {
        rounds += 1;
        total += table.len();
    }

    let (mix_j, mix_k, mix_l) = mix_state(
        &table,
        rounds,
        &key_bytes,
        (1 + parent_folder.chars().count()) << 1,
    );
    let hash = encode_hash(mix_j, mix_k, mix_l, &key_bytes);
    format!("{parent_folder}10{hash}.jpeg")
}

fn path_table(path_codes: &[u32]) -> Vec<i32> {
    let mut table = vec![0i32; (1 + path_codes.len()) * 2];
    table[0] = 0;
    table[1] = 59;
    let mut index = 2;
    for code in path_codes {
        table[index] = i32::try_from(*code >> 8).unwrap_or(0);
        table[index + 1] = i32::try_from(*code & 0xFF).unwrap_or(0);
        index += 2;
    }
    table
}

fn mix_state(table: &[i32], rounds: i32, key_bytes: &[i32], start: usize) -> (i32, i32, i32) {
    let mut mix_j = 1_670_739i32;
    let mut mix_k = 1_282_576i32;
    let mut mix_l = 2_237_221i32;
    let mut position = start;
    let mut key_index = 0usize;

    for _ in 0..rounds {
        while position < table.len() {
            let key = key_bytes.get(key_index).copied().unwrap_or(0);
            mix_l ^= table[position] ^ key;
            position += 1;
            key_index += 1;
            let product_l = 435i32.wrapping_mul(mix_l);
            let product_k = 435i32
                .wrapping_mul(mix_k)
                .wrapping_add((mix_l & 0x7) << 18)
                .wrapping_add(unsigned_shift(product_l, 22));
            let product_j = 435i32
                .wrapping_mul(mix_j)
                .wrapping_add((mix_k & 0x3) << 19)
                .wrapping_add(unsigned_shift(mix_l & 0x3F_FFF8, 3))
                .wrapping_add(unsigned_shift(product_k, 21));
            mix_l = product_l & 0x3F_FFFF;
            mix_k = product_k & 0x1F_FFFF;
            mix_j = product_j & 0x1F_FFFF;
            if key_index >= key_bytes.len() {
                key_index = 0;
            }
        }
        position = 0;
    }
    (mix_j, mix_k, mix_l)
}

fn encode_hash(mix_j: i32, mix_k: i32, mix_l: i32, key_bytes: &[i32]) -> String {
    let mut hash = String::with_capacity(16);
    for index in (0..16).step_by(2) {
        let key = key_bytes.get(index / 2).copied().unwrap_or(0);
        let value = match index {
            0 => unsigned_shift(mix_j, 13) ^ key,
            2 => (unsigned_shift(mix_j, 5) & 0xFF) ^ key,
            4 => (((mix_j & 0x1F) << 3) | unsigned_shift(mix_k, 18)) ^ key,
            6 => (unsigned_shift(mix_k, 10) & 0xFF) ^ key,
            8 => (unsigned_shift(mix_k, 2) & 0xFF) ^ key,
            10 => (((mix_k & 0x3) << 6) | unsigned_shift(mix_l, 16)) ^ key,
            12 => (unsigned_shift(mix_l, 8) & 0xFF) ^ key,
            _ => (mix_l & 0xFF) ^ key,
        };
        hash.push(nibble_char(unsigned_shift(value, 4)));
        hash.push(nibble_char(value & 0xF));
    }
    hash
}

fn nibble_char(value: i32) -> char {
    let code = if value < 10 { 48 + value } else { 87 + value };
    u8::try_from(code).map_or('?', char::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc4_matches_the_known_vector() {
        assert_eq!(
            rc4(b"Plaintext", b"Key"),
            vec![0xBB, 0xF3, 0x16, 0xE8, 0xD9, 0x40, 0xAF, 0x0A, 0xD3]
        );
    }

    #[test]
    fn filenames_without_keys_are_plain() {
        assert_eq!(generate_filename("dir/page", &[], 3), "dir/page/3.jpeg");
    }

    #[test]
    fn filenames_use_lowercase_hex_digits() {
        let name = generate_filename("p", &[vec![1; 32], vec![2; 32], vec![3; 32]], 0);
        assert!(name.starts_with("p/10"));
        let hash = &name["p/10".len()..];
        assert_eq!(hash.len(), 21);
        assert_eq!(&hash.as_bytes()[16..], b".jpeg");
        assert!(
            hash[..16]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
    }
}
