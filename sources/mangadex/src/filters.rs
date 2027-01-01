use std::collections::HashMap;

use chrono::{DateTime, Duration, Timelike};
use ext_common::api::{Filter, FilterChange, SortSelection, TriState};
use url::Url;

use crate::i18n::Intl;
use crate::prefs::ALL_CONTENT_RATINGS;

pub(crate) const ALL_LANGUAGES: &str = "all";

pub(crate) struct Tag {
    pub id: &'static str,
    pub name: String,
}

const ORIGINAL_LANG_OPTIONS: &[(&str, &[&str])] = &[
    ("japanese", &["ja"]),
    ("chinese", &["zh-hk", "zh"]),
    ("korean", &["ko"]),
];

const DEMOGRAPHICS: &[&str] = &["none", "shounen", "shoujo", "seinen", "josei"];
const STATUSES: &[&str] = &["ongoing", "completed", "hiatus", "cancelled"];

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("sort_alphabetic", "title"),
    ("sort_chapter_uploaded_at", "latestUploadedChapter"),
    ("sort_number_of_follows", "followedCount"),
    ("sort_content_created_at", "createdAt"),
    ("sort_content_info_updated_at", "updatedAt"),
    ("sort_relevance", "relevance"),
    ("sort_year", "year"),
    ("sort_rating", "rating"),
];

const CREATED_WITHIN_OPTIONS: &[(&str, i64)] = &[
    ("created_at_any", 0),
    ("created_at_day", 1),
    ("created_at_week", 7),
    ("created_at_month", 30),
    ("created_at_year", 365),
];

const CONTENT_TAGS: &[(&str, &str)] = &[
    ("b29d6a3d-1569-4e7a-8caf-7557bc92cd5d", "content_gore"),
    (
        "97893a4c-12af-4dac-b6be-0dffb353568e",
        "content_sexual_violence",
    ),
];

const FORMAT_TAGS: &[(&str, &str)] = &[
    ("b11fda93-8f1d-4bef-b2ed-8803d3733170", "format_yonkoma"),
    ("f4122d1c-3b44-44d0-9936-ff7502c39ad3", "format_adaptation"),
    ("51d83883-4103-437c-b4b1-731cb73d786c", "format_anthology"),
    (
        "0a39b5a1-b235-4886-a747-1d05d216532d",
        "format_award_winning",
    ),
    ("b13b2a48-c720-44a9-9c77-39c9979373fb", "format_doujinshi"),
    ("7b2ce280-79ef-4c09-9b58-12b7c23a9b78", "format_fan_colored"),
    ("f5ba408b-0e7a-484d-8d49-4e9125ac96de", "format_full_color"),
    ("3e2b8dae-350e-4ab8-a8ce-016e844b9f0d", "format_long_strip"),
    (
        "320831a8-4026-470b-94f6-8353740e6f04",
        "format_official_colored",
    ),
    ("0234a31e-a729-4e28-9d6a-3f87c4966b9e", "format_oneshot"),
    (
        "891cf039-b895-47f0-9229-bef4c96eccd4",
        "format_user_created",
    ),
    ("e197df38-d0e7-43b5-9b09-2842d0c326dd", "format_web_comic"),
];

const GENRE_TAGS: &[(&str, &str)] = &[
    ("391b0423-d847-456f-aff0-8b0cfc03066b", "genre_action"),
    ("87cc87cd-a395-47af-b27a-93258283bbc6", "genre_adventure"),
    ("5920b825-4181-4a17-beeb-9918b0ff7a30", "genre_boys_love"),
    ("4d32cc48-9f00-4cca-9b5a-a839f0764984", "genre_comedy"),
    ("5ca48985-9a9d-4bd8-be29-80dc0303db72", "genre_crime"),
    ("b9af3a63-f058-46de-a9a0-e0c13906197a", "genre_drama"),
    ("cdc58593-87dd-415e-bbc0-2ec27bf404cc", "genre_fantasy"),
    ("a3c67850-4684-404e-9b7f-c69850ee5da6", "genre_girls_love"),
    ("33771934-028e-4cb3-8744-691e866a923e", "genre_historical"),
    ("cdad7e68-1419-41dd-bdce-27753074a640", "genre_horror"),
    ("ace04997-f6bd-436e-b261-779182193d3d", "genre_isekai"),
    (
        "81c836c9-914a-4eca-981a-560dad663e73",
        "genre_magical_girls",
    ),
    ("50880a9d-5440-4732-9afb-8f457127e836", "genre_mecha"),
    ("c8cbe35b-1b2b-4a3f-9c37-db84c4514856", "genre_medical"),
    ("ee968100-4191-4968-93d3-f82d72be7e46", "genre_mystery"),
    (
        "b1e97889-25b4-4258-b28b-cd7f4d28ea9b",
        "genre_philosophical",
    ),
    ("423e2eae-a7a2-4a8b-ac03-a8351462d71d", "genre_romance"),
    ("256c8bd9-4904-4360-bf4f-508a76d67183", "genre_sci_fi"),
    (
        "e5301a23-ebd9-49dd-a0cb-2add944c7fe9",
        "genre_slice_of_life",
    ),
    ("69964a64-2f90-4d33-beeb-f3ed2875eb4c", "genre_sports"),
    ("7064a261-a137-4d3a-8848-2d385de3a99c", "genre_superhero"),
    ("07251805-a27e-4d59-b488-f0bfbec15168", "genre_thriller"),
    ("f8f62932-27da-4fe4-8ee1-6779a8c5edba", "genre_tragedy"),
    ("acc803a4-c95a-4c22-86fc-eb6b582d82a2", "genre_wuxia"),
];

const THEME_TAGS: &[(&str, &str)] = &[
    ("e64f6742-c834-471d-8d72-dd51fc02b835", "theme_aliens"),
    ("3de8c75d-8ee3-48ff-98ee-e20a65c86451", "theme_animals"),
    ("ea2bc92d-1c26-4930-9b7c-d5c0dc1b6869", "theme_cooking"),
    (
        "9ab53f92-3eed-4e9b-903a-917c86035ee3",
        "theme_crossdressing",
    ),
    ("da2d50ca-3018-4cc0-ac7a-6b7d472a29ea", "theme_delinquents"),
    ("39730448-9a5f-48a2-85b0-a70db87b1233", "theme_demons"),
    ("2bd2e8d0-f146-434a-9b51-fc9ff2c5fe6a", "theme_gender_swap"),
    ("3bb26d85-09d5-4d2e-880c-c34b974339e9", "theme_ghosts"),
    ("fad12b5e-68ba-460e-b933-9ae8318f5b65", "theme_gyaru"),
    ("aafb99c1-7f60-43fa-b75f-fc9502ce29c7", "theme_harem"),
    ("5bd0e105-4481-44ca-b6e7-7544da56b1a3", "theme_incest"),
    ("2d1f5d56-a1e5-4d0d-a961-2193588b08ec", "theme_loli"),
    ("85daba54-a71c-4554-8a28-9901a8b0afad", "theme_mafia"),
    ("a1f53773-c69a-4ce5-8cab-fffcd90b1565", "theme_magic"),
    ("cb562697-929f-4d28-9d66-6d3995bf2592", "theme_mahjong"),
    ("799c202e-7daa-44eb-9cf7-8a3c0441531e", "theme_martial_arts"),
    ("ac72833b-c4e9-4878-b9db-6c8a4a99444a", "theme_military"),
    (
        "dd1f77c5-dea9-4e2b-97ae-224af09caf99",
        "theme_monster_girls",
    ),
    ("36fd93ea-e8b8-445e-b836-358f02b3d33d", "theme_monsters"),
    ("f42fbf9e-188a-447b-9fdc-f19dc1e4d685", "theme_music"),
    ("489dd859-9b61-4c37-af75-5b18e88daafc", "theme_ninja"),
    (
        "92d6d951-ca5e-429c-ac78-451071cbf064",
        "theme_office_workers",
    ),
    ("df33b754-73a3-4c54-80e6-1a74a8058539", "theme_police"),
    (
        "9467335a-1b83-4497-9231-765337a00b96",
        "theme_post_apocalyptic",
    ),
    (
        "3b60b75c-a2d7-4860-ab56-05f391bb889c",
        "theme_psychological",
    ),
    (
        "0bc90acb-ccc1-44ca-a34a-b9f3a73259d0",
        "theme_reincarnation",
    ),
    (
        "65761a2a-415e-47f3-bef2-a9dababba7a6",
        "theme_reverse_harem",
    ),
    ("81183756-1453-4c81-aa9e-f6e1b63be016", "theme_samurai"),
    ("caaa44eb-cd40-4177-b930-79d3ef2afe87", "theme_school_life"),
    ("ddefd648-5140-4e5f-ba18-4eca4071d19b", "theme_shota"),
    ("eabc5b4c-6aff-42f3-b657-3e90cbd00b75", "theme_supernatural"),
    ("5fff9cde-849c-4d78-aab0-0d52b2ee1d25", "theme_survival"),
    ("292e862b-2d17-4062-90a2-0356caa4ae27", "theme_time_travel"),
    (
        "31932a7e-5b8e-49a6-9f12-2afa39dc544c",
        "theme_traditional_games",
    ),
    ("d7d1730f-6eb0-4ba6-9437-602cac38664c", "theme_vampires"),
    ("9438db5a-7e2a-4ac0-b39e-e0d95a34b8a8", "theme_video_games"),
    ("d14322ac-4d6f-4e9b-afd9-629d5f4d8a41", "theme_villainess"),
    (
        "8c86611e-fab7-4986-9dec-d1a2f44acdd5",
        "theme_virtual_reality",
    ),
    ("631ef465-9aba-4afb-b0fc-ea10efe274a8", "theme_zombies"),
];

fn build_tags(raw: &[(&'static str, &str)], intl: &Intl) -> Vec<Tag> {
    let mut tags: Vec<Tag> = raw
        .iter()
        .map(|(id, key)| Tag {
            id,
            name: intl.get(key),
        })
        .collect();
    if !intl.is_english() {
        tags.sort_by_key(|a| a.name.to_lowercase());
    }
    tags
}

#[must_use]
pub(crate) fn tag_name_map(intl: &Intl) -> HashMap<&'static str, String> {
    [CONTENT_TAGS, FORMAT_TAGS, GENRE_TAGS, THEME_TAGS]
        .into_iter()
        .flat_map(|list| build_tags(list, intl))
        .map(|tag| (tag.id, tag.name))
        .collect()
}

#[must_use]
pub(crate) fn create_filter_list(
    intl: &Intl,
    original_languages: &[String],
    content_ratings: &[&str],
) -> Vec<Filter> {
    vec![
        Filter::Text {
            name: intl.get("author_filter"),
            default: String::new(),
        },
        Filter::CheckBox {
            name: intl.get("has_available_chapters"),
            default: false,
        },
        Filter::Group {
            name: intl.get("original_language"),
            filters: ORIGINAL_LANG_OPTIONS
                .iter()
                .map(|(name, codes)| {
                    let last = codes.last().copied().unwrap_or_default();
                    let display = intl.language_display_name(last);
                    Filter::CheckBox {
                        name: intl
                            .format_str(&format!("original_language_filter_{name}"), &display),
                        default: original_languages.iter().any(|lang| lang == last),
                    }
                })
                .collect(),
        },
        checkbox_group(
            intl.get("content_rating"),
            ALL_CONTENT_RATINGS
                .iter()
                .map(|rating| {
                    (
                        intl.get(&format!("content_rating_{rating}")),
                        content_ratings.contains(rating),
                    )
                })
                .collect(),
        ),
        checkbox_group(
            intl.get("publication_demographic"),
            DEMOGRAPHICS
                .iter()
                .map(|demo| (intl.get(&format!("publication_demographic_{demo}")), false))
                .collect(),
        ),
        checkbox_group(
            intl.get("status"),
            STATUSES
                .iter()
                .map(|status| (intl.get(&format!("status_{status}")), false))
                .collect(),
        ),
        Filter::Sort {
            name: intl.get("sort"),
            values: SORT_OPTIONS.iter().map(|(key, _)| intl.get(key)).collect(),
            default: Some(SortSelection {
                index: 5,
                ascending: false,
            }),
        },
        Filter::Select {
            name: intl.get("created_at"),
            values: CREATED_WITHIN_OPTIONS
                .iter()
                .map(|(key, _)| intl.get(key))
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: intl.get("tags_mode"),
            filters: vec![
                Filter::Select {
                    name: intl.get("included_tags_mode"),
                    values: vec![intl.get("mode_and"), intl.get("mode_or")],
                    default: 0,
                },
                Filter::Select {
                    name: intl.get("excluded_tags_mode"),
                    values: vec![intl.get("mode_and"), intl.get("mode_or")],
                    default: 1,
                },
            ],
        },
        tag_group(intl.get("content"), &build_tags(CONTENT_TAGS, intl)),
        tag_group(intl.get("format"), &build_tags(FORMAT_TAGS, intl)),
        tag_group(intl.get("genre"), &build_tags(GENRE_TAGS, intl)),
        tag_group(intl.get("theme"), &build_tags(THEME_TAGS, intl)),
    ]
}

fn checkbox_group(name: String, items: Vec<(String, bool)>) -> Filter {
    Filter::Group {
        name,
        filters: items
            .into_iter()
            .map(|(label, default)| Filter::CheckBox {
                name: label,
                default,
            })
            .collect(),
    }
}

fn tag_group(name: String, tags: &[Tag]) -> Filter {
    Filter::Group {
        name,
        filters: tags
            .iter()
            .map(|tag| Filter::TriState {
                name: tag.name.clone(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

#[must_use]
pub(crate) fn author_filter_text(filters: &[FilterChange]) -> Option<String> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.text_state.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

struct FilterState {
    has_available: bool,
    orig_lang: Vec<bool>,
    ratings: Vec<bool>,
    demographics: Vec<bool>,
    statuses: Vec<bool>,
    sort: Option<SortSelection>,
    created_within: i32,
    included_mode: i32,
    excluded_mode: i32,
    tag_groups: [Vec<Tag>; 4],
    tag_states: [Vec<TriState>; 4],
}

impl FilterState {
    fn from_changes(
        filters: &[FilterChange],
        intl: &Intl,
        original_languages: &[String],
        content_ratings: &[&str],
    ) -> Self {
        let tag_groups = [
            build_tags(CONTENT_TAGS, intl),
            build_tags(FORMAT_TAGS, intl),
            build_tags(GENRE_TAGS, intl),
            build_tags(THEME_TAGS, intl),
        ];
        let tag_states = [
            vec![TriState::Ignore; tag_groups[0].len()],
            vec![TriState::Ignore; tag_groups[1].len()],
            vec![TriState::Ignore; tag_groups[2].len()],
            vec![TriState::Ignore; tag_groups[3].len()],
        ];
        let mut state = Self {
            has_available: false,
            orig_lang: ORIGINAL_LANG_OPTIONS
                .iter()
                .map(|(_, codes)| {
                    let last = codes.last().copied().unwrap_or_default();
                    original_languages.iter().any(|lang| lang == last)
                })
                .collect(),
            ratings: ALL_CONTENT_RATINGS
                .iter()
                .map(|rating| content_ratings.contains(rating))
                .collect(),
            demographics: vec![false; DEMOGRAPHICS.len()],
            statuses: vec![false; STATUSES.len()],
            sort: Some(SortSelection {
                index: 5,
                ascending: false,
            }),
            created_within: 0,
            included_mode: 0,
            excluded_mode: 1,
            tag_groups,
            tag_states,
        };
        for change in filters {
            state.apply_change(change);
        }
        state
    }

    fn apply_change(&mut self, change: &FilterChange) {
        match change.position {
            1 => {
                if let Some(val) = change.check_box_state {
                    self.has_available = val;
                }
            }
            2 => apply_group_checkbox(change, &mut self.orig_lang),
            3 => apply_group_checkbox(change, &mut self.ratings),
            4 => apply_group_checkbox(change, &mut self.demographics),
            5 => apply_group_checkbox(change, &mut self.statuses),
            6 if change.sort_state.is_some() => self.sort = change.sort_state,
            7 => {
                if let Some(val) = change.select_state {
                    self.created_within = val;
                }
            }
            8 => {
                if let Some(sub) = &change.group_change
                    && let Some(val) = sub.select_state
                {
                    if sub.position == 0 {
                        self.included_mode = val;
                    } else if sub.position == 1 {
                        self.excluded_mode = val;
                    }
                }
            }
            9..=12 => {
                if let Ok(group_idx) = usize::try_from(change.position - 9)
                    && let Some(sub) = &change.group_change
                    && let Some(tri) = sub.tri_state
                    && let Ok(idx) = usize::try_from(sub.position)
                    && let Some(slot) = self
                        .tag_states
                        .get_mut(group_idx)
                        .and_then(|group| group.get_mut(idx))
                {
                    *slot = tri;
                }
            }
            _ => {}
        }
    }

    fn append_to_url(&self, url: &mut Url, dex_lang: &str, now_ms: i64) {
        let mut pairs = url.query_pairs_mut();
        if self.has_available {
            pairs.append_pair("hasAvailableChapters", "true");
            if dex_lang != ALL_LANGUAGES {
                pairs.append_pair("availableTranslatedLanguage[]", dex_lang);
            }
        }
        for ((_, codes), enabled) in ORIGINAL_LANG_OPTIONS.iter().zip(&self.orig_lang) {
            if *enabled {
                for code in *codes {
                    pairs.append_pair("originalLanguage[]", code);
                }
            }
        }
        for (rating, enabled) in ALL_CONTENT_RATINGS.iter().zip(&self.ratings) {
            if *enabled {
                pairs.append_pair("contentRating[]", rating);
            }
        }
        for (demo, enabled) in DEMOGRAPHICS.iter().zip(&self.demographics) {
            if *enabled {
                pairs.append_pair("publicationDemographic[]", demo);
            }
        }
        for (status, enabled) in STATUSES.iter().zip(&self.statuses) {
            if *enabled {
                pairs.append_pair("status[]", status);
            }
        }
        if let Some(selection) = self.sort
            && let Ok(idx) = usize::try_from(selection.index)
            && let Some((_, param)) = SORT_OPTIONS.get(idx)
        {
            let dir = if selection.ascending { "asc" } else { "desc" };
            pairs.append_pair(&format!("order[{param}]"), dir);
        }
        if let Ok(idx) = usize::try_from(self.created_within)
            && let Some((_, days)) = CREATED_WITHIN_OPTIONS.get(idx)
            && *days > 0
            && let Some(now) = DateTime::from_timestamp_millis(now_ms)
        {
            let since = (now - Duration::days(*days))
                .with_minute(0)
                .and_then(|dt| dt.with_second(0))
                .and_then(|dt| dt.with_nanosecond(0))
                .unwrap_or_else(|| now - Duration::days(*days));
            pairs.append_pair(
                "createdAtSince",
                &since.format("%Y-%m-%dT%H:%M:%S").to_string(),
            );
        }
        pairs.append_pair(
            "includedTagsMode",
            if self.included_mode == 0 { "AND" } else { "OR" },
        );
        pairs.append_pair(
            "excludedTagsMode",
            if self.excluded_mode == 0 { "AND" } else { "OR" },
        );
        for (tags, states) in self.tag_groups.iter().zip(&self.tag_states) {
            for (tag, state) in tags.iter().zip(states) {
                match state {
                    TriState::Include => {
                        pairs.append_pair("includedTags[]", tag.id);
                    }
                    TriState::Exclude => {
                        pairs.append_pair("excludedTags[]", tag.id);
                    }
                    TriState::Ignore => {}
                }
            }
        }
    }
}

pub(crate) fn apply_filters(
    url: &mut Url,
    filters: &[FilterChange],
    dex_lang: &str,
    intl: &Intl,
    original_languages: &[String],
    content_ratings: &[&str],
    now_ms: i64,
) {
    let state = FilterState::from_changes(filters, intl, original_languages, content_ratings);
    state.append_to_url(url, dex_lang, now_ms);
}

fn apply_group_checkbox(change: &FilterChange, states: &mut [bool]) {
    if let Some(sub) = &change.group_change
        && let Some(val) = sub.check_box_state
        && let Ok(idx) = usize::try_from(sub.position)
        && let Some(slot) = states.get_mut(idx)
    {
        *slot = val;
    }
}
