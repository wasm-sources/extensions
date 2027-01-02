use ext_common::api::{Filter, FilterChange};

const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";

#[derive(Clone, Debug)]
pub(crate) struct GenreOption {
    pub(crate) name: String,
    pub(crate) uri_part: String,
}

pub(crate) fn list(genres: Option<&[GenreOption]>) -> Vec<Filter> {
    match genres {
        None => vec![Filter::Header {
            name: FILTER_FETCH_HINT.into(),
        }],
        Some(genres) => {
            let mut values = Vec::with_capacity(genres.len() + 1);
            values.push("Tất cả".into());
            values.extend(genres.iter().map(|genre| genre.name.clone()));
            vec![Filter::Select {
                name: "Thể loại".into(),
                values,
                default: 0,
            }]
        }
    }
}

pub(crate) fn selected_genre<'a>(
    changes: &[FilterChange],
    genres: &'a [GenreOption],
) -> Option<&'a str> {
    let idx = changes
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    if idx == 0 {
        return None;
    }
    genres
        .get(idx - 1)
        .map(|genre| genre.uri_part.as_str())
        .filter(|path| !path.is_empty())
}
