pub const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn needs_encoding(byte: u8) -> bool {
    !(0x20..0x7F).contains(&byte)
        || matches!(
            byte,
            b' ' | b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | b'%'
        )
}

pub fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if needs_encoding(byte) {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0F)]));
        } else {
            out.push(char::from(byte));
        }
    }
    out
}
