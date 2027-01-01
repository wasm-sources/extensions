#[derive(Clone, Copy)]
pub(crate) enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

pub(crate) struct Message<'a> {
    fields: Vec<(u32, Field<'a>)>,
}

impl<'a> Message<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Option<Self> {
        let mut fields = Vec::new();
        let mut position = 0;
        while position < bytes.len() {
            let tag = read_varint(bytes, &mut position)?;
            let number = u32::try_from(tag >> 3).ok()?;
            match tag & 7 {
                0 => {
                    let value = read_varint(bytes, &mut position)?;
                    fields.push((number, Field::Varint(value)));
                }
                1 => {
                    position = position.checked_add(8)?;
                }
                2 => {
                    let length = usize::try_from(read_varint(bytes, &mut position)?).ok()?;
                    let end = position.checked_add(length)?;
                    fields.push((number, Field::Bytes(bytes.get(position..end)?)));
                    position = end;
                }
                5 => {
                    position = position.checked_add(4)?;
                }
                _ => return None,
            }
            if position > bytes.len() {
                return None;
            }
        }
        Some(Self { fields })
    }

    pub(crate) fn bytes(&self, number: u32) -> impl Iterator<Item = &'a [u8]> + '_ {
        self.fields.iter().filter_map(move |(field, value)| {
            (*field == number).then_some(match value {
                Field::Bytes(bytes) => Some(*bytes),
                Field::Varint(_) => None,
            })?
        })
    }

    pub(crate) fn message(&self, number: u32) -> Option<Self> {
        let bytes = self.bytes(number).last()?;
        Self::parse(bytes)
    }

    pub(crate) fn messages(&self, number: u32) -> Vec<Self> {
        self.bytes(number).filter_map(Self::parse).collect()
    }

    pub(crate) fn varint(&self, number: u32) -> Option<u64> {
        self.fields.iter().rev().find_map(|(field, value)| {
            (*field == number).then_some(match value {
                Field::Varint(value) => Some(*value),
                Field::Bytes(_) => None,
            })?
        })
    }

    pub(crate) fn text(&self, number: u32) -> Option<String> {
        self.bytes(number)
            .last()
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
    }
}

fn read_varint(bytes: &[u8], position: &mut usize) -> Option<u64> {
    let mut value = 0_u64;
    let mut shift = 0;
    loop {
        let byte = *bytes.get(*position)?;
        *position += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Message;

    fn varint(mut value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = u8::try_from(value & 0x7f).unwrap_or_default();
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    fn length_delimited(number: u32, body: &[u8]) -> Vec<u8> {
        let mut out = varint(u64::from(number) << 3 | 2);
        out.extend(varint(u64::try_from(body.len()).unwrap()));
        out.extend(body);
        out
    }

    fn field_varint(number: u32, value: u64) -> Vec<u8> {
        let mut out = varint(u64::from(number) << 3);
        out.extend(varint(value));
        out
    }

    #[test]
    fn reads_nested_messages_and_ints() {
        let mut inner = field_varint(1, 42);
        inner.extend(length_delimited(2, b"One Piece"));
        let outer = length_delimited(8, &inner);
        let message = Message::parse(&outer).unwrap();
        let inner = message.message(8).unwrap();
        assert_eq!(inner.varint(1), Some(42));
        assert_eq!(inner.text(2).as_deref(), Some("One Piece"));
        assert_eq!(message.varint(8), None);
    }

    #[test]
    fn repeated_fields_keep_order_and_last_wins_for_singular() {
        let mut body = Vec::new();
        body.extend(field_varint(1, 1));
        body.extend(field_varint(1, 2));
        body.extend(length_delimited(2, b"a"));
        body.extend(length_delimited(2, b"b"));
        let message = Message::parse(&body).unwrap();
        assert!(message.bytes(1).next().is_none());
        assert_eq!(message.varint(1), Some(2));
        assert_eq!(message.text(2).as_deref(), Some("b"));
    }

    #[test]
    fn truncated_input_is_an_error() {
        assert!(Message::parse(&[0x0a, 0x05, b'a']).is_none());
        assert!(Message::parse(&[0x08]).is_none());
    }
}
