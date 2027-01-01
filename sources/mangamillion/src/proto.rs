use ext_common::api::SourceError;

enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

struct Field<'a> {
    number: u32,
    value: Value<'a>,
}

pub(crate) struct Message<'a> {
    fields: Vec<Field<'a>>,
}

fn malformed(what: &str) -> SourceError {
    SourceError::Other(format!("malformed protobuf: {what}"))
}

fn varint(bytes: &[u8], index: &mut usize) -> Result<u64, SourceError> {
    let mut result = 0_u64;
    let mut shift = 0_u32;
    loop {
        let byte = *bytes
            .get(*index)
            .ok_or_else(|| malformed("truncated varint"))?;
        *index += 1;
        result |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err(malformed("varint too long"));
        }
    }
}

fn fields(bytes: &[u8]) -> Result<Vec<Field<'_>>, SourceError> {
    let mut out = Vec::new();
    let mut index = 0_usize;
    while index < bytes.len() {
        let key = varint(bytes, &mut index)?;
        let number = u32::try_from(key >> 3).map_err(|_error| malformed("field number"))?;
        match key & 0x7 {
            0 => {
                let value = varint(bytes, &mut index)?;
                out.push(Field {
                    number,
                    value: Value::Varint(value),
                });
            }
            1 => index += 8,
            2 => {
                let length = usize::try_from(varint(bytes, &mut index)?)
                    .map_err(|_error| malformed("length"))?;
                let end = index
                    .checked_add(length)
                    .filter(|end| *end <= bytes.len())
                    .ok_or_else(|| malformed("truncated field"))?;
                out.push(Field {
                    number,
                    value: Value::Bytes(
                        bytes
                            .get(index..end)
                            .ok_or_else(|| SourceError::Other("invalid bytes index".to_owned()))?,
                    ),
                });
                index = end;
            }
            5 => index += 4,
            other => return Err(malformed(&format!("wire type {other}"))),
        }
    }
    if index > bytes.len() {
        return Err(malformed("fixed-size field past the end"));
    }
    Ok(out)
}

impl<'a> Message<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Result<Self, SourceError> {
        Ok(Self {
            fields: fields(bytes)?,
        })
    }

    fn values(&self, number: u32) -> impl Iterator<Item = &Value<'a>> {
        self.fields
            .iter()
            .filter(move |field| field.number == number)
            .map(|field| &field.value)
    }

    pub(crate) fn int(&self, number: u32) -> Option<i64> {
        match self.values(number).last()? {
            Value::Varint(value) => Some(i64::from_ne_bytes(value.to_ne_bytes())),
            Value::Bytes(_) => None,
        }
    }

    pub(crate) fn string(&self, number: u32) -> Option<String> {
        match self.values(number).last()? {
            Value::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            Value::Varint(_) => None,
        }
    }

    pub(crate) fn strings(&self, number: u32) -> Vec<String> {
        self.values(number)
            .filter_map(|value| match value {
                Value::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
                Value::Varint(_) => None,
            })
            .collect()
    }

    pub(crate) fn message(&self, number: u32) -> Result<Option<Self>, SourceError> {
        match self.values(number).last() {
            Some(Value::Bytes(bytes)) => Self::parse(bytes).map(Some),
            _ => Ok(None),
        }
    }

    pub(crate) fn messages(&self, number: u32) -> Result<Vec<Self>, SourceError> {
        self.values(number)
            .filter_map(|value| match value {
                Value::Bytes(bytes) => Some(Self::parse(bytes)),
                Value::Varint(_) => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_strings_ints_and_nested_messages() {
        let bytes = [
            0x0A, 0x07, 0x12, 0x02, b'a', b'b', 0x18, 0x96, 0x01, 0x22, 0x01, b'x',
        ];
        let root = Message::parse(&bytes).expect("parse");
        let inner = root.message(1).expect("message").expect("present");
        assert_eq!(inner.string(2).as_deref(), Some("ab"));
        assert_eq!(inner.int(3), Some(150));
        assert_eq!(root.string(4).as_deref(), Some("x"));
        assert!(root.message(9).expect("absent").is_none());
    }

    #[test]
    fn rejects_truncated_input() {
        assert!(Message::parse(&[0x0A, 0x05, b'a']).is_err());
    }
}
