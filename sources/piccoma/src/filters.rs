use ext_common::api::{Filter, FilterChange};

pub(crate) const RANKINGS: [(&str, &str); 32] = [
    ("(マンガ) 総合", "K/P/0"),
    ("(マンガ) ファンタジー", "K/P/2"),
    ("(マンガ) 恋愛", "K/P/1"),
    ("(マンガ) アクション", "K/P/5"),
    ("(マンガ) ドラマ", "K/P/3"),
    ("(マンガ) ホラー・ミステリー", "K/P/7"),
    ("(マンガ) 裏社会・アングラ", "K/P/9"),
    ("(マンガ) スポーツ", "K/P/6"),
    ("(マンガ) グルメ", "K/P/10"),
    ("(マンガ) 日常", "K/P/4"),
    ("(マンガ) 雑誌", "K/P/16"),
    ("(マンガ) TL", "K/P/13"),
    ("(マンガ) BL", "K/P/14"),
    ("(Smartoon) All", "S/P/0"),
    ("(Smartoon) ファンタジー", "S/P/2"),
    ("(Smartoon) 恋愛", "S/P/1"),
    ("(Smartoon) アクション", "S/P/5"),
    ("(Smartoon) ドラマ", "S/P/3"),
    ("(Smartoon) ホラー・ミステリー", "S/P/7"),
    ("(Smartoon) 裏社会・アングラ", "S/P/9"),
    ("(Smartoon) スポーツ", "S/P/6"),
    ("(Smartoon) グルメ", "S/P/10"),
    ("(Smartoon) 日常", "S/P/4"),
    ("(Smartoon) TL", "S/P/13"),
    ("(Smartoon) BL", "S/P/14"),
    ("(ノベル) 総合", "N/P/0"),
    ("(ノベル) ファンタジー", "N/P/2"),
    ("(ノベル) 恋愛", "N/P/1"),
    ("(ノベル) ドラマ", "N/P/3"),
    ("(ノベル) ホラー・ミステリー", "N/P/7"),
    ("(ノベル) TL", "N/P/13"),
    ("(ノベル) BL", "N/P/14"),
];

pub(crate) const RANKING_POSITION: i32 = 0;

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![Filter::Select {
        name: "ランキング".to_owned(),
        values: RANKINGS
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect(),
        default: 0,
    }]
}

#[must_use]
pub(crate) fn selected_ranking(changes: &[FilterChange]) -> &'static str {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == RANKING_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < RANKINGS.len())
        .unwrap_or(0);
    RANKINGS.get(state).map_or("K/P/0", |(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_is_the_ranking_select() {
        let filters = filters();
        assert!(matches!(
            filters.first(),
            Some(Filter::Select { name, values, default: 0 })
                if name == "ランキング" && values.len() == RANKINGS.len()
        ));
    }

    #[test]
    fn ranking_selections_map_to_their_paths() {
        assert_eq!(selected_ranking(&[]), "K/P/0");
        let change = |state| FilterChange {
            position: RANKING_POSITION,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(selected_ranking(&[change(1)]), "K/P/2");
        assert_eq!(selected_ranking(&[change(13)]), "S/P/0");
        assert_eq!(selected_ranking(&[change(25)]), "N/P/0");
        assert_eq!(selected_ranking(&[change(26)]), "N/P/2");
        assert_eq!(selected_ranking(&[change(99)]), "K/P/0");
    }
}
