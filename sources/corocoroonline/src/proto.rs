#[derive(Clone, Copy)]
pub(crate) enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

pub(crate) type Fields<'a> = Vec<(u32, Value<'a>)>;

pub(crate) fn parse(data: &[u8]) -> Fields<'_> {
    let mut fields = Vec::new();
    let mut position = 0;
    while position < data.len() {
        let Some(key) = read_varint(data, &mut position) else {
            break;
        };
        let number = key >> 3;
        let number = u32::try_from(number).unwrap_or_default();
        let value = match key & 7 {
            0 => match read_varint(data, &mut position) {
                Some(value) => Value::Varint(value),
                None => break,
            },
            2 => {
                let Some(length) = read_varint(data, &mut position) else {
                    break;
                };
                let Ok(length) = usize::try_from(length) else {
                    break;
                };
                if position + length > data.len() {
                    break;
                }
                let Some(bytes) = data.get(position..position + length) else {
                    break;
                };
                let value = Value::Bytes(bytes);
                position += length;
                value
            }
            1 => {
                position += 8;
                continue;
            }
            5 => {
                position += 4;
                continue;
            }
            _ => break,
        };
        fields.push((number, value));
    }
    fields
}

fn read_varint(data: &[u8], position: &mut usize) -> Option<u64> {
    let mut result = 0_u64;
    let mut shift = 0;
    loop {
        let byte = *data.get(*position)?;
        *position += 1;
        result |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(result);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
}

pub(crate) fn bytes<'a>(fields: &Fields<'a>, number: u32) -> Option<&'a [u8]> {
    fields.iter().find_map(|(field, value)| match value {
        Value::Bytes(data) if *field == number => Some(*data),
        Value::Varint(_) | Value::Bytes(_) => None,
    })
}

pub(crate) fn string<'a>(fields: &Fields<'a>, number: u32) -> Option<&'a str> {
    bytes(fields, number).and_then(|data| std::str::from_utf8(data).ok())
}

pub(crate) fn int(fields: &Fields<'_>, number: u32) -> Option<i64> {
    fields.iter().find_map(|(field, value)| match value {
        Value::Varint(data) if *field == number => Some(i64::try_from(*data).unwrap_or_default()),
        Value::Varint(_) | Value::Bytes(_) => None,
    })
}

pub(crate) fn message<'a>(fields: &Fields<'a>, number: u32) -> Option<Fields<'a>> {
    bytes(fields, number).map(parse)
}

pub(crate) fn messages<'a>(fields: &Fields<'a>, number: u32) -> Vec<Fields<'a>> {
    fields
        .iter()
        .filter_map(|(field, value)| match value {
            Value::Bytes(data) if *field == number => Some(parse(data)),
            Value::Varint(_) | Value::Bytes(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_varints_strings_and_nested_messages() {
        let data = [
            0x08, 0x96, 0x01, 0x12, 0x03, b'a', b'b', b'c', 0x1a, 0x02, 0x08, 0x07,
        ];
        let fields = parse(&data);
        assert_eq!(int(&fields, 1), Some(150));
        assert_eq!(string(&fields, 2), Some("abc"));
        let nested = message(&fields, 3).expect("nested");
        assert_eq!(int(&nested, 1), Some(7));
    }

    #[test]
    fn stops_at_truncated_input() {
        let fields = parse(&[0x08, 0x96, 0x01, 0x12, 0x05, b'a']);
        assert_eq!(int(&fields, 1), Some(150));
        assert_eq!(string(&fields, 2), None);
    }
}
