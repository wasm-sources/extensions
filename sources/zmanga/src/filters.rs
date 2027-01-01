use ext_common::api::{Filter, FilterChange, TriState};

use crate::sites::Site;

pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) const ORDER_BY: [(&str, &str); 7] = [
    ("<select>", ""),
    ("A-Z", "title"),
    ("Z-A", "titlereverse"),
    ("Latest Update", "update"),
    ("Latest Added", "latest"),
    ("Popular", "popular"),
    ("Rating", "rating"),
];

pub(crate) const PROJECT_OPTIONS: [(&str, &str); 2] = [
    ("Show all manga", ""),
    ("Show only project manga", "project-filter-on"),
];

pub(crate) const RANKER_GENRES: [(&str, &str); 74] = [
    ("All", ""),
    ("Action", "action"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Advneture", "advneture"),
    ("Comedy", "comedy"),
    ("Comic", "comic"),
    ("Comics", "comics"),
    ("Cooking", "cooking"),
    ("Croosover", "croosover"),
    ("Dojin", "dojin"),
    ("Doujinshi", "doujinshi"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Gender Bender", "gender-bender"),
    ("Genderswap", "genderswap"),
    ("Harem", "harem"),
    ("Hentai", "hentai"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Ligth Novel", "ligth-novel"),
    ("Lolicon", "lolicon"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Manhwa Hentai", "manhwa-hentai"),
    ("Martial Arts", "martial-arts"),
    ("Mature", "mature"),
    ("Mecha", "mecha"),
    ("Mitsuru Inoue", "mitsuru-inoue"),
    ("Murim", "murim"),
    ("Music", "music"),
    ("Mystery", "mystery"),
    ("One Shot", "one-shot"),
    ("Philosophical", "philosophical"),
    ("Psychological", "psychological"),
    ("Reincarnation", "reincarnation"),
    ("Revenge", "revenge"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Sci-fi", "sci-fi"),
    ("Second Life", "second-life"),
    ("Seinen", "seinen"),
    ("Shotacon", "shotacon"),
    ("Shouji", "shouji"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Smut", "smut"),
    ("Sport", "sport"),
    ("Sports", "sports"),
    ("Superhero", "superhero"),
    ("Supernatural", "supernatural"),
    ("Survival", "survival"),
    ("Thriller", "thriller"),
    ("Tragedy", "tragedy"),
    ("Trap", "trap"),
    ("Webtoon", "webtoon"),
    ("Webtoons", "webtoons"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
    ("Zombie", "zombie"),
    ("การ์ตูนที่จบแล้ว", "การ์ตูนที่จบแล้ว"),
    ("ชัวิตในโรงเรียน", "ชัวิตในโรงเรียน"),
    ("ชีวิตประจำวัน", "ชีวิตประจำวัน"),
    ("ตลก", "ตลก"),
    ("เหนือธรรมชาติ", "เหนือธรรมชาติ"),
    ("แฟนตาซี", "แฟนตาซี"),
    ("โรแมนติก", "โรแมนติก"),
];

#[derive(Default)]
pub(crate) struct SearchState {
    pub author: String,
    pub year: String,
    pub status: String,
    pub series_type: String,
    pub order: String,
    pub genre_indices: Vec<usize>,
    pub project_only: bool,
}

#[must_use]
pub(crate) fn build_standard_filters(
    config: &Site,
    genres: Option<&[(String, String)]>,
    append_hint: bool,
) -> Vec<Filter> {
    let genre_filters = genres
        .unwrap_or(&[])
        .iter()
        .map(|(_, name)| Filter::CheckBox {
            name: name.clone(),
            default: false,
        })
        .collect();
    let mut filters = vec![
        Filter::Header {
            name: "You can combine filter.".to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Text {
            name: "Author".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Year".to_owned(),
            default: String::new(),
        },
        Filter::TriState {
            name: "Completed".to_owned(),
            default: TriState::Ignore,
        },
        Filter::Select {
            name: "Type".to_owned(),
            values: config
                .type_filter_values
                .iter()
                .map(|(label, _)| label.clone())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Order By".to_owned(),
            values: ORDER_BY
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "Genres".to_owned(),
            filters: genre_filters,
        },
    ];
    if config.has_project_page {
        filters.extend([
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "NOTE: cant be used with other filter!".to_owned(),
            },
            Filter::Header {
                name: format!("{} Project List page", config.name),
            },
            Filter::Select {
                name: "Filter Project".to_owned(),
                values: PROJECT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ]);
    }
    if append_hint {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    filters
}

#[must_use]
pub(crate) fn build_ranker_filters() -> Vec<Filter> {
    vec![Filter::Select {
        name: "Genre".to_owned(),
        values: RANKER_GENRES
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }]
}

#[must_use]
pub(crate) fn parse_standard_changes(config: &Site, changes: &[FilterChange]) -> SearchState {
    let mut state = SearchState::default();
    let mut selected_genres = Vec::new();
    for change in changes {
        match change.position {
            2 => {
                if let Some(text) = &change.text_state {
                    state.author.clone_from(text);
                }
            }
            3 => {
                if let Some(text) = &change.text_state {
                    state.year.clone_from(text);
                }
            }
            4 => {
                state.status = match change.tri_state {
                    Some(TriState::Include) => "completed".to_owned(),
                    Some(TriState::Exclude) => "ongoing".to_owned(),
                    _ => String::new(),
                };
            }
            5 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                    && let Some((_, val)) = config.type_filter_values.get(idx)
                {
                    state.series_type.clone_from(val);
                }
            }
            6 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                    && let Some((_, val)) = ORDER_BY.get(idx)
                {
                    (*val).clone_into(&mut state.order);
                }
            }
            7 => {
                if let Some(inner) = change.group_change.as_deref()
                    && let Some(checked) = inner.check_box_state
                    && let Ok(pos) = usize::try_from(inner.position)
                {
                    if checked {
                        if !selected_genres.contains(&pos) {
                            selected_genres.push(pos);
                        }
                    } else {
                        selected_genres.retain(|entry| *entry != pos);
                    }
                }
            }
            11 if config.has_project_page => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                    && let Some((_, val)) = PROJECT_OPTIONS.get(idx)
                {
                    state.project_only = *val == "project-filter-on";
                }
            }
            _ => {}
        }
    }
    selected_genres.sort_unstable();
    state.genre_indices = selected_genres;
    state
}

#[must_use]
pub(crate) fn parse_ranker_genre(changes: &[FilterChange]) -> Option<&'static str> {
    changes
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|idx| usize::try_from(idx).ok())
        .and_then(|idx| RANKER_GENRES.get(idx))
        .map(|(_, slug)| *slug)
        .filter(|slug| !slug.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites;

    #[test]
    fn parses_standard_filter_changes() {
        let maid = sites::site("maidmanga").unwrap();
        let changes = vec![
            FilterChange {
                position: 2,
                text_state: Some("Osamu".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 4,
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            },
            FilterChange {
                position: 5,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 6,
                select_state: Some(5),
                ..FilterChange::default()
            },
            FilterChange {
                position: 11,
                select_state: Some(1),
                ..FilterChange::default()
            },
        ];
        let parsed = parse_standard_changes(&maid, &changes);
        assert_eq!(parsed.author, "Osamu");
        assert_eq!(parsed.status, "completed");
        assert_eq!(parsed.series_type, "Manga");
        assert_eq!(parsed.order, "popular");
        assert!(parsed.project_only);
    }

    #[test]
    fn parses_ranker_genre_slug() {
        let changes = vec![FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(parse_ranker_genre(&changes), Some("action"));
    }
}
