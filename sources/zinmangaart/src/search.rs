use ext_common::api::{Filter, FilterChange, SourceError};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use url::Url;

pub(crate) type Genres = Vec<(String, String)>;

const SORTS: [(&str, &str); 7] = [
    ("Relevance", ""),
    ("Latest", "latest"),
    ("A-Z", "alphabet"),
    ("Rating", "rating"),
    ("Trending", "trending"),
    ("Most Views", "views"),
    ("New", "new-manga"),
];
const STATUSES: [(&str, &str); 4] = [
    ("OnGoing", "ongoing"),
    ("Completed", "completed"),
    ("New", "new"),
    ("Drop", "drop"),
];
const GENRE_OPERATORS: [&str; 2] = [
    "OR (having one of selected genres)",
    "AND (having all selected genres)",
];
const ADULT: [&str; 3] = ["All", "None adult content", "Only adult content"];
const TEXT_FIELDS: [&str; 3] = ["Author", "Artist", "Year of Released"];

const QUERY_COMPONENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'!')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'\'')
    .add(b'(')
    .add(b')')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}')
    .add(b'~');

const MOST_VIEWS: usize = 5;
pub(crate) const POPULAR: &str = SORTS[MOST_VIEWS].1;
pub(crate) const LATEST: &str = SORTS[1].1;

fn select<'a>(name: &str, values: impl IntoIterator<Item = &'a str>, default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values.into_iter().map(str::to_owned).collect(),
        default,
    }
}

fn group<'a>(name: &str, values: impl IntoIterator<Item = &'a str>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: values
            .into_iter()
            .map(|name| Filter::CheckBox {
                name: name.to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn separator() -> Filter {
    Filter::Separator {
        name: String::new(),
    }
}

pub(crate) fn filters(genres: Option<&Genres>) -> Vec<Filter> {
    let mut filters = vec![select("Sort by", SORTS.map(|(label, _)| label), 5)];
    if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
        filters.extend([
            separator(),
            group("Genres", genres.iter().map(|(name, _)| name.as_str())),
            select("Genre matching", GENRE_OPERATORS, 0),
            separator(),
        ]);
    }
    filters.extend(TEXT_FIELDS.map(|name| Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }));
    filters.push(select("Adult content", ADULT, 0));
    filters.push(group("Status", STATUSES.map(|(label, _)| label)));
    if genres.is_none() {
        filters.push(separator());
        filters.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
    }
    filters
}

pub(crate) struct Search<'a> {
    pub order: &'a str,
    genres: Vec<&'a str>,
    operator: &'a str,
    author: &'a str,
    artist: &'a str,
    release: &'a str,
    adult: &'a str,
    statuses: Vec<&'a str>,
}

impl<'a> Search<'a> {
    pub(crate) fn sorted(order: &'a str) -> Self {
        Self {
            order,
            genres: Vec::new(),
            operator: "",
            author: "",
            artist: "",
            release: "",
            adult: "",
            statuses: Vec::new(),
        }
    }

    pub(crate) fn from_changes(
        changes: &'a [FilterChange],
        genres: Option<&'a Genres>,
    ) -> Result<Self, SourceError> {
        let change = |position| {
            changes
                .iter()
                .rev()
                .find(|change| change.position == position)
        };
        let state = |position| change(position).and_then(|change| change.select_state);
        let text = |position| {
            change(position)
                .and_then(|change| change.text_state.as_deref())
                .unwrap_or_default()
        };
        let sort = state(0)
            .map_or(Some(MOST_VIEWS), |sort| usize::try_from(sort).ok())
            .and_then(|sort| SORTS.get(sort))
            .ok_or_else(|| SourceError::Other("invalid sort filter".to_owned()))?;
        let genres = genres.filter(|genres| !genres.is_empty());
        let offset = if genres.is_some() { 4 } else { 0 };
        Ok(Self {
            order: sort.1,
            genres: genres.map_or_else(Vec::new, |genres| {
                selected(changes, 2, genres.iter().map(|(_, slug)| slug.as_str()))
            }),
            operator: if genres.is_some() && state(3) == Some(1) {
                "1"
            } else {
                ""
            },
            author: text(1 + offset),
            artist: text(2 + offset),
            release: text(3 + offset),
            adult: match state(4 + offset) {
                Some(1) => "0",
                Some(2) => "1",
                _ => "",
            },
            statuses: selected(changes, 5 + offset, STATUSES.map(|(_, value)| value)),
        })
    }

    pub(crate) fn url(&self, mut url: Url, page: i32, query: &str) -> Result<Url, SourceError> {
        if page > 1 {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid search path".to_owned()))?
                .pop_if_empty()
                .push("page")
                .push(&page.to_string());
        }
        let pairs = [("s", query), ("post_type", "wp-manga")]
            .into_iter()
            .chain(self.genres.iter().map(|genre| ("genre[]", *genre)))
            .chain([
                ("op", self.operator),
                ("author", self.author),
                ("artist", self.artist),
                ("release", self.release),
                ("adult", self.adult),
            ])
            .chain(self.statuses.iter().map(|status| ("status[]", *status)))
            .chain([("orderby", self.order)]);
        let query = pairs
            .map(|(key, value)| {
                format!(
                    "{}={}",
                    utf8_percent_encode(key, QUERY_COMPONENT),
                    utf8_percent_encode(value, QUERY_COMPONENT)
                )
            })
            .collect::<Vec<_>>()
            .join("&");
        url.set_query(Some(&query));
        Ok(url)
    }
}

fn selected<'a>(
    changes: &[FilterChange],
    group_pos: i32,
    values: impl IntoIterator<Item = &'a str>,
) -> Vec<&'a str> {
    let values: Vec<&'a str> = values.into_iter().collect();
    let mut states = vec![false; values.len()];
    for change in changes.iter().filter(|change| change.position == group_pos) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(val) = inner.check_box_state
            && let Ok(pos) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(pos)
        {
            *slot = val;
        }
    }
    values
        .into_iter()
        .zip(states)
        .filter_map(|(value, checked)| checked.then_some(value))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_uses_okhttp_encoding_and_the_site_search_path() {
        let url = Search::sorted(POPULAR)
            .url(Url::parse("https://example.org/home").unwrap(), 2, "a b+£")
            .unwrap();
        assert_eq!(
            url.as_str(),
            "https://example.org/home/page/2?s=a%20b%2B%C2%A3&post_type=wp-manga&op=&author=&artist=&release=&adult=&orderby=views"
        );
    }

    #[test]
    fn group_changes_collect_multiple_selected_items() {
        let genres = vec![
            ("Action".to_owned(), "action".to_owned()),
            ("Fantasy".to_owned(), "fantasy".to_owned()),
        ];
        let changes = vec![
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 9,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        let search = Search::from_changes(&changes, Some(&genres)).unwrap();
        let url = search
            .url(Url::parse("https://example.org/").unwrap(), 1, "")
            .unwrap();
        assert_eq!(
            url.as_str(),
            "https://example.org/?s=&post_type=wp-manga&genre%5B%5D=action&genre%5B%5D=fantasy&op=&author=&artist=&release=&adult=&status%5B%5D=completed&orderby=views"
        );
    }
}
