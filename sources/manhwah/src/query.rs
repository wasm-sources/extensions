fn needs_encoding(byte: u8) -> bool {
    !(0x20..0x7F).contains(&byte)
        || matches!(
            byte,
            b' ' | b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | b'%'
        )
}

pub(crate) fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if needs_encoding(byte) {
            out.push('%');
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02X}"));
        } else {
            out.push(char::from(byte));
        }
    }
    out
}
