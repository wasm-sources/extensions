use ext_common::api::{Filter, FilterChange};

pub(crate) struct SelectList {
    pub name: &'static str,
    pub param: &'static str,
    pub values: &'static [(&'static str, &'static str)],
}

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
];

pub(crate) const ORDERS: &[(&str, &str)] = &[
    ("Chapter Terbaru", "modified"),
    ("Komik Terbaru", "date"),
    ("Peringkat", "meta_value_num"),
    ("Acak", "rand"),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Academy", "academy"),
    ("Action", "action"),
    ("Adaptation", "adaptation"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("apocalypse", "apocalypse"),
    ("Beasts", "beasts"),
    ("Blacksmith", "blacksmith"),
    ("Comedy", "comedy"),
    ("Comic", "comic"),
    ("Cooking", "cooking"),
    ("Crime", "crime"),
    ("Crossdressing", "crossdressing"),
    ("Dark Fantasy", "dark-fantasy"),
    ("Demons", "demons"),
    ("Doujinshi", "doujinshi"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Entertainment", "entertainment"),
    ("Fantasy", "fantasy"),
    ("Game", "game"),
    ("Gender Bender", "gender-bender"),
    ("Genderswap", "genderswap"),
    ("Genius", "genius"),
    ("Ghosts", "ghosts"),
    ("Gore", "gore"),
    ("Gyaru", "gyaru"),
    ("Harem", "harem"),
    ("Hentai", "hentai"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Knight", "knight"),
    ("Long Strip", "long-strip"),
    ("Magic", "magic"),
    ("Magical Girls", "magical-girls"),
    ("Manga", "manga"),
    ("Mangatoon", "mangatoon"),
    ("Manhwa", "manhwa"),
    ("Martial Art", "martial-art"),
    ("Martial Arts", "martial-arts"),
    ("Mature", "mature"),
    ("MC Rebirth", "mc-rebirth"),
    ("Mecha", "mecha"),
    ("Medical", "medical"),
    ("Military", "military"),
    ("Monster", "monster"),
    ("Monster girls", "monster-girls"),
    ("Monsters", "monsters"),
    ("Murim", "murim"),
    ("Music", "music"),
    ("Mystery", "mystery"),
    ("Office Workers", "office-workers"),
    ("One Shot", "one-shot"),
    ("Oneshot", "oneshot"),
    ("Police", "police"),
    ("Psychological", "psychological"),
    ("Regression", "regression"),
    ("Reincarnation", "reincarnation"),
    ("Revenge", "revenge"),
    ("Romance", "romance"),
    ("School", "school"),
    ("School life", "school-life"),
    ("Sci-fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Sexual Violence", "sexual-violence"),
    ("Shotacon", "shotacon"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shoujo(G)", "shoujog"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Slow Life", "slow-life"),
    ("Smut", "smut"),
    ("Sport", "sport"),
    ("Sports", "sports"),
    ("Strategy", "strategy"),
    ("Super Power", "super-power"),
    ("Supernatural", "supernatural"),
    ("Survival", "survival"),
    ("Sword Fight", "sword-fight"),
    ("Sword Master", "sword-master"),
    ("Swormanship", "swormanship"),
    ("System", "system"),
    ("Thriller", "thriller"),
    ("Tragedy", "tragedy"),
    ("Trauma", "trauma"),
    ("Vampire", "vampire"),
    ("Villainess", "villainess"),
    ("Violence", "violence"),
    ("Web Comic", "web-comic"),
    ("Webtoon", "webtoon"),
    ("Webtoons", "webtoons"),
    ("Xianxia", "xianxia"),
    ("Xuanhuan", "xuanhuan"),
    ("Yuri", "yuri"),
];

pub(crate) const STATUSES: &[(&str, &str)] =
    &[("Semua", ""), ("Ongoing", "ongoing"), ("Tamat", "end")];

pub(crate) const FILTERS: &[SelectList] = &[
    SelectList {
        name: "Tipe",
        param: "tipe",
        values: TYPES,
    },
    SelectList {
        name: "Order",
        param: "orderby",
        values: ORDERS,
    },
    SelectList {
        name: "Genre 1",
        param: "genre",
        values: GENRES,
    },
    SelectList {
        name: "Genre 2",
        param: "genre2",
        values: GENRES,
    },
    SelectList {
        name: "Status",
        param: "statusmanga",
        values: STATUSES,
    },
];

pub(crate) fn selected_indexes(changes: &[FilterChange]) -> [usize; FILTERS.len()] {
    let mut indexes = [0; FILTERS.len()];
    for change in changes {
        let Ok(position) = usize::try_from(change.position) else {
            continue;
        };
        if let (Some(slot), Some(state)) = (indexes.get_mut(position), change.select_state)
            && let Ok(value) = usize::try_from(state)
        {
            *slot = value;
        }
    }
    indexes
}

pub(crate) fn query_params(indexes: &[usize; FILTERS.len()]) -> Vec<(&'static str, &'static str)> {
    FILTERS
        .iter()
        .zip(indexes)
        .filter_map(|(filter, index)| {
            let value = filter
                .values
                .get(*index)
                .or_else(|| filter.values.first())?
                .1;
            (!value.is_empty()).then_some((filter.param, value))
        })
        .collect()
}

pub(crate) fn filter_list(indexes: &[usize; FILTERS.len()]) -> Vec<Filter> {
    FILTERS
        .iter()
        .zip(indexes)
        .map(|(filter, index)| Filter::Select {
            name: filter.name.to_owned(),
            values: filter
                .values
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: i32::try_from(*index).unwrap_or(0),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, index: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(index),
            ..FilterChange::default()
        }
    }

    #[test]
    fn defaults_keep_only_the_non_empty_order_param() {
        let indexes = selected_indexes(&[]);
        assert_eq!(query_params(&indexes), vec![("orderby", "modified")]);
    }

    #[test]
    fn selects_add_params_in_filter_order() {
        let indexes = selected_indexes(&[select(0, 3), select(1, 2), select(4, 2)]);
        assert_eq!(
            query_params(&indexes),
            vec![
                ("tipe", "manhwa"),
                ("orderby", "meta_value_num"),
                ("statusmanga", "end"),
            ]
        );
    }

    #[test]
    fn the_filter_list_mirrors_the_select_tables() {
        let list = filter_list(&[0, 0, 1, 0, 2]);
        assert_eq!(list.len(), 5);
        let Filter::Select { name, default, .. } = list.get(2).unwrap() else {
            panic!("expected a select filter");
        };
        assert_eq!(name, "Genre 1");
        assert_eq!(*default, 1);
    }
}
