use ext_common::api::{Filter, FilterChange, SortSelection, SourceError, TriState};

use crate::dto::{Metadata, Name};

type Options = Vec<(String, String)>;

const SORTS: [(&str, &str); 4] = [
    ("Latest", "created_at"),
    ("Popular", "user_follow_count"),
    ("Highest Rating", "rating"),
    ("Last Uploaded", "uploaded"),
];
const DEMOGRAPHICS: [(&str, &str); 5] = [
    ("Shounen", "1"),
    ("Josei", "2"),
    ("Seinen", "3"),
    ("Shoujo", "4"),
    ("None", "0"),
];
const TYPES: [(&str, &str); 4] = [
    ("Manga", "jp"),
    ("Manhwa", "kr"),
    ("Manhua", "cn"),
    ("Others", "others"),
];
const CREATED_AT: [(&str, &str); 8] = [
    ("", ""),
    ("3 days ago", "3"),
    ("7 days ago", "7"),
    ("30 days ago", "30"),
    ("3 months ago", "90"),
    ("6 months ago", "180"),
    ("1 year ago", "365"),
    ("2 years ago", "730"),
];
const STATUSES: [(&str, &str); 5] = [
    ("", ""),
    ("Ongoing", "1"),
    ("Completed", "2"),
    ("Cancelled", "3"),
    ("Hiatus", "4"),
];
const CONTENT_RATINGS: [(&str, &str); 4] = [
    ("", ""),
    ("Safe", "safe"),
    ("Suggestive", "suggestive"),
    ("Erotica", "erotica"),
];
const OLDEST_YEAR: i32 = 1990;
const SORT: i32 = 0;
const DEMOGRAPHIC: i32 = 1;
const TYPE: i32 = 2;
const GENRE: i32 = 3;

fn owned(options: &[(&str, &str)]) -> Options {
    options
        .iter()
        .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
        .collect()
}

pub(crate) fn release_options(year: i32) -> Options {
    let mut options = vec![(String::new(), String::new())];
    options.extend(
        (OLDEST_YEAR..=year)
            .rev()
            .map(|y| (y.to_string(), y.to_string())),
    );
    options.push(("Before 1990".to_owned(), "0".to_owned()));
    options
}

fn sorted(names: &[Name]) -> Vec<&Name> {
    let mut sorted: Vec<&Name> = names.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    sorted
}

fn letter_of(name: &str) -> String {
    match name.chars().next().and_then(|c| c.to_uppercase().next()) {
        Some(c) if c.is_ascii_uppercase() => c.to_string(),
        _ => "#".to_owned(),
    }
}

fn tag_groups(tags: &[Name]) -> Vec<(String, Vec<&Name>)> {
    let mut groups: Vec<(String, Vec<&Name>)> = Vec::new();
    for tag in sorted(tags) {
        let letter = letter_of(&tag.name);
        match groups.iter_mut().find(|(key, _)| *key == letter) {
            Some((_, members)) => members.push(tag),
            None => groups.push((letter, vec![tag])),
        }
    }
    groups
}

fn tri_state(name: &str) -> Filter {
    Filter::TriState {
        name: name.to_owned(),
        default: TriState::Ignore,
    }
}

fn select(name: &str, options: &Options) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options.iter().map(|(label, _)| label.clone()).collect(),
        default: 0,
    }
}

fn checkbox_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn tag_group(tags: &[Name]) -> Filter {
    Filter::Group {
        name: "Tags".to_owned(),
        filters: tag_groups(tags)
            .into_iter()
            .map(|(letter, members)| Filter::Group {
                name: letter,
                filters: members.iter().map(|tag| tri_state(&tag.name)).collect(),
            })
            .collect(),
    }
}

fn sort_filter() -> Filter {
    Filter::Sort {
        name: "Sort".to_owned(),
        values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: Some(SortSelection {
            index: 0,
            ascending: false,
        }),
    }
}

fn text(name: &str) -> Filter {
    Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }
}

pub(crate) fn build(metadata: Option<&Metadata>, year: i32) -> Vec<Filter> {
    let mut filters = vec![
        sort_filter(),
        checkbox_group("Demographic", &DEMOGRAPHICS),
        checkbox_group("Type", &TYPES),
    ];
    if let Some(metadata) = metadata {
        if !metadata.genres.is_empty() {
            filters.push(Filter::Group {
                name: "Genre".to_owned(),
                filters: sorted(&metadata.genres)
                    .into_iter()
                    .map(|genre| tri_state(&genre.name))
                    .collect(),
            });
        }
        if !metadata.tags.is_empty() {
            filters.push(tag_group(&metadata.tags));
        }
    }
    filters.extend([
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Separate tags with commas (,)".to_owned(),
        },
        Filter::Header {
            name: "Prepend with dash (-) to exclude".to_owned(),
        },
        text("Tags"),
        Filter::Separator {
            name: String::new(),
        },
        select("Created At", &owned(&CREATED_AT)),
        text("Minimum Chapters"),
        select("Status", &owned(&STATUSES)),
        select("Content Rating", &owned(&CONTENT_RATINGS)),
        select("Release From", &release_options(year)),
        select("Release To", &release_options(year)),
    ]);
    filters
}

struct Positions {
    genre: Option<i32>,
    tags: Option<i32>,
    tag_text: i32,
    created_at: i32,
    minimum: i32,
    status: i32,
    content_rating: i32,
    release_from: i32,
    release_to: i32,
}

impl Positions {
    fn new(metadata: Option<&Metadata>) -> Self {
        let genre = metadata
            .filter(|data| !data.genres.is_empty())
            .map(|_| GENRE);
        let tags_at = TYPE + 1 + i32::from(genre.is_some());
        let tags = metadata
            .filter(|data| !data.tags.is_empty())
            .map(|_| tags_at);
        let tail = tags_at + i32::from(tags.is_some());
        Self {
            genre,
            tags,
            tag_text: tail + 3,
            created_at: tail + 5,
            minimum: tail + 6,
            status: tail + 7,
            content_rating: tail + 8,
            release_from: tail + 9,
            release_to: tail + 10,
        }
    }
}

fn find(changes: &[FilterChange], position: i32) -> Option<&FilterChange> {
    changes.iter().find(|change| change.position == position)
}

fn inner_changes(changes: &[FilterChange], position: i32) -> impl Iterator<Item = &FilterChange> {
    changes
        .iter()
        .filter(move |change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
}

fn text_value(changes: &[FilterChange], position: i32) -> Option<String> {
    find(changes, position)?.text_state.clone()
}

fn chosen(changes: &[FilterChange], position: i32, options: &Options) -> Option<String> {
    let index = usize::try_from(find(changes, position)?.select_state?).ok()?;
    options
        .get(index)
        .map(|(_, value)| value.clone())
        .filter(|value| !value.is_empty())
}

fn choice(key: &str, value: Option<String>) -> Option<(String, String)> {
    value.map(|value| (key.to_owned(), value))
}

fn checked_params(
    key: &str,
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> Options {
    let mut state = vec![false; options.len()];
    for inner in inner_changes(changes, position) {
        if let (Ok(index), Some(checked)) = (usize::try_from(inner.position), inner.check_box_state)
            && let Some(cell) = state.get_mut(index)
        {
            *cell = checked;
        }
    }
    options
        .iter()
        .zip(state)
        .filter(|(_, checked)| *checked)
        .map(|((_, value), _)| (key.to_owned(), (*value).to_owned()))
        .collect()
}

fn sort_params(changes: &[FilterChange]) -> Result<Options, SourceError> {
    let selection = find(changes, SORT)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        });
    let key = usize::try_from(selection.index)
        .ok()
        .and_then(|index| SORTS.get(index))
        .map(|(_, key)| *key)
        .ok_or_else(|| SourceError::Other("invalid sort selection".to_owned()))?;
    let direction = if selection.ascending { "asc" } else { "desc" };
    Ok(vec![
        ("order_by".to_owned(), key.to_owned()),
        ("order_direction".to_owned(), direction.to_owned()),
    ])
}

fn tri_row(changes: &[FilterChange], position: i32, len: usize) -> Vec<TriState> {
    let mut row = vec![TriState::Ignore; len];
    for inner in inner_changes(changes, position) {
        if let (Ok(index), Some(state)) = (usize::try_from(inner.position), inner.tri_state)
            && let Some(cell) = row.get_mut(index)
        {
            *cell = state;
        }
    }
    row
}

fn tri_grid(changes: &[FilterChange], position: i32, shape: &[usize]) -> Vec<Vec<TriState>> {
    let mut grid: Vec<Vec<TriState>> = shape
        .iter()
        .map(|len| vec![TriState::Ignore; *len])
        .collect();
    for letter in inner_changes(changes, position) {
        let (Ok(row), Some(tag)) = (
            usize::try_from(letter.position),
            letter.group_change.as_deref(),
        ) else {
            continue;
        };
        let (Ok(cell), Some(state)) = (usize::try_from(tag.position), tag.tri_state) else {
            continue;
        };
        if let Some(slot) = grid.get_mut(row).and_then(|cells| cells.get_mut(cell)) {
            *slot = state;
        }
    }
    grid
}

fn tri_pairs(states: &[TriState], slugs: &[&str], include: &str, exclude: &str) -> Options {
    let mut pairs = Vec::new();
    for (state, slug) in states.iter().zip(slugs) {
        if matches!(state, TriState::Include) {
            pairs.push((include.to_owned(), (*slug).to_owned()));
        }
    }
    for (state, slug) in states.iter().zip(slugs) {
        if matches!(state, TriState::Exclude) {
            pairs.push((exclude.to_owned(), (*slug).to_owned()));
        }
    }
    pairs
}

fn genre_params(
    changes: &[FilterChange],
    position: Option<i32>,
    metadata: Option<&Metadata>,
) -> Options {
    let Some(position) = position else {
        return Vec::new();
    };
    let genres = metadata.map_or_else(Vec::new, |data| sorted(&data.genres));
    let slugs: Vec<&str> = genres.iter().map(|genre| genre.slug.as_str()).collect();
    let states = tri_row(changes, position, genres.len());
    tri_pairs(&states, &slugs, "genres", "excludes")
}

fn tag_params(
    changes: &[FilterChange],
    position: Option<i32>,
    metadata: Option<&Metadata>,
) -> Options {
    let Some(position) = position else {
        return Vec::new();
    };
    let groups = metadata.map_or_else(Vec::new, |data| tag_groups(&data.tags));
    let shape: Vec<usize> = groups.iter().map(|(_, members)| members.len()).collect();
    let grid = tri_grid(changes, position, &shape);
    groups
        .iter()
        .zip(&grid)
        .flat_map(|((_, members), states)| {
            let slugs: Vec<&str> = members.iter().map(|tag| tag.slug.as_str()).collect();
            tri_pairs(states, &slugs, "tags", "excluded_tags")
        })
        .collect()
}

fn tag_text_params(changes: &[FilterChange], position: i32) -> Options {
    let text = text_value(changes, position).unwrap_or_default();
    text.split(',')
        .filter(|token| !token.trim().is_empty())
        .flat_map(|token| {
            let value = token.trim().to_lowercase().replace([' ', '/'], "-");
            let key = if value.starts_with('-') {
                "excluded_tags"
            } else {
                "tags"
            };
            [(key.to_owned(), value.replacen('-', "", 1))]
        })
        .collect()
}

fn minimum_params(changes: &[FilterChange], position: i32) -> Result<Options, SourceError> {
    let Some(value) = text_value(changes, position) else {
        return Ok(Vec::new());
    };
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    if value.parse::<i32>().is_err() {
        return Err(SourceError::Other(format!(
            "Invalid minimum chapters value: {value}"
        )));
    }
    Ok(vec![("minimum".to_owned(), value)])
}

pub(crate) fn search_params(
    changes: &[FilterChange],
    metadata: Option<&Metadata>,
    year: i32,
    query: &str,
    cursor: Option<String>,
) -> Result<Options, SourceError> {
    let positions = Positions::new(metadata);
    let mut params = sort_params(changes)?;
    params.extend(genre_params(changes, positions.genre, metadata));
    params.extend(tag_text_params(changes, positions.tag_text));
    params.extend(tag_params(changes, positions.tags, metadata));
    params.extend(checked_params(
        "demographic",
        changes,
        DEMOGRAPHIC,
        &DEMOGRAPHICS,
    ));
    params.extend(choice(
        "time",
        chosen(changes, positions.created_at, &owned(&CREATED_AT)),
    ));
    params.extend(checked_params("country", changes, TYPE, &TYPES));
    params.extend(minimum_params(changes, positions.minimum)?);
    params.extend(choice(
        "status",
        chosen(changes, positions.status, &owned(&STATUSES)),
    ));
    params.extend(choice(
        "from",
        chosen(changes, positions.release_from, &release_options(year)),
    ));
    params.extend(choice(
        "to",
        chosen(changes, positions.release_to, &release_options(year)),
    ));
    params.extend(choice(
        "content_rating",
        chosen(changes, positions.content_rating, &owned(&CONTENT_RATINGS)),
    ));
    params.extend(fixed_params(query, cursor)?);
    Ok(params)
}

fn fixed_params(query: &str, cursor: Option<String>) -> Result<Options, SourceError> {
    let mut params = vec![
        ("showAll".to_owned(), "false".to_owned()),
        ("exclude_mylist".to_owned(), "false".to_owned()),
    ];
    let query = query.trim();
    if !query.is_empty() {
        if query.chars().count() < 3 {
            return Err(SourceError::Other(
                "Query must be at least 3 characters".to_owned(),
            ));
        }
        params.push(("q".to_owned(), query.to_owned()));
    }
    params.push(("type".to_owned(), "comic".to_owned()));
    params.extend(choice("cursor", cursor));
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(name: &str) -> Name {
        Name {
            name: name.to_owned(),
            slug: name.to_lowercase(),
        }
    }

    #[test]
    fn release_years_run_newest_first_down_to_1990() {
        let options = release_options(1992);
        assert_eq!(options.first().map(|(label, _)| label.as_str()), Some(""));
        assert_eq!(
            options.get(1).map(|(label, _)| label.as_str()),
            Some("1992")
        );
        assert_eq!(
            options.get(3).map(|(label, _)| label.as_str()),
            Some("1990")
        );
        assert_eq!(
            options.last().map(|(label, _)| label.as_str()),
            Some("Before 1990")
        );
        assert_eq!(options.len(), 5);
    }

    #[test]
    fn tag_letters_keep_first_appearance_order() {
        let tags = [name("Zed"), name("apple"), name("Abc"), name("1st")];
        let letters: Vec<String> = tag_groups(&tags)
            .into_iter()
            .map(|(letter, _)| letter)
            .collect();
        assert_eq!(letters, ["#", "A", "Z"]);
    }

    #[test]
    fn positions_shift_with_metadata_groups() {
        let plain = Positions::new(None);
        assert_eq!(
            (plain.tag_text, plain.status, plain.release_to),
            (6, 10, 13)
        );
        let metadata = Metadata {
            genres: vec![name("Action")],
            tags: vec![name("Magic")],
        };
        let full = Positions::new(Some(&metadata));
        assert_eq!((full.genre, full.tags), (Some(3), Some(4)));
        assert_eq!((full.tag_text, full.status, full.release_to), (8, 12, 15));
    }
}
