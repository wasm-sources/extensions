use ext_common::api::Filter;

pub(crate) const LIST_FILTER_POSITION: i32 = 1;
pub(crate) const SORT_FILTER_POSITION: i32 = 2;
pub(crate) const TAG_FILTER_POSITION: i32 = 5;

pub(crate) const LISTS: [(&str, &str); 9] = [
    ("New", "new-manga-hentai"),
    ("Top", "top-hentai"),
    ("Manhwa", "category/manhwa"),
    ("Manga", "category/manga"),
    ("Doujinshi", "category/doujinshi"),
    ("Porn Comics", "category/porn-comics"),
    ("English manhwa", "manhwa-english"),
    ("Raw manhwa", "manhwa-raw"),
    ("Completed", "completed-manhwa-hentai"),
];

pub(crate) const SORTS: [(&str, Option<&str>); 4] = [
    ("Default", None),
    ("New", Some("new")),
    ("Popular", Some("popular")),
    ("Rating", Some("rating")),
];

pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Ignored with a text search".to_owned(),
        },
        Filter::Select {
            name: "List".to_owned(),
            values: LISTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 1,
        },
        Filter::Select {
            name: "Sort (categories and tags)".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "A tag replaces the list, e.g. big-breasts".to_owned(),
        },
        Filter::Text {
            name: "Tag".to_owned(),
            default: String::new(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_list_is_top() {
        assert_eq!(LISTS[1].0, "Top");
        assert_eq!(LISTS[1].1, "top-hentai");
        assert_eq!(SORTS[0].1, None);
    }
}
