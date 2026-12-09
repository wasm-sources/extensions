use ext_common::api::SourceError;

pub enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

impl Field<'_> {
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Bytes(bytes) => String::from_utf8(bytes.to_vec()).ok(),
            Self::Varint(_) => None,
        }
    }

    pub fn int(&self) -> Option<i64> {
        match self {
            Self::Varint(value) => i64::try_from(*value).ok(),
            Self::Bytes(_) => None,
        }
    }

    pub fn message(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(bytes) => Some(bytes),
            Self::Varint(_) => None,
        }
    }
}

fn varint(bytes: &[u8], index: &mut usize) -> Result<u64, SourceError> {
    let mut result = 0_u64;
    let mut shift = 0_u32;
    loop {
        let Some(byte) = bytes.get(*index).copied() else {
            return Err(SourceError::Other("truncated varint".to_owned()));
        };
        *index += 1;
        result |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err(SourceError::Other("varint too long".to_owned()));
        }
    }
}

pub fn fields(bytes: &[u8]) -> Result<Vec<(u32, Field<'_>)>, SourceError> {
    let mut out = Vec::new();
    let mut index = 0_usize;
    while index < bytes.len() {
        let key = varint(bytes, &mut index)?;
        let field = u32::try_from(key >> 3)
            .map_err(|_| SourceError::Other("field number out of range".to_owned()))?;
        match key & 0x7 {
            0 => {
                let value = varint(bytes, &mut index)?;
                out.push((field, Field::Varint(value)));
            }
            2 => {
                let length = usize::try_from(varint(bytes, &mut index)?)
                    .map_err(|_| SourceError::Other("length out of range".to_owned()))?;
                let end = index
                    .checked_add(length)
                    .filter(|end| *end <= bytes.len())
                    .ok_or_else(|| SourceError::Other("truncated field".to_owned()))?;
                out.push((field, Field::Bytes(&bytes[index..end])));
                index = end;
            }
            1 => index += 8,
            5 => index += 4,
            other => {
                return Err(SourceError::Other(format!("unsupported wire type {other}")));
            }
        }
    }
    Ok(out)
}

pub fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = u8::try_from(value & 0x7F).unwrap_or(0);
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn write_key(out: &mut Vec<u8>, field: u32, wire_type: u64) {
    write_varint(out, u64::from(field) << 3 | wire_type);
}

pub fn write_message(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
    write_key(out, field, 2);
    write_varint(out, u64::try_from(payload.len()).unwrap_or(0));
    out.extend_from_slice(payload);
}

pub fn write_text(out: &mut Vec<u8>, field: u32, text: &str) {
    write_message(out, field, text.as_bytes());
}

pub fn write_int(out: &mut Vec<u8>, field: u32, value: i64) {
    write_key(out, field, 0);
    write_varint(out, u64::try_from(value).unwrap_or(0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_varints_and_messages() {
        let bytes = [0x0A, 0x03, b'a', b'b', b'c', 0x10, 0x05];
        let parsed = fields(&bytes).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, 1);
        assert_eq!(parsed[0].1.text().as_deref(), Some("abc"));
        assert_eq!(parsed[1].1.int(), Some(5));
    }

    #[test]
    fn writes_the_wire_format_the_original_produces() {
        let mut body = Vec::new();
        let mut device = Vec::new();
        write_int(&mut device, 3, 2);
        write_message(&mut body, 1, &device);
        write_int(&mut body, 2, 1175);
        assert_eq!(body, vec![0x0A, 0x02, 0x18, 0x02, 0x10, 0x97, 0x09]);
    }

    #[test]
    fn rejects_truncated_input() {
        assert!(fields(&[0x0A, 0x05, b'a']).is_err());
        assert!(fields(&[0x10]).is_err());
    }
}
