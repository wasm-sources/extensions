use crate::dto::strip_emoji;
use ext_common::api::{Filter, FilterChange, SourceError, TriState};
use ext_common::nextjs;
use ext_common::{Net, Request};
use serde::Deserialize;
use std::sync::OnceLock;
use url::Url;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const RANGE_LABEL: &str = "Chapter Range (low-high, low+, high-)";

const TYPES: &[(&str, &str)] = &[
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("Manga", "Manga"),
    ("Webtoon", "Webtoon"),
];
const STATUSES: &[(&str, &str)] = &[
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Hiatus", "Hiatus"),
    ("Dropped", "Dropped"),
    ("Discontinued", "Discontinued"),
    ("Upcoming", "Upcoming"),
];
const ORIGINS: &[(&str, &str)] = &[
    ("Korean", "KOREAN"),
    ("Japanese", "JAPANESE"),
    ("Chinese", "CHINESE"),
    ("Other", "OTHER"),
];
const SORTS: &[(&str, &str)] = &[
    ("Recently Updated", "updated"),
    ("Most Bookmarked", "popular"),
    ("Most Viewed", "views"),
    ("Longest", "longest"),
    ("Trending", "trending"),
    ("Top Rated", "rating"),
    ("Newest", "newest"),
];

type Entry = (String, String);
type Pairs = Vec<(String, String)>;

#[derive(Default)]
pub(crate) struct Filters {
    data: OnceLock<FilterData>,
}

struct FilterData {
    genres: Vec<Entry>,
    tags: Vec<Entry>,
}

#[derive(Clone, Copy)]
enum Slot {
    Genres,
    Tags,
    Type,
    Status,
    Origin,
    Sale,
    Chapter,
    Sort,
}

#[derive(Deserialize)]
struct GenreTagListDto {
    #[serde(default)]
    genres: Vec<GenreDto>,
    #[serde(default)]
    tags: Vec<GenreDto>,
}

#[derive(Deserialize)]
struct GenreDto {
    #[serde(default)]
    name: String,
    #[serde(default)]
    slug: String,
    genre: Option<GenreSlugDto>,
    count: Option<i64>,
}

#[derive(Deserialize)]
struct GenreSlugDto {
    #[serde(default)]
    slug: String,
}

impl GenreDto {
    fn genre_slug(&self) -> &str {
        self.genre.as_ref().map_or("", |genre| genre.slug.as_str())
    }

    fn display_name(&self) -> String {
        let name = if self.name.trim().is_empty() {
            self.genre_slug()
        } else {
            self.name.as_str()
        };
        let name = strip_emoji(name);
        match self.count {
            Some(count) => format!("{name} ({count})"),
            None => name,
        }
    }

    fn slug(&self) -> String {
        if self.slug.trim().is_empty() {
            self.genre_slug().to_owned()
        } else {
            self.slug.clone()
        }
    }
}

impl Filters {
    pub(crate) async fn list(&self, net: &Net, base: &str) -> Result<Vec<Filter>, SourceError> {
        if let Some(data) = self.data.get() {
            return Ok(definitions(Some(data)));
        }
        let _preload = self.load(net, base).await;
        let mut filters = definitions(None);
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
    }

    pub(crate) async fn apply(
        &self,
        net: &Net,
        base: &str,
        url: &mut Url,
        changes: &[FilterChange],
    ) -> Result<(), SourceError> {
        let data = self.load(net, base).await?;
        let pairs = query_pairs(data, changes)?;
        url.query_pairs_mut().extend_pairs(pairs);
        Ok(())
    }

    async fn load(&self, net: &Net, base: &str) -> Result<Option<&FilterData>, SourceError> {
        if self.data.get().is_none()
            && let Some(data) = fetch(net, base).await?
        {
            return Ok(Some(self.data.get_or_init(|| data)));
        }
        Ok(self.data.get())
    }
}

async fn fetch(net: &Net, base: &str) -> Result<Option<FilterData>, SourceError> {
    let response = net
        .send(Request::get(format!("{base}/series")))
        .await?
        .success()?;
    let content_type = response.header("content-type").unwrap_or_default();
    let dto =
        nextjs::extract_optional::<GenreTagListDto, _>(content_type, &response.body, |value| {
            value
                .as_object()
                .is_some_and(|object| object.contains_key("tagTotal"))
        })?;
    Ok(dto.map(|dto| FilterData {
        genres: entries(&dto.genres),
        tags: entries(&dto.tags),
    }))
}

fn entries(dtos: &[GenreDto]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for dto in dtos.iter().filter(|dto| dto.count != Some(0)) {
        let name = dto.display_name();
        let slug = dto.slug();
        if let Some(entry) = entries.iter_mut().find(|entry| entry.0 == name) {
            entry.1 = slug;
        } else {
            entries.push((name, slug));
        }
    }
    entries
}

fn slots(data: Option<&FilterData>) -> Vec<Slot> {
    let mut slots: Vec<Slot> = [Slot::Genres, Slot::Tags]
        .into_iter()
        .filter(|&slot| !entries_of(slot, data).is_empty())
        .collect();
    slots.extend([
        Slot::Type,
        Slot::Status,
        Slot::Origin,
        Slot::Sale,
        Slot::Chapter,
        Slot::Sort,
    ]);
    slots
}

fn entries_of(slot: Slot, data: Option<&FilterData>) -> &[Entry] {
    match (slot, data) {
        (Slot::Genres, Some(data)) => &data.genres,
        (Slot::Tags, Some(data)) => &data.tags,
        _ => &[],
    }
}

fn definitions(data: Option<&FilterData>) -> Vec<Filter> {
    slots(data)
        .into_iter()
        .map(|slot| definition(slot, data))
        .collect()
}

fn definition(slot: Slot, data: Option<&FilterData>) -> Filter {
    match slot {
        Slot::Genres => tri_state_group("Genres", entries_of(slot, data)),
        Slot::Tags => tri_state_group("Tags", entries_of(slot, data)),
        Slot::Type => check_box_group("Type", TYPES),
        Slot::Status => check_box_group("Status", STATUSES),
        Slot::Origin => check_box_group("Origin", ORIGINS),
        Slot::Sale => Filter::CheckBox {
            name: "On Sale".to_owned(),
            default: false,
        },
        Slot::Chapter => Filter::Text {
            name: RANGE_LABEL.to_owned(),
            default: String::new(),
        },
        Slot::Sort => Filter::Select {
            name: "Sort".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
    }
}

fn tri_state_group(name: &str, entries: &[Entry]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: entries
            .iter()
            .map(|(label, _)| Filter::TriState {
                name: label.clone(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

fn check_box_group(name: &str, options: &[(&str, &str)]) -> Filter {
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

fn query_pairs(data: Option<&FilterData>, changes: &[FilterChange]) -> Result<Pairs, SourceError> {
    let mut pairs = Pairs::new();
    for (slot, position) in slots(data).into_iter().zip(0_i32..) {
        match slot {
            Slot::Genres => tri_state_pairs(
                "genre",
                entries_of(slot, data),
                changes,
                position,
                &mut pairs,
            ),
            Slot::Tags => {
                tri_state_pairs("tag", entries_of(slot, data), changes, position, &mut pairs);
            }
            Slot::Type => check_box_pairs("type", TYPES, changes, position, &mut pairs),
            Slot::Status => check_box_pairs("status", STATUSES, changes, position, &mut pairs),
            Slot::Origin => check_box_pairs("origin", ORIGINS, changes, position, &mut pairs),
            Slot::Sale => {
                let on = last_state(changes, position, |change| change.check_box_state);
                pairs.push(("sale".to_owned(), on.unwrap_or(false).to_string()));
            }
            Slot::Chapter => {
                let text = last_state(changes, position, |change| change.text_state.clone());
                range_pairs(&text.unwrap_or_default(), &mut pairs)?;
            }
            Slot::Sort => {
                let index = last_state(changes, position, |change| change.select_state);
                let value = usize::try_from(index.unwrap_or(0))
                    .ok()
                    .and_then(|index| SORTS.get(index))
                    .ok_or_else(|| {
                        SourceError::Other(format!("Invalid select state for filter {position}"))
                    })?;
                pairs.push(("sort".to_owned(), value.1.to_owned()));
            }
        }
    }
    Ok(pairs)
}

fn last_state<T>(
    changes: &[FilterChange],
    position: i32,
    pick: impl Fn(&FilterChange) -> Option<T>,
) -> Option<T> {
    changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(pick)
        .next_back()
}

fn child_states<T: Copy>(
    changes: &[FilterChange],
    position: i32,
    len: usize,
    pick: impl Fn(&FilterChange) -> Option<T>,
    default: T,
) -> Vec<T> {
    let mut states = vec![default; len];
    for inner in changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
    {
        if let Some(state) = pick(inner)
            && let Some(slot) = usize::try_from(inner.position)
                .ok()
                .and_then(|index| states.get_mut(index))
        {
            *slot = state;
        }
    }
    states
}

fn join_checked<'a>(values: impl Iterator<Item = &'a str>) -> Option<String> {
    let values: Vec<&str> = values.collect();
    (!values.is_empty()).then(|| values.join(","))
}

fn tri_state_pairs(
    id: &str,
    entries: &[Entry],
    changes: &[FilterChange],
    position: i32,
    pairs: &mut Pairs,
) {
    let states = child_states(
        changes,
        position,
        entries.len(),
        |inner| inner.tri_state,
        TriState::Ignore,
    );
    let select = |wanted: TriState| {
        join_checked(
            entries
                .iter()
                .zip(&states)
                .filter(|(_, state)| **state == wanted)
                .map(|(entry, _)| entry.1.as_str()),
        )
    };
    if let Some(included) = select(TriState::Include) {
        pairs.push((id.to_owned(), included));
    }
    if let Some(excluded) = select(TriState::Exclude) {
        pairs.push((format!("ex{id}"), excluded));
    }
}

fn check_box_pairs(
    id: &str,
    options: &[(&str, &str)],
    changes: &[FilterChange],
    position: i32,
    pairs: &mut Pairs,
) {
    let states = child_states(
        changes,
        position,
        options.len(),
        |inner| inner.check_box_state,
        false,
    );
    let checked = options
        .iter()
        .zip(&states)
        .filter(|(_, checked)| **checked)
        .map(|(option, _)| option.1);
    if let Some(values) = join_checked(checked) {
        pairs.push((id.to_owned(), values));
    }
}

fn range_pairs(text: &str, pairs: &mut Pairs) -> Result<(), SourceError> {
    let min = is_range_min(text);
    let max = is_range_max(text);
    if !text.is_empty() && !min && !max {
        return Err(SourceError::Other("Invalid range".to_owned()));
    }
    if min {
        pairs.push(("ch_min".to_owned(), text.to_owned()));
    }
    if max {
        pairs.push(("ch_max".to_owned(), text.to_owned()));
    }
    Ok(())
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_range_min(text: &str) -> bool {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &text[digits..];
    digits > 0 && (rest.is_empty() || rest == "+" || rest.strip_prefix('-').is_some_and(all_digits))
}

fn is_range_max(text: &str) -> bool {
    let core = text.strip_suffix('-').unwrap_or(text);
    match core.split_once('-') {
        Some((low, high)) => all_digits(low) && all_digits(high),
        None => all_digits(core),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected(items: &[(&str, &str)]) -> Pairs {
        items
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn loaded() -> FilterData {
        FilterData {
            genres: vec![("Action (66)".to_owned(), "action".to_owned())],
            tags: vec![("Smut (98)".to_owned(), "smut".to_owned())],
        }
    }

    fn at(position: i32, change: FilterChange) -> FilterChange {
        FilterChange { position, ..change }
    }

    fn child(position: i32, change: FilterChange) -> FilterChange {
        FilterChange {
            group_change: Some(Box::new(FilterChange { position, ..change })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn dto_entries_skip_empty_tags_strip_emoji_and_keep_last_duplicate() {
        let dto: GenreTagListDto = serde_json::from_str(
            r#"{
                "genres": [
                    {"name": "Action ★", "slug": "action", "count": 66},
                    {"name": "Hidden", "slug": "hidden", "count": 0}
                ],
                "tags": [
                    {"name": "Smut", "slug": "smut", "count": null},
                    {"name": "Smut", "slug": "smut-2", "count": null}
                ],
                "tagTotal": 2
            }"#,
        )
        .unwrap();
        assert_eq!(
            entries(&dto.genres),
            [("Action (66)".to_owned(), "action".to_owned())]
        );
        assert_eq!(
            entries(&dto.tags),
            [("Smut".to_owned(), "smut-2".to_owned())]
        );
    }

    #[test]
    fn default_changes_still_send_sale_and_default_sort() {
        assert_eq!(
            query_pairs(None, &[]).unwrap(),
            expected(&[("sale", "false"), ("sort", "updated")])
        );
    }

    #[test]
    fn recorded_sort_change_uses_loaded_position_seven() {
        let changes = [at(
            7,
            FilterChange {
                select_state: Some(1),
                ..FilterChange::default()
            },
        )];
        assert_eq!(
            query_pairs(Some(&loaded()), &changes).unwrap(),
            expected(&[("sale", "false"), ("sort", "popular")])
        );
    }

    #[test]
    fn tri_state_checkboxes_sale_and_range_build_expected_query() {
        let changes = [
            child(
                0,
                FilterChange {
                    tri_state: Some(TriState::Include),
                    ..FilterChange::default()
                },
            ),
            at(
                2,
                child(
                    0,
                    FilterChange {
                        check_box_state: Some(true),
                        ..FilterChange::default()
                    },
                ),
            ),
            at(
                2,
                child(
                    3,
                    FilterChange {
                        check_box_state: Some(true),
                        ..FilterChange::default()
                    },
                ),
            ),
            at(
                5,
                FilterChange {
                    check_box_state: Some(true),
                    ..FilterChange::default()
                },
            ),
            at(
                6,
                FilterChange {
                    text_state: Some("10-".to_owned()),
                    ..FilterChange::default()
                },
            ),
        ];
        assert_eq!(
            query_pairs(Some(&loaded()), &changes).unwrap(),
            expected(&[
                ("genre", "action"),
                ("type", "Manhwa,Webtoon"),
                ("sale", "true"),
                ("ch_max", "10-"),
                ("sort", "updated"),
            ])
        );
    }

    #[test]
    fn range_matchers_follow_the_kotlin_regexes() {
        assert!(is_range_min("10+") && !is_range_max("10+"));
        assert!(is_range_min("10-20") && is_range_max("10-20"));
        assert!(!is_range_min("5-") && is_range_max("5-"));
        let mut pairs = Pairs::new();
        assert!(range_pairs("abc", &mut pairs).is_err());
    }
}
