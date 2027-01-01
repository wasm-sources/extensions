use ext_common::api::{Filter, FilterChange};
use url::Url;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Rilevanza", ""),
    ("Più letti", "most_read"),
    ("Meno letti", "less_read"),
    ("Più votati", "top_rated"),
    ("Più recenti", "newest"),
    ("Meno recenti", "oldest"),
    ("A-Z", "a-z"),
    ("Z-A", "z-a"),
];

const STATUSES: &[(&str, &str)] = &[
    ("In corso", "ongoing"),
    ("Finito", "completed"),
    ("Droppato", "dropped"),
    ("In pausa", "paused"),
    ("Cancellato", "canceled"),
];

const GENRES: &[(&str, &str)] = &[
    ("Adulti", "adulti"),
    ("Arti Marziali", "arti-marziali"),
    ("Avventura", "avventura"),
    ("Azione", "azione"),
    ("Commedia", "commedia"),
    ("Doujinshi", "doujinshi"),
    ("Drammatico", "drammatico"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Gender Bender", "gender-bender"),
    ("Harem", "harem"),
    ("Hentai", "hentai"),
    ("Horror", "horror"),
    ("Josei", "josei"),
    ("Lolicon", "lolicon"),
    ("Maturo", "maturo"),
    ("Mecha", "mecha"),
    ("Mistero", "mistero"),
    ("Psicologico", "psicologico"),
    ("Romantico", "romantico"),
    ("Sci-fi", "sci-fi"),
    ("Scolastico", "scolastico"),
    ("Seinen", "seinen"),
    ("Shotacon", "shotacon"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Smut", "smut"),
    ("Soprannaturale", "soprannaturale"),
    ("Sport", "sport"),
    ("Storico", "storico"),
    ("Tragico", "tragico"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
];

const MTYPES: &[(&str, &str)] = &[
    ("Doujinshi", "doujinshi"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Oneshot", "oneshot"),
    ("Thai", "thai"),
    ("Vietnamita", "vietnamese"),
];

fn checkbox_group(name: &str, items: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: items
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn build_filter_list() -> Vec<Filter> {
    vec![
        Filter::Text {
            name: "Anno di uscita".to_owned(),
            default: String::new(),
        },
        Filter::Select {
            name: "Ordina per".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        checkbox_group("Stato", STATUSES),
        checkbox_group("Generi", GENRES),
        checkbox_group("Tipologia", MTYPES),
    ]
}

fn apply_bool_group(target: &mut [bool], inner: &FilterChange) {
    if let Some(value) = inner.check_box_state
        && let Ok(pos) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(pos)
    {
        *slot = value;
    }
}

pub(crate) fn apply_filters(changes: &[FilterChange], url: &mut Url) {
    let mut year = String::new();
    let mut sort_index: usize = 0;
    let mut statuses = vec![false; STATUSES.len()];
    let mut genres = vec![false; GENRES.len()];
    let mut mtypes = vec![false; MTYPES.len()];

    for change in changes {
        match change.position {
            0 => {
                if let Some(text) = &change.text_state {
                    year.clone_from(text);
                }
            }
            1 => {
                if let Some(idx) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                {
                    sort_index = idx;
                }
            }
            2 => {
                if let Some(inner) = change.group_change.as_deref() {
                    apply_bool_group(&mut statuses, inner);
                }
            }
            3 => {
                if let Some(inner) = change.group_change.as_deref() {
                    apply_bool_group(&mut genres, inner);
                }
            }
            4 => {
                if let Some(inner) = change.group_change.as_deref() {
                    apply_bool_group(&mut mtypes, inner);
                }
            }
            _ => {}
        }
    }

    let mut pairs = url.query_pairs_mut();
    if !year.is_empty() {
        pairs.append_pair("year", &year);
    }
    let sort_value = SORT_OPTIONS.get(sort_index).map_or("", |(_, value)| *value);
    pairs.append_pair("sort", sort_value);
    for ((_, id), checked) in STATUSES.iter().zip(statuses) {
        if checked {
            pairs.append_pair("status", id);
        }
    }
    for ((_, id), checked) in GENRES.iter().zip(genres) {
        if checked {
            pairs.append_pair("genre", id);
        }
    }
    for ((_, id), checked) in MTYPES.iter().zip(mtypes) {
        if checked {
            pairs.append_pair("type", id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_change(position: i32) -> FilterChange {
        FilterChange {
            position,
            text_state: None,
            check_box_state: None,
            tri_state: None,
            select_state: None,
            sort_state: None,
            group_change: None,
        }
    }

    #[test]
    fn default_filters_append_empty_sort() -> Result<(), Box<dyn std::error::Error>> {
        let mut url = Url::parse("https://www.mangaworld.me/archive")?;
        url.query_pairs_mut()
            .append_pair("page", "1")
            .append_pair("keyword", "love");
        apply_filters(&[], &mut url);
        assert_eq!(
            url.as_str(),
            "https://www.mangaworld.me/archive?page=1&keyword=love&sort="
        );
        Ok(())
    }

    #[test]
    fn applies_all_filter_types_in_theme_order() -> Result<(), Box<dyn std::error::Error>> {
        let mut url = Url::parse("https://www.mangaworld.me/archive")?;
        url.query_pairs_mut().append_pair("page", "1");
        let changes = vec![
            FilterChange {
                text_state: Some("2020".to_owned()),
                ..default_change(0)
            },
            FilterChange {
                select_state: Some(3),
                ..default_change(1)
            },
            FilterChange {
                group_change: Some(Box::new(FilterChange {
                    check_box_state: Some(true),
                    ..default_change(0)
                })),
                ..default_change(2)
            },
            FilterChange {
                group_change: Some(Box::new(FilterChange {
                    check_box_state: Some(true),
                    ..default_change(3)
                })),
                ..default_change(3)
            },
            FilterChange {
                group_change: Some(Box::new(FilterChange {
                    check_box_state: Some(true),
                    ..default_change(1)
                })),
                ..default_change(4)
            },
        ];
        apply_filters(&changes, &mut url);
        assert_eq!(
            url.as_str(),
            "https://www.mangaworld.me/archive?page=1&year=2020&sort=top_rated&status=ongoing&genre=azione&type=manga"
        );
        Ok(())
    }
}
