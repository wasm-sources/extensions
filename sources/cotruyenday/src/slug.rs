use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;

fn is_mark(ch: char) -> bool {
    matches!(
        get_general_category(ch),
        GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark
    )
}

#[must_use]
pub(crate) fn to_slug(text: &str) -> String {
    let stripped: String = text.nfd().filter(|ch| !is_mark(*ch)).collect();
    let replaced: String = stripped
        .chars()
        .map(|ch| match ch {
            'đ' => 'd',
            'Đ' => 'D',
            other => other,
        })
        .collect();
    let lowered = replaced.to_lowercase();
    let mut out = String::with_capacity(lowered.len());
    let mut separator = false;
    for ch in lowered.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if separator && !out.is_empty() {
                out.push('-');
            }
            separator = false;
            out.push(ch);
        } else {
            separator = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_vietnamese_diacritics() {
        assert_eq!(
            to_slug("Đại Quản Gia Là Ma Hoàng"),
            "dai-quan-gia-la-ma-hoang"
        );
        assert_eq!(to_slug("Truyện Có Màu"), "truyen-co-mau");
    }

    #[test]
    fn collapses_runs_into_single_dashes() {
        assert_eq!(to_slug("  Love & War!  "), "love-war");
        assert_eq!(to_slug("a__b"), "a-b");
        assert_eq!(to_slug("!!!"), "");
    }
}
