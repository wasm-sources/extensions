use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Latest Release", "latest"),
    ("Top Manhwa", "popular"),
    ("New Manhwa", "newest"),
];

pub(crate) const STATUSES: &[&str] = &["All", "Ongoing", "Completed"];
pub(crate) const GENRE_HINT: &str = "Series with all of the selected genres";
pub(crate) const GENRE_GROUP: usize = 4;

pub(crate) fn genre_key(name: &str) -> String {
    name.trim().to_lowercase().replace(' ', "-")
}

pub(crate) fn sort_filter() -> Filter {
    Filter::Select {
        name: "Sort by".to_owned(),
        values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: 1,
    }
}

pub(crate) fn status_filter() -> Filter {
    Filter::Select {
        name: "Status".to_owned(),
        values: STATUSES.iter().map(|value| (*value).to_owned()).collect(),
        default: 0,
    }
}

pub(crate) fn genre_filter(genres: &[String]) -> Filter {
    Filter::Group {
        name: "Genres".to_owned(),
        filters: genres
            .iter()
            .map(|name| Filter::CheckBox {
                name: name.clone(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn sort_value(changes: &[FilterChange]) -> &'static str {
    let state = changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(1);
    SORTS.get(state).map_or("popular", |(_, value)| *value)
}

pub(crate) fn status_value(changes: &[FilterChange]) -> Option<&'static str> {
    let state = changes
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state > 0)?;
    STATUSES.get(state).map(|value| match *value {
        "Ongoing" => "ongoing",
        "Completed" => "completed",
        _ => "",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genre_keys_follow_the_site_links() {
        assert_eq!(genre_key(" Part-Time Job "), "part-time-job");
        assert_eq!(genre_key("School Life"), "school-life");
    }

    #[test]
    fn reads_sort_and_status_changes() {
        assert_eq!(sort_value(&[]), "popular");
        let changes = [FilterChange {
            position: 0,
            select_state: Some(0),
            ..FilterChange::default()
        }];
        assert_eq!(sort_value(&changes), "latest");
        let changes = [FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(sort_value(&changes), "newest");
        let changes = [FilterChange {
            position: 1,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(status_value(&changes), Some("ongoing"));
        assert_eq!(status_value(&changes), Some("ongoing"));
    }
}
