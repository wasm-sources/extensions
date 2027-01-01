use crate::{BASE, ReiManga, error, manga::Entry};
use ext_common::api::{
    Filter, FilterChange, MangasPage, Preference, SortSelection, SourceError, TriState,
};
use serde::Deserialize;
use url::Url;

const SORTS: [(&str, &str); 5] = [
    ("Latest Update", "latest"),
    ("Newest", "newest"),
    ("Most Viewed", "viewed"),
    ("Top Rated", "scored"),
    ("Title A-Z", "title"),
];

#[derive(Deserialize)]
struct Listing {
    #[serde(alias = "initialData")]
    data: Vec<Entry>,
    pagination: Pagination,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    current_page: i32,
    total_pages: i32,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
    slug: String,
}

#[derive(Deserialize)]
pub(crate) struct Tags {
    genres: Vec<Tag>,
    tags: Vec<Tag>,
}

impl Tag {
    fn state(&self, excluded: &[String]) -> TriState {
        if excluded.contains(&self.slug) {
            TriState::Exclude
        } else {
            TriState::Ignore
        }
    }
}

impl Tags {
    fn apply(&self, url: &mut Url, changes: &[FilterChange], excluded: &[String]) {
        let mut exclude = vec![];
        for (position, key, tags) in [(2, "genre", &self.genres), (3, "tag", &self.tags)] {
            let mut states: Vec<_> = tags.iter().map(|tag| tag.state(excluded)).collect();
            for change in changes
                .iter()
                .filter(|c| c.position == position)
                .filter_map(|c| c.group_change.as_deref())
            {
                if let Ok(index) = usize::try_from(change.position)
                    && let Some(slot) = states.get_mut(index)
                    && let Some(state) = change.tri_state
                {
                    *slot = state;
                }
            }
            let mut include = vec![];
            for (tag, state) in tags.iter().zip(states) {
                match state {
                    TriState::Include => include.push(tag.slug.as_str()),
                    TriState::Exclude => exclude.push(tag.slug.as_str()),
                    TriState::Ignore => {}
                }
            }
            if !include.is_empty() {
                url.query_pairs_mut().append_pair(key, &include.join(","));
            }
        }
        if !exclude.is_empty() {
            url.query_pairs_mut()
                .append_pair("excludeGenres", &exclude.join(","));
        }
    }
}

impl ReiManga {
    async fn load_tags(&self) -> Result<&Tags, SourceError> {
        self.tags
            .get_or_try_init(|| async {
                let mut data = self
                    .rsc::<Tags>(&format!("{BASE}/advanced-search"), |v| {
                        v["genres"].is_array() && v["tags"].is_array()
                    })
                    .await?
                    .ok_or_else(|| error("Failed to extract tags"))?;
                for list in [&mut data.genres, &mut data.tags] {
                    list.sort_by(|a, b| a.name.cmp(&b.name));
                }
                Ok(data)
            })
            .await
    }

    pub(super) async fn filter_list(&self) -> Vec<Filter> {
        let mut filters = vec![
            Filter::Sort {
                name: "Sort".into(),
                values: SORTS.iter().map(|(label, _)| (*label).into()).collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: "Status".into(),
                values: ["All", "Ongoing", "Completed"].map(String::from).into(),
                default: 0,
            },
        ];
        if let Some(data) = self.tags.get() {
            let excluded = self.excluded.lock().await;
            for (name, tags) in [("Genres", &data.genres), ("Tags", &data.tags)] {
                filters.push(Filter::Group {
                    name: name.into(),
                    filters: tags
                        .iter()
                        .map(|tag| Filter::TriState {
                            name: tag.name.clone(),
                            default: tag.state(&excluded),
                        })
                        .collect(),
                });
            }
        } else {
            let _preload = self.load_tags().await;
            filters.extend([
                Filter::Separator {
                    name: String::new(),
                },
                Filter::Header {
                    name: "Tap 'Reset' to load filters".into(),
                },
            ]);
        }
        filters
    }

    pub(super) async fn preference(&self) -> Preference {
        let mut tags: Vec<_> = self
            .load_tags()
            .await
            .into_iter()
            .flat_map(|data| data.genres.iter().chain(&data.tags))
            .collect();
        tags.sort_by(|a, b| a.name.cmp(&b.name));
        let selected = self.excluded.lock().await.clone();
        let summary = if selected.is_empty() {
            "None".into()
        } else {
            selected
                .iter()
                .map(|s| {
                    tags.iter()
                        .find(|t| &t.slug == s)
                        .map_or(s.as_str(), |t| &t.name)
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        Preference::MultiSelectListPreference {
            key: Some("pref_exclude_tag".into()),
            title: Some("Exclude Tags from Browse".into()),
            summary: Some(summary),
            visible: true,
            enabled: !tags.is_empty(),
            current_value: Some(selected),
            default: Some(vec![]),
            dialog_title: None,
            dialog_message: None,
            entries: tags.iter().map(|t| t.name.clone()).collect(),
            entry_values: tags.iter().map(|t| t.slug.clone()).collect(),
        }
    }

    pub(super) async fn browse(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
        default_sort: i32,
    ) -> Result<MangasPage, SourceError> {
        let sort = changes
            .iter()
            .find(|c| c.position == 0)
            .and_then(|c| c.sort_state)
            .unwrap_or(SortSelection {
                index: default_sort,
                ascending: false,
            });
        let key = usize::try_from(sort.index)
            .ok()
            .and_then(|i| SORTS.get(i))
            .map_or("latest", |s| s.1);
        let mut url = Url::parse(&format!("{BASE}/api/manga")).map_err(|e| error(e.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("page", &page.to_string())
                .append_pair("limit", "24");
            if !query.trim().is_empty() {
                pairs.append_pair("search", query.trim());
            }
            pairs
                .append_pair("sort", key)
                .append_pair("order", if sort.ascending { "asc" } else { "desc" });
            match changes
                .iter()
                .find(|c| c.position == 1)
                .and_then(|c| c.select_state)
            {
                Some(1) => {
                    pairs.append_pair("status", "ongoing");
                }
                Some(2) => {
                    pairs.append_pair("status", "completed");
                }
                _ => {}
            }
        }
        let excluded = self.excluded.lock().await.clone();
        if !excluded.is_empty() || changes.iter().any(|c| c.group_change.is_some()) {
            self.load_tags().await?.apply(&mut url, changes, &excluded);
        }
        let data: Listing = self.get(url.as_str().replace('+', "%20")).await?;
        Ok(MangasPage {
            mangas: data.data.into_iter().map(Entry::summary).collect(),
            has_next_page: data.pagination.current_page < data.pagination.total_pages,
        })
    }
}
