use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Populaires", "popular"),
    ("Récemment mis à jour", "updated"),
    ("Récemment ajoutés", "new"),
    ("Alphabétique", "az"),
    ("Meilleures notes", "rating"),
];

pub(crate) const TYPES: &[(&str, &str)] =
    &[("Tous", ""), ("Manhwa", "webtoon"), ("Manga", "manga")];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("En cours", "ongoing"),
    ("Terminé", "completed"),
    ("En pause", "hiatus"),
];

pub(crate) const MIN_CHAPTERS: &[(&str, &str)] = &[
    ("Tous", ""),
    ("10+", "10"),
    ("50+", "50"),
    ("100+", "100"),
    ("200+", "200"),
    ("300+", "300"),
    ("500+", "500"),
];

pub(crate) fn filter_list(genres: Option<&[String]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Header {
            name: "Les filtres sont ignorés par la recherche texte".to_owned(),
        },
        Filter::Select {
            name: "Trier par".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "Type".to_owned(),
            values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Group {
            name: "Statut".to_owned(),
            filters: STATUSES
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
        Filter::Select {
            name: "Minimum de chapitres".to_owned(),
            values: MIN_CHAPTERS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::CheckBox {
            name: "Premium uniquement".to_owned(),
            default: false,
        },
    ];
    if let Some(genres) = genres {
        filters.push(Filter::Group {
            name: "Genres".to_owned(),
            filters: genres
                .iter()
                .map(|name| Filter::CheckBox {
                    name: name.clone(),
                    default: false,
                })
                .collect(),
        });
    }
    filters
}

pub(crate) fn query_params(
    filters: &[FilterChange],
    genres: Option<&[String]>,
) -> Vec<(String, String)> {
    let mut sort = Some("popular");
    let mut media_type = "";
    let mut statuses = Vec::new();
    let mut min_chapters = "";
    let mut premium = false;
    let mut selected_genres = Vec::new();

    for change in filters {
        match change.position {
            1 => {
                if let Some(idx) = change.select_state.and_then(|i| usize::try_from(i).ok())
                    && let Some((_, val)) = SORTS.get(idx)
                {
                    sort = Some(*val);
                }
            }
            2 => {
                if let Some(idx) = change.select_state.and_then(|i| usize::try_from(i).ok())
                    && let Some((_, val)) = TYPES.get(idx)
                {
                    media_type = val;
                }
            }
            3 => {
                if let Some(inner) = change.group_change.as_deref()
                    && inner.check_box_state == Some(true)
                    && let Some(idx) = usize::try_from(inner.position).ok()
                    && let Some((_, val)) = STATUSES.get(idx)
                {
                    statuses.push(*val);
                }
            }
            4 => {
                if let Some(idx) = change.select_state.and_then(|i| usize::try_from(i).ok())
                    && let Some((_, val)) = MIN_CHAPTERS.get(idx)
                {
                    min_chapters = val;
                }
            }
            5 => {
                if let Some(checked) = change.check_box_state {
                    premium = checked;
                }
            }
            6 => {
                if let Some(inner) = change.group_change.as_deref()
                    && inner.check_box_state == Some(true)
                    && let Some(idx) = usize::try_from(inner.position).ok()
                    && let Some(name) = genres.and_then(|list| list.get(idx))
                {
                    selected_genres.push(name.clone());
                }
            }
            _ => {}
        }
    }

    let mut params = Vec::new();
    if let Some(val) = sort
        && !val.is_empty()
        && val != "updated"
    {
        params.push(("sort".to_owned(), val.to_owned()));
    }
    if !media_type.is_empty() {
        params.push(("types".to_owned(), media_type.to_owned()));
    }
    if !statuses.is_empty() {
        params.push(("status".to_owned(), statuses.join(",")));
    }
    if !min_chapters.is_empty() {
        params.push(("min_chapters".to_owned(), min_chapters.to_owned()));
    }
    if premium {
        params.push(("premium".to_owned(), "1".to_owned()));
    }
    if !selected_genres.is_empty() {
        params.push(("genres".to_owned(), selected_genres.join(",")));
    }
    params
}
