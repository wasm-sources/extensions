const JST_OFFSET_MS: i64 = 9 * 3_600_000;

pub(crate) const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

pub(crate) fn jst_weekday(now_ms: i64) -> &'static str {
    let days = (now_ms + JST_OFFSET_MS).div_euclid(86_400_000);
    let index = usize::try_from((days + 3).rem_euclid(7)).unwrap_or_default();
    WEEKDAYS.get(index).copied().unwrap_or("mon")
}

pub(crate) const CATEGORIES: [(&str, &str); 23] = [
    ("月", "mon"),
    ("火", "tue"),
    ("水", "wed"),
    ("木", "thu"),
    ("金", "fri"),
    ("土", "sat"),
    ("日", "sun"),
    ("完結", "completed"),
    ("無料", "one-shot"),
    ("今日の急上昇", "2:ranking"),
    ("月間総合", "3:ranking"),
    ("完結", "17:tag"),
    ("ギャグ・コメディ", "32:tag"),
    ("バトル", "2:tag"),
    ("ゲーム", "35:tag"),
    ("ヒューマンドラマ", "41:tag"),
    ("異世界・ファンタジー", "44:tag"),
    ("ホビー", "38:tag"),
    ("デュエル・マスターズ", "170:tag"),
    ("アニメ化", "20:tag"),
    ("スポーツ", "47:tag"),
    ("ベイブレード", "125:tag"),
    ("ポケモン", "140:tag"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monday_in_tokyo_is_mon() {
        assert_eq!(jst_weekday(1_796_606_079_284), "mon");
        assert_eq!(jst_weekday(1_796_606_079_284 + 86_400_000), "tue");
    }

    #[test]
    fn categories_cover_every_weekday_and_tag() {
        assert_eq!(CATEGORIES.len(), 23);
        assert_eq!(CATEGORIES[0].1, "mon");
        assert_eq!(CATEGORIES[22].1, "140:tag");
    }
}
