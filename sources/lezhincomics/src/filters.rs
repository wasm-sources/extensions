use ext_common::api::{Filter, FilterChange};

pub(crate) const PREF_SHOW_LOCKED: &str = "show_locked";

pub(crate) const LIST_OPTIONS: [(&str, Option<&str>); 9] = [
    ("デイリーランキング", Some("daily")),
    ("月間ランキング", Some("monthly")),
    ("月曜連載", None),
    ("火曜連載", None),
    ("水曜連載", None),
    ("木曜連載", None),
    ("金曜連載", None),
    ("土曜連載", None),
    ("日曜連載", None),
];

pub(crate) const WEEK_DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

pub(crate) const SEARCH_TYPES: [(&str, &str); 5] = [
    ("すべて", "all"),
    ("作品名", "comic"),
    ("作家名", "author"),
    ("出版社", "publisher"),
    ("タグ", "tag"),
];

pub(crate) const FILTER_HINT: &str = "「リセット」をタップしてフィルターを読み込む";

pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "一覧".to_owned(),
            values: LIST_OPTIONS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "検索対象".to_owned(),
            values: SEARCH_TYPES
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ListChoice {
    Ranking(&'static str),
    WeekDay(&'static str),
}

pub(crate) fn list_choice(changes: &[FilterChange]) -> ListChoice {
    let index = changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < LIST_OPTIONS.len())
        .unwrap_or(0);
    match index {
        0 => ListChoice::Ranking("daily"),
        1 => ListChoice::Ranking("monthly"),
        other => ListChoice::WeekDay(WEEK_DAYS.get(other - 2).copied().unwrap_or("mon")),
    }
}

pub(crate) fn search_type(changes: &[FilterChange], position: i32) -> String {
    let index = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < SEARCH_TYPES.len())
        .unwrap_or(0);
    SEARCH_TYPES
        .get(index)
        .map_or("all", |(_, value)| *value)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn maps_list_options_to_rankings_and_weekdays() {
        assert_eq!(list_choice(&[]), ListChoice::Ranking("daily"));
        assert_eq!(list_choice(&[select(0, 1)]), ListChoice::Ranking("monthly"));
        assert_eq!(list_choice(&[select(0, 2)]), ListChoice::WeekDay("mon"));
        assert_eq!(list_choice(&[select(0, 8)]), ListChoice::WeekDay("sun"));
    }

    #[test]
    fn reads_the_search_type() {
        assert_eq!(search_type(&[], 1), "all");
        assert_eq!(search_type(&[select(1, 3)], 1), "publisher");
        assert_eq!(search_type(&[select(1, 99)], 1), "all");
    }
}
