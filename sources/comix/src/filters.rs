use std::collections::HashSet;

use ext_common::api::{Filter, FilterChange, SortSelection, SourceError, TriState};

const OLDEST_YEAR: i32 = 1928;

pub(crate) const CONTENT_RATING_OPTIONS: &[(&str, &str)] = &[
    ("Show all", ""),
    ("Safe only", "safe"),
    ("Up to Suggestive", "suggestive"),
    ("Up to Erotica", "erotica"),
    ("Up to Pornographic", "pornographic"),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Action", "6"),
    ("Adult", "87264"),
    ("Adventure", "7"),
    ("Boys Love", "8"),
    ("Comedy", "9"),
    ("Crime", "10"),
    ("Drama", "11"),
    ("Ecchi", "87265"),
    ("Fantasy", "12"),
    ("Girls Love", "13"),
    ("Harem", "40"),
    ("Hentai", "87266"),
    ("Historical", "14"),
    ("Horror", "15"),
    ("Isekai", "16"),
    ("Magical Girls", "17"),
    ("Mature", "87267"),
    ("Mecha", "18"),
    ("Medical", "19"),
    ("Mystery", "20"),
    ("Philosophical", "21"),
    ("Psychological", "22"),
    ("Romance", "23"),
    ("Sci-Fi", "24"),
    ("Slice of Life", "25"),
    ("Smut", "87268"),
    ("Sports", "26"),
    ("Superhero", "27"),
    ("Thriller", "28"),
    ("Tragedy", "29"),
    ("Wuxia", "30"),
];

const FORMATS: &[(&str, &str)] = &[
    ("4-Koma", "93164"),
    ("Adaptation", "93167"),
    ("Anthology", "93165"),
    ("Award Winning", "93166"),
    ("Doujinshi", "93168"),
    ("Full Color", "93172"),
    ("Long Strip", "93170"),
    ("Oneshot", "93169"),
    ("Web Comic", "93171"),
];

const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Josei", "3"),
    ("Seinen", "4"),
    ("Shoujo", "1"),
    ("Shounen", "2"),
];

const TYPES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Other", "other"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Releasing", "releasing"),
    ("Finished", "finished"),
    ("On Hiatus", "on_hiatus"),
    ("Discontinued", "discontinued"),
    ("Not Yet Released", "not_yet_released"),
];

const MATCH_MODES: &[(&str, &str)] = &[("All (AND)", "and"), ("Any (OR)", "or")];

const SORTABLES: &[(&str, &str)] = &[
    ("Relevance", "relevance"),
    ("Latest update", "chapter_updated_at"),
    ("Recently added", "created_at"),
    ("Title", "title"),
    ("Year", "year"),
    ("Highest rated", "score"),
    ("Most viewed · 7 days", "views_7d"),
    ("Most viewed · 30 days", "views_30d"),
    ("Most viewed · 90 days", "views_90d"),
    ("Most viewed · all time", "views_total"),
    ("Most followed", "follows_total"),
];

fn years_options(current_year: i32, for_from: bool) -> Vec<(String, String)> {
    let newest = current_year + 1;
    let mut years: Vec<(String, String)> = (OLDEST_YEAR..=newest)
        .rev()
        .map(|y| (y.to_string(), y.to_string()))
        .collect();
    let any = ("Any".to_owned(), String::new());
    if for_from {
        years.push(any);
        years
    } else {
        let mut out = Vec::with_capacity(years.len() + 1);
        out.push(any);
        out.extend(years);
        out
    }
}

pub(crate) fn content_ratings_up_to(max_rating: &str) -> Vec<&'static str> {
    if max_rating.is_empty() {
        return Vec::new();
    }
    let ratings = ["safe", "suggestive", "erotica", "pornographic"];
    match ratings.iter().position(|&r| r == max_rating) {
        Some(idx) => ratings.iter().take(idx + 1).copied().collect(),
        None => Vec::new(),
    }
}

fn tri_group(name: &str, options: &[(&str, &str)], excluded: &HashSet<String>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, val)| Filter::TriState {
                name: (*label).to_owned(),
                default: if excluded.contains(*val) {
                    TriState::Exclude
                } else {
                    TriState::Ignore
                },
            })
            .collect(),
    }
}

fn check_group(name: &str, options: &[(&str, &str)], default: bool) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default,
            })
            .collect(),
    }
}

fn select_filter(name: &str, options: &[(&str, &str)], default: usize) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: i32::try_from(default).unwrap_or(0),
    }
}

pub(crate) fn build_filter_list(
    content_rating: &str,
    blocked_genres: &HashSet<String>,
    current_year: i32,
) -> Vec<Filter> {
    let rating_default = CONTENT_RATING_OPTIONS
        .iter()
        .position(|(_, val)| *val == content_rating)
        .unwrap_or(0);
    let from_years = years_options(current_year, true);
    let from_default = from_years
        .iter()
        .position(|(_, val)| val.is_empty())
        .unwrap_or(0);
    let to_years = years_options(current_year, false);
    let empty = HashSet::new();

    vec![
        Filter::Sort {
            name: "Sort By".to_owned(),
            values: SORTABLES.iter().map(|(t, _)| (*t).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        select_filter("Content rating", CONTENT_RATING_OPTIONS, rating_default),
        check_group("Type", TYPES, true),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tags — comma separated, -Tag to exclude".to_owned(),
        },
        Filter::Text {
            name: "Tags".to_owned(),
            default: String::new(),
        },
        Filter::Header {
            name: "Match: AND requires every selection, OR matches any".to_owned(),
        },
        select_filter("Match", MATCH_MODES, 0),
        tri_group("Genres", GENRES, blocked_genres),
        tri_group("Formats", FORMATS, &empty),
        Filter::Separator {
            name: String::new(),
        },
        tri_group("Demographic", DEMOGRAPHICS, &empty),
        check_group("Status", STATUSES, false),
        Filter::Text {
            name: "Minimum Chapter Length".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Maximum Chapter Length".to_owned(),
            default: String::new(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Release Year".to_owned(),
        },
        Filter::Select {
            name: "From".to_owned(),
            values: from_years.into_iter().map(|(t, _)| t).collect(),
            default: i32::try_from(from_default).unwrap_or(0),
        },
        Filter::Select {
            name: "To".to_owned(),
            values: to_years.into_iter().map(|(t, _)| t).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Author / Artist — comma separated".to_owned(),
        },
        Filter::Text {
            name: "Author".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Artist".to_owned(),
            default: String::new(),
        },
    ]
}

pub(crate) struct SearchFilterState {
    pub sort: Option<SortSelection>,
    pub content_rating: usize,
    pub types: Vec<bool>,
    pub tags: String,
    pub match_mode: usize,
    pub genres: Vec<TriState>,
    pub formats: Vec<TriState>,
    pub demographics: Vec<TriState>,
    pub statuses: Vec<bool>,
    pub min_chap: String,
    pub max_chap: String,
    pub year_from: usize,
    pub year_to: usize,
    pub author: String,
    pub artist: String,
}

impl SearchFilterState {
    pub(crate) fn from_changes(
        content_rating: &str,
        blocked_genres: &HashSet<String>,
        current_year: i32,
        changes: &[FilterChange],
    ) -> Self {
        let from_years = years_options(current_year, true);
        let mut state = Self {
            sort: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
            content_rating: CONTENT_RATING_OPTIONS
                .iter()
                .position(|(_, val)| *val == content_rating)
                .unwrap_or(0),
            types: vec![true; TYPES.len()],
            tags: String::new(),
            match_mode: 0,
            genres: GENRES
                .iter()
                .map(|(_, val)| {
                    if blocked_genres.contains(*val) {
                        TriState::Exclude
                    } else {
                        TriState::Ignore
                    }
                })
                .collect(),
            formats: vec![TriState::Ignore; FORMATS.len()],
            demographics: vec![TriState::Ignore; DEMOGRAPHICS.len()],
            statuses: vec![false; STATUSES.len()],
            min_chap: String::new(),
            max_chap: String::new(),
            year_from: from_years
                .iter()
                .position(|(_, val)| val.is_empty())
                .unwrap_or(0),
            year_to: 0,
            author: String::new(),
            artist: String::new(),
        };
        for change in changes {
            state.apply_change(change);
        }
        state
    }

    fn apply_change(&mut self, change: &FilterChange) {
        match change.position {
            0 => {
                if let Some(sort) = change.sort_state {
                    self.sort = Some(sort);
                }
            }
            1 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    self.content_rating = idx;
                }
            }
            2 => {
                if let Some(inner) = change.group_change.as_deref() {
                    apply_bool_group(&mut self.types, inner);
                }
            }
            5 => {
                if let Some(text) = &change.text_state {
                    self.tags.clone_from(text);
                }
            }
            7 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    self.match_mode = idx;
                }
            }
            8 => {
                if let Some(inner) = change.group_change.as_deref() {
                    apply_tri_group(&mut self.genres, inner);
                }
            }
            9 => {
                if let Some(inner) = change.group_change.as_deref() {
                    apply_tri_group(&mut self.formats, inner);
                }
            }
            11 => {
                if let Some(inner) = change.group_change.as_deref() {
                    apply_tri_group(&mut self.demographics, inner);
                }
            }
            12 => {
                if let Some(inner) = change.group_change.as_deref() {
                    apply_bool_group(&mut self.statuses, inner);
                }
            }
            13 => {
                if let Some(text) = &change.text_state {
                    self.min_chap.clone_from(text);
                }
            }
            14 => {
                if let Some(text) = &change.text_state {
                    self.max_chap.clone_from(text);
                }
            }
            17 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    self.year_from = idx;
                }
            }
            18 => {
                if let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok()) {
                    self.year_to = idx;
                }
            }
            21 => {
                if let Some(text) = &change.text_state {
                    self.author.clone_from(text);
                }
            }
            22 => {
                if let Some(text) = &change.text_state {
                    self.artist.clone_from(text);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn has_term_selection(&self) -> bool {
        self.genres.iter().any(|&v| v != TriState::Ignore)
            || self.formats.iter().any(|&v| v != TriState::Ignore)
    }

    pub(crate) fn to_query_pairs(
        &self,
        query: &str,
        current_year: i32,
        has_extra_terms: bool,
    ) -> Result<Vec<(String, String)>, SourceError> {
        let mut pairs = Vec::new();
        if let Some(sort) = &self.sort
            && let Some(idx) = usize::try_from(sort.index).ok()
            && let Some((_, selected)) = SORTABLES.get(idx)
        {
            let order = if *selected == "relevance" && query.trim().is_empty() {
                "chapter_updated_at"
            } else {
                *selected
            };
            let dir = if sort.ascending { "asc" } else { "desc" };
            pairs.push((format!("order[{order}]"), dir.to_owned()));
        }

        let rating_val = CONTENT_RATING_OPTIONS
            .get(self.content_rating)
            .map_or("", |(_, v)| *v);
        let ratings = content_ratings_up_to(rating_val);
        let ratings = if ratings.is_empty() {
            content_ratings_up_to("pornographic")
        } else {
            ratings
        };
        for r in ratings {
            pairs.push(("content_rating[]".to_owned(), r.to_owned()));
        }

        let checked_types: Vec<&str> = TYPES
            .iter()
            .zip(&self.types)
            .filter_map(|((_, val), &checked)| checked.then_some(*val))
            .collect();
        if checked_types.len() < TYPES.len() {
            for val in checked_types {
                pairs.push(("types[]".to_owned(), val.to_owned()));
            }
        }

        if (self.has_term_selection() || has_extra_terms)
            && let Some((_, mode)) = MATCH_MODES.get(self.match_mode)
            && !mode.is_empty()
        {
            pairs.push(("genres_mode".to_owned(), (*mode).to_owned()));
        }

        push_tri_params(
            &mut pairs,
            GENRES,
            &self.genres,
            "genres_in[]",
            "genres_ex[]",
        );
        push_tri_params(
            &mut pairs,
            FORMATS,
            &self.formats,
            "genres_in[]",
            "genres_ex[]",
        );
        push_tri_params(
            &mut pairs,
            DEMOGRAPHICS,
            &self.demographics,
            "demographics[]",
            "genres_ex[]",
        );

        for ((_, val), &checked) in STATUSES.iter().zip(&self.statuses) {
            if checked {
                pairs.push(("statuses[]".to_owned(), (*val).to_owned()));
            }
        }

        push_chapter_length(
            &mut pairs,
            "Minimum Chapter Length",
            "min_chap",
            &self.min_chap,
        )?;
        push_chapter_length(
            &mut pairs,
            "Maximum Chapter Length",
            "max_chap",
            &self.max_chap,
        )?;

        let from_years = years_options(current_year, true);
        if let Some((_, val)) = from_years.get(self.year_from)
            && !val.is_empty()
        {
            pairs.push(("year_from".to_owned(), val.clone()));
        }
        let to_years = years_options(current_year, false);
        if self.year_to > 0
            && let Some((_, val)) = to_years.get(self.year_to)
            && !val.is_empty()
        {
            pairs.push(("year_to".to_owned(), val.clone()));
        }

        Ok(pairs)
    }
}

fn apply_bool_group(target: &mut [bool], inner: &FilterChange) {
    if let Some(val) = inner.check_box_state
        && let Ok(pos) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(pos)
    {
        *slot = val;
    }
}

fn apply_tri_group(target: &mut [TriState], inner: &FilterChange) {
    if let Some(val) = inner.tri_state
        && let Ok(pos) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(pos)
    {
        *slot = val;
    }
}

fn push_tri_params(
    pairs: &mut Vec<(String, String)>,
    options: &[(&str, &str)],
    states: &[TriState],
    include_key: &str,
    exclude_key: &str,
) {
    for ((_, val), &state) in options.iter().zip(states) {
        if state == TriState::Include {
            pairs.push((include_key.to_owned(), (*val).to_owned()));
        }
    }
    for ((_, val), &state) in options.iter().zip(states) {
        if state == TriState::Exclude {
            pairs.push((exclude_key.to_owned(), (*val).to_owned()));
        }
    }
}

fn push_chapter_length(
    pairs: &mut Vec<(String, String)>,
    name: &str,
    param: &str,
    raw: &str,
) -> Result<(), SourceError> {
    if raw.is_empty() {
        return Ok(());
    }
    let value = raw.parse::<i32>().ok().filter(|&v| v > 0).ok_or_else(|| {
        SourceError::Other(format!("{name} must be a positive integer greater than 0"))
    })?;
    pairs.push((param.to_owned(), value.to_string()));
    Ok(())
}

pub(crate) fn preference_query_pairs(
    content_rating: &str,
    blocked_genres: &HashSet<String>,
) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let ratings = content_ratings_up_to(content_rating);
    let ratings = if ratings.is_empty() {
        content_ratings_up_to("pornographic")
    } else {
        ratings
    };
    for r in ratings {
        pairs.push(("content_rating[]".to_owned(), r.to_owned()));
    }
    for (_, val) in GENRES {
        if blocked_genres.contains(*val) {
            pairs.push(("genres_ex[]".to_owned(), (*val).to_owned()));
        }
    }
    pairs
}
