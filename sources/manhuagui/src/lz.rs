const BASE_64_KEY: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=";

struct Context {
    input: Vec<char>,
    reset: i32,
    index: usize,
    value: i32,
    position: i32,
    bits: i32,
    max_power: i32,
    power: i32,
}

impl Context {
    fn new(input: &str, reset: i32) -> Self {
        let mut context = Self {
            input: input.chars().collect(),
            reset,
            index: 1,
            value: 0,
            position: reset,
            bits: 0,
            max_power: 1 << 2,
            power: 1,
        };
        context.value = context.next_value(0);
        context
    }

    fn next_value(&self, index: usize) -> i32 {
        self.input.get(index).map_or(-1, |ch| {
            BASE_64_KEY
                .chars()
                .position(|known| known == *ch)
                .map_or(-1, |position| i32::try_from(position).unwrap_or(-1))
        })
    }

    fn loop_until_max_power(&mut self) {
        while self.power != self.max_power {
            let resb = self.value & self.position;
            self.position >>= 1;
            if self.position == 0 {
                self.position = self.reset;
                self.value = self.next_value(self.index);
                self.index += 1;
            }
            self.bits |= i32::from(resb > 0) * self.power;
            self.power <<= 1;
        }
    }
}

fn char_from_code(code: i32) -> char {
    u32::try_from(code)
        .ok()
        .and_then(char::from_u32)
        .unwrap_or('\u{fffd}')
}

fn first_char(text: &str) -> char {
    text.chars().next().unwrap_or('\u{fffd}')
}

#[must_use]
pub(crate) fn decompress_from_base64(input: &str) -> String {
    let mut data = Context::new(input, 32);
    let mut dictionary: Vec<String> = (0..3).map(|index| index.to_string()).collect();
    let mut result = String::new();
    let mut enlarge_in: i32 = 4;
    let mut num_bits: i32 = 3;

    data.loop_until_max_power();

    let mut current = match data.bits {
        0 => {
            data.bits = 0;
            data.max_power = 1 << 8;
            data.power = 1;
            data.loop_until_max_power();
            char_from_code(data.bits)
        }
        1 => {
            data.bits = 0;
            data.max_power = 1 << 16;
            data.power = 1;
            data.loop_until_max_power();
            char_from_code(data.bits)
        }
        _ => return String::new(),
    };

    dictionary.push(current.to_string());
    let mut w = current.to_string();
    result.push(current);

    loop {
        if data.index > data.input.len() {
            return String::new();
        }
        data.bits = 0;
        data.max_power = 1 << num_bits;
        data.power = 1;
        data.loop_until_max_power();
        let mut code = data.bits;
        if data.bits == 0 {
            data.bits = 0;
            data.max_power = 1 << 8;
            data.power = 1;
            data.loop_until_max_power();
            current = char_from_code(data.bits);
            dictionary.push(current.to_string());
            code = i32::try_from(dictionary.len()).unwrap_or(i32::MAX) - 1;
            enlarge_in -= 1;
        } else if data.bits == 1 {
            data.bits = 0;
            data.max_power = 1 << 16;
            data.power = 1;
            data.loop_until_max_power();
            current = char_from_code(data.bits);
            dictionary.push(current.to_string());
            code = i32::try_from(dictionary.len()).unwrap_or(i32::MAX) - 1;
            enlarge_in -= 1;
        } else if data.bits == 2 {
            return result;
        }
        if enlarge_in == 0 {
            enlarge_in = 1 << num_bits;
            num_bits += 1;
        }
        let code_index = usize::try_from(code).unwrap_or(usize::MAX);
        let entry = match code_index.cmp(&dictionary.len()) {
            std::cmp::Ordering::Less => dictionary.get(code_index).cloned().unwrap_or_default(),
            std::cmp::Ordering::Equal => format!("{w}{}", first_char(&w)),
            std::cmp::Ordering::Greater => return String::new(),
        };
        result.push_str(&entry);
        dictionary.push(format!("{w}{}", first_char(&entry)));
        enlarge_in -= 1;
        w = entry;
        if enlarge_in == 0 {
            enlarge_in = 1 << num_bits;
            num_bits += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_known_base64_payloads() {
        assert_eq!(decompress_from_base64("BIUwNmD2CEQ="), "Hello!");
        assert_eq!(decompress_from_base64("IYIwxqHkA==="), "abcabcabc");
    }

    #[test]
    fn does_not_panic_on_invalid_input() {
        let _decoded = decompress_from_base64("");
        let _decoded = decompress_from_base64("!!!");
    }
}
