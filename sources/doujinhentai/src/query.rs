use ext_common::api::FilterChange;

const PATH_SEGMENT_SAFE: &[u8] = b"-._~!$&'()*+,;=:@";
const QUERY_SAFE: &[u8] = b"-._~*";

pub(crate) fn encode<S: AsRef<str>>(raw: S, safe: &[u8]) -> String {
    let raw = raw.as_ref();
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    for (index, &byte) in bytes.iter().enumerate() {
        if byte.is_ascii_alphanumeric() || safe.contains(&byte) {
            out.push(char::from(byte));
        } else if byte == b'%' && bytes.get(index + 1..).is_some_and(is_escape) {
            out.push('%');
        } else {
            out.push('%');
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02X}"));
        }
    }
    out
}

fn is_escape(rest: &[u8]) -> bool {
    matches!(rest, [hi, lo, ..] if hi.is_ascii_hexdigit() && lo.is_ascii_hexdigit())
}

pub(crate) fn path_segment(raw: &str) -> String {
    encode(raw.replace(' ', "%20"), PATH_SEGMENT_SAFE)
}

pub(crate) fn query_value(raw: &str) -> String {
    encode(raw, QUERY_SAFE)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterKind {
    Genre,
    WorkType,
    Sort,
    Letter,
}

impl FilterKind {
    fn position(self) -> i32 {
        match self {
            Self::Genre => 3,
            Self::WorkType => 5,
            Self::Sort => 7,
            Self::Letter => 17,
        }
    }
}

pub(crate) fn selected(filters: &[FilterChange], kind: FilterKind, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    filters
        .iter()
        .filter(|change| change.position == kind.position())
        .find_map(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .map(|state| state.min(len - 1))
}

pub(crate) fn entered(filters: &[FilterChange], position: i32) -> String {
    filters
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| change.text_state.clone())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

pub(crate) fn index_or<'a, T>(values: &'a [(T, &'a str)], state: Option<usize>) -> &'a str {
    state
        .and_then(|state| values.get(state))
        .map_or("", |(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_existing_escapes_and_encodes_spaces() {
        assert_eq!(path_segment("lista-de-doujin"), "lista-de-doujin");
        assert_eq!(path_segment("a b"), "a%20b");
        assert_eq!(query_value("love"), "love");
        assert_eq!(query_value("a&b=c"), "a%26b%3Dc");
        assert_eq!(query_value("id,name"), "id%2Cname");
        assert_eq!(query_value("100%"), "100%25");
        assert_eq!(query_value("50%20off"), "50%20off");
    }

    #[test]
    fn reads_the_first_matching_change() {
        let changes = vec![
            FilterChange {
                position: 10,
                text_state: Some("  milftoon ".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                select_state: Some(4),
                ..FilterChange::default()
            },
        ];
        assert_eq!(entered(&changes, 10), "milftoon");
        assert_eq!(selected(&changes, FilterKind::Genre, 10), Some(4));
        assert_eq!(selected(&changes, FilterKind::Sort, 10), None);
        assert_eq!(selected(&changes, FilterKind::Genre, 3), Some(2));
    }
}
