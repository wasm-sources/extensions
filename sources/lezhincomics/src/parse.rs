use ext_common::api::{SChapter, SManga};

use crate::dto::{Comic, ComicSummary, Episode, Volume};
use crate::markdown::{MarkdownDescription, html_to_markdown};

const STATUS_COMPLETED: i32 = 2;
const STATUS_UNKNOWN: i32 = 0;
const LOCK_MARK: &str = "🔒";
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
    builder.field(
        "出版社",
        comic
            .publisher
            .as_ref()
            .map(|publisher| publisher.name.as_str()),
    );
    builder.field("著作権", comic.copyright.as_deref());
    builder.build()
}

pub(crate) fn episode_to_schapter(episode: &Episode, title_id: &str) -> SChapter {
    let name = if episode.is_locked() {
        format!("{LOCK_MARK} {}", episode.name)
    } else {
        episode.name.clone()
    };
    SChapter {
        url: format!("{title_id}/chapter/{}", episode.hash_id),
        name,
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
    let name = if volume.is_locked() && !volume.is_trial() {
        format!("{LOCK_MARK} {volume_name}")
    } else {
        volume_name.to_owned()
    };
    SChapter {
        url: format!("{title_id}/volume/{}", volume.hash_id),
        name,
        scanlator: volume.is_trial().then(|| TRIAL_SCANLATOR.to_owned()),
        ..SChapter::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn marks_locked_episodes_with_a_lock() {
        let locked: Episode = serde_json::from_value(json!({
            "hash_id": "h",
            "name": "ep",
            "viewable_type": "paid",
            "is_bought": false,
        }))
        .expect("episode");
        let built = episode_to_schapter(&locked, "title");
        assert_eq!(built.url, "title/chapter/h");
        assert_eq!(built.name, "🔒 ep");

        let free: Episode = serde_json::from_value(json!({
            "hash_id": "h",
            "name": "ep",
            "viewable_type": "free",
            "is_bought": false,
        }))
        .expect("episode");
        assert_eq!(episode_to_schapter(&free, "title").name, "ep");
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

        let locked: Volume = serde_json::from_value(json!({
            "hash_id": "v",
            "name": "2巻",
            "viewable_type": "paid",
            "is_bought": false,
            "is_allow_trial": false,
        }))
        .expect("volume");
        let built = volume_to_schapter(&locked, "title", Some("夜行"));
        assert_eq!(built.name, "🔒 2巻");
        assert_eq!(built.scanlator, None);
    }

    #[test]
    fn builds_the_description_from_the_comic_fields() {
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
        assert_eq!(
            manga.description.as_deref(),
            Some("一行目\n二行目\n\n**出版社:** レジンコミックス · **著作権:** © 2026")
        );
        assert_eq!(manga.genre.as_deref(), Some("青年マンガ, 完結"));
        assert_eq!(manga.author.as_deref(), Some("コナガイヌ"));
        assert_eq!(manga.status, STATUS_COMPLETED);
    }
}
