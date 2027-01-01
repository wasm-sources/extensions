use ext_common::api::SourceError;

pub(crate) enum Field<'a> {
    Varint,
    Bytes(&'a [u8]),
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

pub(crate) fn fields(bytes: &[u8]) -> Result<Vec<(u32, Field<'_>)>, SourceError> {
    let mut out = Vec::new();
    let mut index = 0_usize;
    while index < bytes.len() {
        let key = varint(bytes, &mut index)?;
        let field = u32::try_from(key >> 3)
            .map_err(|_error| SourceError::Other("field number out of range".to_owned()))?;
        match key & 0x7 {
            0 => {
                varint(bytes, &mut index)?;
                out.push((field, Field::Varint));
            }
            2 => {
                let length = usize::try_from(varint(bytes, &mut index)?)
                    .map_err(|_error| SourceError::Other("length out of range".to_owned()))?;
                let end = index
                    .checked_add(length)
                    .filter(|end| *end <= bytes.len())
                    .ok_or_else(|| SourceError::Other("truncated field".to_owned()))?;
                out.push((
                    field,
                    Field::Bytes(
                        bytes
                            .get(index..end)
                            .ok_or_else(|| SourceError::Other("invalid bytes index".to_owned()))?,
                    ),
                ));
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

pub(crate) fn text(field: &Field<'_>) -> Option<String> {
    match field {
        Field::Bytes(bytes) => String::from_utf8(bytes.to_vec()).ok(),
        Field::Varint => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_length_delimited_strings() {
        let bytes = [0x0A, 0x03, b'a', b'b', b'c', 0x10, 0x05];
        let parsed = fields(&bytes).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed.first().unwrap().0, 1);
        assert_eq!(text(&parsed.first().unwrap().1).as_deref(), Some("abc"));
        assert!(matches!(parsed.get(1).unwrap().1, Field::Varint));
    }

    #[test]
    fn rejects_truncated_input() {
        assert!(fields(&[0x0A, 0x05, b'a']).is_err());
        assert!(fields(&[0x10]).is_err());
    }
}
