use ext_common::api::{Filter, FilterChange, SourceError};

use crate::i18n::Intl;

pub(crate) const SORT_FILTER_POSITION: i32 = 0;
pub(crate) const CATEGORY_FILTER_POSITION: i32 = 3;

pub(crate) const SORTS: [(&str, &str); 4] = [
    ("filter.sort.option.last-update", ""),
    ("filter.sort.option.popularity", "hot"),
    ("filter.sort.option.most-comments", "comment"),
    ("filter.sort.option.latest-comments", "recent"),
];

pub(crate) const CATEGORIES: [(&str, &str); 64] = [
    (
        "filter.category.option.theme.xiuren-featured",
        "photo-album/1",
    ),
    ("filter.category.option.theme.large-scale", "photo-album/2"),
    ("filter.category.option.theme.sex", "photo-album/3"),
    ("filter.category.option.theme.exposure", "photo-album/4"),
    ("filter.category.option.theme.cosplay", "photo-album/5"),
    ("filter.category.option.theme.sex-toy", "photo-album/6"),
    ("filter.category.option.theme.bondage", "photo-album/7"),
    ("filter.category.option.theme.shaved-pussy", "photo-album/8"),
    ("filter.category.option.theme.lesbian", "photo-album/9"),
    (
        "filter.category.option.theme.with-original-photos",
        "photo-album/10",
    ),
    ("filter.category.option.theme.with-video", "photo-album/11"),
    ("filter.category.option.theme.amateur", "amateurs"),
    (
        "filter.category.option.taiwan-studios-jvid",
        "photo-series/637b2029d2347",
    ),
    (
        "filter.category.option.taiwan-studios-fantasy-factory",
        "photo-series/5f889afb37619",
    ),
    (
        "filter.category.option.taiwan-studios-tpimage",
        "photo-series/5f7a0a80d3d66",
    ),
    (
        "filter.category.option.chinese-studios-pans",
        "photo-series/6310ce9b90056",
    ),
    (
        "filter.category.option.chinese-studios-wind-sings",
        "photo-series/6666a7ac3ba9c",
    ),
    (
        "filter.category.option.chinese-studios-xing-se",
        "photo-series/64f44d99ce673",
    ),
    (
        "filter.category.option.chinese-studios-huang-fu",
        "photo-series/665f8bafab4bc",
    ),
    (
        "filter.category.option.chinese-studios-other-studios",
        "photo-series/665f7d787d681",
    ),
    (
        "filter.category.option.chinese-studios-metcn",
        "photo-series/5f1dcdeaee582",
    ),
    (
        "filter.category.option.chinese-studios-litu",
        "photo-series/5f1d784995865",
    ),
    (
        "filter.category.option.chinese-studios-midnight-project",
        "photo-series/638e5a60b1770",
    ),
    (
        "filter.category.option.chinese-studios-pandora",
        "photo-series/5f23c44cd66bd",
    ),
    (
        "filter.category.option.chinese-studios-missleg",
        "photo-series/5f2089564c6c2",
    ),
    (
        "filter.category.option.chinese-studios-iss",
        "photo-series/646c69b675f3d",
    ),
    (
        "filter.category.option.chinese-studios-aiss",
        "photo-series/5f15f389e993e",
    ),
    (
        "filter.category.option.chinese-studios-au",
        "photo-series/5f60b98248a81",
    ),
    (
        "filter.category.option.chinese-studios-beijing-angel",
        "photo-series/622c7f95220a4",
    ),
    (
        "filter.category.option.chinese-studios-wuji-works",
        "photo-series/619a92aa1fa7a",
    ),
    (
        "filter.category.option.chinese-studios-pomelo",
        "photo-series/676c3e9b90749",
    ),
    (
        "filter.category.option.chinese-studios-sk-silk",
        "photo-series/5f382ba894af4",
    ),
    (
        "filter.category.option.chinese-studios-ddy",
        "photo-series/5f15f727df393",
    ),
    (
        "filter.category.option.chinese-studios-dongguan-vgirls",
        "photo-series/5f22ea422221c",
    ),
    (
        "filter.category.option.chinese-studios-youmei",
        "photo-series/61b997728043b",
    ),
    (
        "filter.category.option.others-ai-photos",
        "photo-series/6443d480eb757",
    ),
    (
        "filter.category.option.korean-studios-makemodel",
        "photo-series/665f81885f103",
    ),
    (
        "filter.category.option.korean-studios-pure-media",
        "photo-series/6224e755e21f4",
    ),
    (
        "filter.category.option.korean-studios-espacia-korea",
        "photo-series/665a2385a2367",
    ),
    (
        "filter.category.option.korean-studios-loozy",
        "photo-series/62888afad416b",
    ),
    (
        "filter.category.option.japanese-studios-graphis",
        "photo-series/6450b47c9db0b",
    ),
    (
        "filter.category.option.japanese-studios-weekly-post-digital-photo",
        "photo-series/66e68b9c96ab0",
    ),
    (
        "filter.category.option.japanese-studios-morning-sexy",
        "photo-series/670d7142b3d88",
    ),
    (
        "filter.category.option.japanese-studios-prestige",
        "photo-series/670791f5f2f0f",
    ),
    (
        "filter.category.option.japanese-studios-x-city",
        "photo-series/66fb8cca706ae",
    ),
    (
        "filter.category.option.japanese-studios-friday",
        "photo-series/66659e2d94489",
    ),
    (
        "filter.category.option.japanese-studios-super-pose-book",
        "photo-series/62a0a15911f16",
    ),
    (
        "filter.category.option.japanese-studios-urabon",
        "photo-series/6692ea004cc75",
    ),
    (
        "filter.category.option.japanese-studios-escape",
        "photo-series/66603af933ec9",
    ),
    (
        "filter.category.option.japanese-studios-flash",
        "photo-series/672a2029d6a32",
    ),
    (
        "filter.category.option.other-photos-chinese-nude",
        "photo-series/64be21c972ca4",
    ),
    (
        "filter.category.option.other-photos-korean-nude",
        "photo-series/64be22b4a0fa0",
    ),
    (
        "filter.category.option.other-photos-taiwan-nude",
        "photo-series/64be21ef4cc51",
    ),
    (
        "filter.category.option.other-photos-other-regions",
        "photo-series/64be239ce73d4",
    ),
    (
        "filter.category.option.xiuren-all",
        "photo-series/6660093348354",
    ),
    (
        "filter.category.option.xiuren-leaked",
        "photo-series/66600a3a227ee",
    ),
    (
        "filter.category.option.xiuren-huayang",
        "photo-series/5fc4ce40386af",
    ),
    (
        "filter.category.option.xiuren-mygirl",
        "photo-series/5f1495dbda4de",
    ),
    (
        "filter.category.option.xiuren-imiss",
        "photo-series/5f71afc92d8ab",
    ),
    (
        "filter.category.option.xiuren-miitao",
        "photo-series/5f1dd5a7ebe9a",
    ),
    (
        "filter.category.option.xiuren-feilin",
        "photo-series/5f14a3105d3e8",
    ),
    (
        "filter.category.option.xiuren-youwu",
        "photo-series/60673bec9dd11",
    ),
    (
        "filter.category.option.xiuren-wings",
        "photo-series/63d435352808c",
    ),
    (
        "filter.category.option.xiuren-ruisg",
        "photo-series/61263de287e2f",
    ),
];

pub(crate) fn build_filters(intl: &Intl) -> Vec<Filter> {
    vec![
        Filter::Select {
            name: intl.get("filter.sort.title"),
            values: SORTS.iter().map(|(key, _)| intl.get(key)).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: intl.get("filter.header.ignored-when-search"),
        },
        Filter::Select {
            name: intl.get("filter.category.title"),
            values: CATEGORIES.iter().map(|(key, _)| intl.get(key)).collect(),
            default: 0,
        },
    ]
}

fn select_value(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> Result<String, SourceError> {
    let state = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    usize::try_from(state)
        .ok()
        .and_then(|index| options.get(index))
        .map(|(_, value)| (*value).to_owned())
        .ok_or_else(|| SourceError::Other(format!("invalid filter selection {state}")))
}

pub(crate) fn sort_of(changes: &[FilterChange]) -> Result<String, SourceError> {
    select_value(changes, SORT_FILTER_POSITION, &SORTS)
}

pub(crate) fn category_of(changes: &[FilterChange]) -> Result<String, SourceError> {
    select_value(changes, CATEGORY_FILTER_POSITION, &CATEGORIES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_category_default_is_the_first_photo_album() {
        assert_eq!(category_of(&[]), Ok("photo-album/1".to_owned()));
    }

    #[test]
    fn a_sort_state_maps_to_its_url_part() {
        let change = FilterChange {
            position: SORT_FILTER_POSITION,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(sort_of(&[change]), Ok("comment".to_owned()));
    }

    #[test]
    fn the_english_filters_list_every_category() {
        let filters = build_filters(&Intl::new("en"));
        let Filter::Select { values, .. } = filters.get(3).unwrap() else {
            panic!("category filter missing");
        };
        assert_eq!(values.len(), 64);
        assert_eq!(*values.first().unwrap(), "Theme: Xiuren Featured");
    }
}
