use ext_common::api::{ContentAccess, ExtraInfo, SChapter, SManga};

use crate::dto::{Comic, ComicSummary, Episode, Volume};
use crate::markdown::{MarkdownDescription, html_to_markdown};

const STATUS_COMPLETED: i32 = 2;
const STATUS_UNKNOWN: i32 = 0;
const TRIAL_SCANLATOR: &str = "試し読み";
const DEFAULT_VOLUME_NAME: &str = "1巻";

pub(crate) fn summary_to_smanga(summary: &ComicSummary) -> SManga {
    SManga {
        url: summary.url.clone(),
        title: Some(summary.title.clone()),
        thumbnail_url: summary.thumbnail.clone(),
        author: summary.author.clone(),
        genre: summary.genre.clone(),
        ..SManga::default()
    }
}

pub(crate) fn apply_details(comic: &Comic, manga: &mut SManga) {
    manga.title = Some(comic.name.clone());
    manga.thumbnail_url.clone_from(&comic.cover_image_url);
    manga.author = author_names(comic);
    manga.genre = crate::dto::merge_genres(&comic.genre.data, &comic.tag.data);
    manga.status = if comic.tag.data.iter().any(|tag| tag.name == "完結") {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    };
    manga.description = description(comic);
    let mut extra_info = Vec::new();
    if let Some(name) = comic
        .publisher
        .as_ref()
        .map(|publisher| publisher.name.trim())
        .filter(|name| !name.is_empty())
    {
        extra_info.push(ExtraInfo {
            label: "出版社".to_owned(),
            value: name.to_owned(),
        });
    }
    if let Some(copyright) = comic
        .copyright
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        extra_info.push(ExtraInfo {
            label: "著作権".to_owned(),
            value: copyright.to_owned(),
        });
    }
    manga.extra_info = extra_info;
}

fn author_names(comic: &Comic) -> Option<String> {
    let joined = comic
        .author
        .data
        .iter()
        .map(|author| author.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn description(comic: &Comic) -> Option<String> {
    let mut builder = MarkdownDescription::default();
    builder.description(
        comic
            .description
            .as_deref()
            .and_then(html_to_markdown)
            .as_deref(),
    );
    builder.build()
}

pub(crate) fn episode_to_schapter(episode: &Episode, title_id: &str) -> SChapter {
    SChapter {
        url: format!("{title_id}/chapter/{}", episode.hash_id),
        name: episode.name.clone(),
        content_access: if episode.is_locked() {
            ContentAccess::Locked
        } else {
            ContentAccess::Open
        },
        ..SChapter::default()
    }
}

pub(crate) fn volume_to_schapter(
    volume: &Volume,
    title_id: &str,
    title_name: Option<&str>,
) -> SChapter {
    let volume_name = if title_name == Some(volume.name.as_str()) {
        DEFAULT_VOLUME_NAME
    } else {
        volume.name.as_str()
    };
    SChapter {
        url: format!("{title_id}/volume/{}", volume.hash_id),
        name: volume_name.to_owned(),
        scanlator: volume.is_trial().then(|| TRIAL_SCANLATOR.to_owned()),
        content_access: if volume.is_locked() && !volume.is_trial() {
            ContentAccess::Locked
        } else {
            ContentAccess::Open
        },
        ..SChapter::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn marks_locked_episodes_with_content_access() {
        let locked: Episode = serde_json::from_value(json!({
            "hash_id": "h",
            "name": "ep",
            "viewable_type": "paid",
            "is_bought": false,
        }))
        .expect("episode");
        let built = episode_to_schapter(&locked, "title");
        assert_eq!(built.url, "title/chapter/h");
        assert_eq!(built.name, "ep");
        assert_eq!(built.content_access, ContentAccess::Locked);

        let free: Episode = serde_json::from_value(json!({
            "hash_id": "h",
            "name": "ep",
            "viewable_type": "free",
            "is_bought": false,
        }))
        .expect("episode");
        let built_free = episode_to_schapter(&free, "title");
        assert_eq!(built_free.name, "ep");
        assert_eq!(built_free.content_access, ContentAccess::Open);
    }

    #[test]
    fn names_trial_volumes_after_the_volume_or_the_default() {
        let volume: Volume = serde_json::from_value(json!({
            "hash_id": "v",
            "name": "夜行",
            "viewable_type": "paid",
            "is_bought": false,
            "is_allow_trial": true,
        }))
        .expect("volume");
        let built = volume_to_schapter(&volume, "title", Some("夜行"));
        assert_eq!(built.name, "1巻");
        assert_eq!(built.scanlator.as_deref(), Some("試し読み"));
        assert_eq!(built.content_access, ContentAccess::Open);

        let locked: Volume = serde_json::from_value(json!({
            "hash_id": "v",
            "name": "2巻",
            "viewable_type": "paid",
            "is_bought": false,
            "is_allow_trial": false,
        }))
        .expect("volume");
        let built = volume_to_schapter(&locked, "title", Some("夜行"));
        assert_eq!(built.name, "2巻");
        assert_eq!(built.scanlator, None);
        assert_eq!(built.content_access, ContentAccess::Locked);
    }

    #[test]
    fn builds_the_description_and_extra_info_from_the_comic_fields() {
        let comic: Comic = serde_json::from_value(json!({
            "name": "夜行",
            "description": "一行目<br>二行目",
            "copyright": "© 2026",
            "author": {"data": [{"name": "コナガイヌ"}]},
            "tag": {"data": [{"name": "完結"}]},
            "genre": {"data": [{"name": "青年マンガ"}]},
            "publisher": {"name": "レジンコミックス"},
        }))
        .expect("comic");
        let mut manga = SManga::default();
        apply_details(&comic, &mut manga);
        assert_eq!(manga.description.as_deref(), Some("一行目\n二行目"));
        assert_eq!(
            manga.extra_info,
            vec![
                ExtraInfo {
                    label: "出版社".to_owned(),
                    value: "レジンコミックス".to_owned(),
                },
                ExtraInfo {
                    label: "著作権".to_owned(),
                    value: "© 2026".to_owned(),
                },
            ]
        );
        assert_eq!(manga.genre.as_deref(), Some("青年マンガ, 完結"));
        assert_eq!(manga.author.as_deref(), Some("コナガイヌ"));
        assert_eq!(manga.status, STATUS_COMPLETED);
    }
}
