mod dto;
mod flight;
mod markdown;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ConvexResponse, EpisodeDto, FanficCardDto, FanficListDto, FanficPageDto, SearchResultsDto,
};
use crate::markdown::Builder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.fanon.co";
const API_URL: &str = "https://api.convex.fanon.co/api";
const MEDIA_URL: &str = "https://media.aws.fanon.co/images/view";
const MEDIA_HOST: &str = "media.aws.fanon.co";
const PAGE_SIZE: i32 = 24;
const COMIC: &str = "FANCOMIC";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PAGE_KEYS: &[&str] = &["fanfic", "episodes"];

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

static NEXT_CURSOR: LazyLock<Mutex<Option<(String, Value)>>> = LazyLock::new(|| Mutex::new(None));

pub struct Fanon {
    info: SourceInfo,
    net: Net,
    now: Clock,
    grants: Mutex<HashMap<String, i64>>,
}

impl Fanon {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 8_108_607_646_357_975_667,
                name: "Fanon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Fanon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            grants: Mutex::new(HashMap::new()),
        }
    }

    fn stored_cursor(key: &str) -> Option<Value> {
        let guard = NEXT_CURSOR.lock().ok()?;
        guard
            .as_ref()
            .filter(|(stored, _)| stored == key)
            .map(|(_, cursor)| cursor.clone())
    }

    fn store_cursor(key: String, cursor: Option<Value>) {
        if let Ok(mut guard) = NEXT_CURSOR.lock() {
            *guard = cursor.map(|cursor| (key, cursor));
        }
    }

    async fn convex<T: DeserializeOwned>(
        &self,
        kind: &str,
        path: &str,
        args: &str,
    ) -> Result<T, SourceError> {
        let body = format!(
            "{{\"path\":{},\"args\":{args},\"format\":\"json\"}}",
            json_string(path)
        );
        let request = Request::post(format!("{API_URL}/{kind}"), body.into_bytes())
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let parsed: ConvexResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse convex response: {error}")))?;
        let ("success", Some(value)) = (parsed.status.as_str(), parsed.value) else {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        };
        serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("parse convex value: {error}")))
    }

    async fn get_fanfic_page(&self, url: &str) -> Result<FanficPageDto, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("Accept", "text/html,application/xhtml+xml"))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let payloads = flight::extract_document(&doc);
        let found = payloads.find(&flight::has_keys(PAGE_KEYS));
        match found.map(serde_json::from_value::<FanficPageDto>) {
            Some(Ok(data)) => Ok(data),
            _ => Err(SourceError::Other(
                "Series data not found on the page".to_owned(),
            )),
        }
    }

    async fn get_fanfics(
        &self,
        page: i32,
        sort_by: &str,
        fandom_id: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let key = format!("{sort_by}:{}", fandom_id.unwrap_or("null"));
        let mut cursor = if page == 1 {
            None
        } else {
            Self::stored_cursor(&key)
        };
        if page != 1 && cursor.is_none() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        loop {
            let args = list_args(PAGE_SIZE, sort_by, fandom_id, cursor.as_ref());
            let path = if fandom_id.is_some() {
                "fanfics:getHomeFanfics"
            } else {
                "fanfics:getAllVisibleFanfics"
            };
            let result: FanficListDto = self.convex("query", path, &args).await?;
            let mangas: Vec<SManga> = result
                .fanfics
                .iter()
                .filter(|card| card.medium == COMIC)
                .map(to_smanga_card)
                .collect();
            cursor.clone_from(&result.next_start_index_key);
            Self::store_cursor(key.clone(), cursor.clone());
            if !mangas.is_empty() || !result.has_more || cursor.is_none() {
                return Ok(MangasPage {
                    mangas,
                    has_next_page: result.has_more,
                });
            }
        }
    }

    async fn grant_episode(
        &self,
        slug: &str,
        number: i32,
        sent_at: Option<i64>,
    ) -> Result<(), SourceError> {
        let key = format!("{slug}:{number}");
        if let Ok(guard) = self.grants.lock()
            && sent_at.is_some_and(|sent| guard.get(&key).is_some_and(|granted| *granted > sent))
        {
            return Ok(());
        }
        let body = format!(
            "{{\"fanficSlug\":{},\"episodeNumbers\":[{number}]}}",
            json_string(slug)
        );
        let referer = format!("{BASE_URL}/fanfics/{slug}/episodes/Episode-{number}");
        let request = Request::post(
            format!("{BASE_URL}/api/v2/episode/auth/refresh"),
            body.into_bytes(),
        )
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("X-Requested-With", "XMLHttpRequest")
        .header("Referer", referer);
        let response = self.net.send(request).await?;
        if response.code == 403 {
            return Err(SourceError::Other(
                "Log in via WebView to read this episode".to_owned(),
            ));
        }
        response.success()?;
        if let Ok(mut guard) = self.grants.lock() {
            guard.insert(key, (self.now)());
        }
        Ok(())
    }
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn list_args(
    num_items: i32,
    sort_by: &str,
    fandom_id: Option<&str>,
    cursor: Option<&Value>,
) -> String {
    let mut out = format!(
        "{{\"numItems\":{num_items},\"sortBy\":{}",
        json_string(sort_by)
    );
    if let Some(fandom_id) = fandom_id {
        out.push_str(",\"fandomIds\":[");
        out.push_str(&json_string(fandom_id));
        out.push(']');
    } else {
        out.push_str(",\"fanficFilter\":\"Comic\"");
    }
    if let Some(cursor) = cursor {
        out.push_str(",\"startIndexKey\":");
        write_json(cursor, &mut out);
    }
    out.push('}');
    out
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                out.push_str(&integer.to_string());
            } else if let Some(integer) = number.as_u64() {
                out.push_str(&integer.to_string());
            } else if let Some(float) = number.as_f64() {
                out.push_str(&java_double(float));
            }
        }
        Value::String(text) => out.push_str(&json_string(text)),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&json_string(key));
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

fn java_double(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0".to_owned()
        } else {
            "0.0".to_owned()
        };
    }
    if !value.is_finite() {
        return value.to_string();
    }
    let negative = value < 0.0;
    let repr = format!("{:e}", value.abs());
    let (mantissa, exponent) = repr
        .split_once('e')
        .map_or((repr.as_str(), "0"), |(mantissa, exponent)| {
            (mantissa, exponent)
        });
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|ch| *ch != '.').collect();
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if (-3..7).contains(&exponent) {
        if exponent >= 0 {
            let integer_len = usize::try_from(exponent).unwrap_or(0) + 1;
            if digits.len() <= integer_len {
                out.push_str(&digits);
                out.push_str(&"0".repeat(integer_len - digits.len()));
                out.push_str(".0");
            } else {
                out.push_str(&digits[..integer_len]);
                out.push('.');
                out.push_str(&digits[integer_len..]);
            }
        } else {
            let zeros = usize::try_from(-exponent).unwrap_or(0) - 1;
            out.push_str("0.");
            out.push_str(&"0".repeat(zeros));
            out.push_str(&digits);
        }
    } else {
        out.push_str(&digits[..1]);
        out.push('.');
        if digits.len() > 1 {
            out.push_str(&digits[1..]);
        } else {
            out.push('0');
        }
        out.push('E');
        out.push_str(&exponent.to_string());
    }
    out
}

fn to_long(value: f64) -> i64 {
    format!("{:.0}", value.trunc()).parse().unwrap_or(0)
}

fn thumbnail_url(slug: &str, version: Option<f64>) -> String {
    let version = version.map_or(1, to_long);
    format!("{MEDIA_URL}/v_{version}/w_1200/f_auto/c_fill/src/Fanfics/{slug}/Thumbnail")
}

fn status_of(status: Option<&str>) -> i32 {
    match status {
        Some("ONGOING") => STATUS_ONGOING,
        Some("COMPLETED") => STATUS_COMPLETED,
        Some("ON HIATUS") => STATUS_ON_HIATUS,
        _ => 0,
    }
}

fn set_fanfic(
    manga: &mut SManga,
    slug: &str,
    name: &str,
    version: Option<f64>,
    credits: &[crate::dto::CreatorDto],
    genre_names: &[String],
    contains_ai: bool,
) {
    manga.url = format!("/fanfics/{slug}");
    manga.title = Some(name.to_owned());
    manga.thumbnail_url = Some(thumbnail_url(slug, version));
    let joined = |role: &str| {
        let names: Vec<&str> = credits
            .iter()
            .filter(|credit| credit.roles.iter().any(|value| value == role))
            .map(|credit| credit.nickname.as_str())
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    };
    manga.author = joined("AUTHOR");
    manga.artist = joined("ARTIST");
    let mut seen = HashSet::new();
    let mut genres: Vec<String> = genre_names
        .iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| seen.insert(name.to_lowercase()))
        .collect();
    if contains_ai {
        genres.push("AI-generated".to_owned());
    }
    manga.genre = (!genres.is_empty()).then(|| genres.join(", "));
    manga.genres = genres;
}

fn to_smanga_card(card: &FanficCardDto) -> SManga {
    let mut manga = SManga::default();
    let genre_names: Vec<String> = card
        .fandoms
        .iter()
        .map(|fandom| fandom.name.clone())
        .collect();
    set_fanfic(
        &mut manga,
        &card.fanfic_slug,
        &card.name,
        card.updated_at,
        &card.creator_credits,
        &genre_names,
        card.contains_ai,
    );
    let mut builder = Builder::default();
    builder.description(card.description.as_deref());
    builder.field("What if", card.what_if.as_deref());
    manga.extra_info = [("What if", card.what_if.clone())]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.into(),
                    value,
                })
        })
        .collect();
    manga.description = builder.build();
    manga
}

fn to_smanga_page(page: &FanficPageDto) -> SManga {
    let fanfic = &page.fanfic;
    let mut manga = SManga::default();
    let mut genre_names: Vec<String> = fanfic.fandoms.iter().map(|f| f.name.clone()).collect();
    genre_names.extend(fanfic.tags.iter().map(|tag| tag.name.clone()));
    set_fanfic(
        &mut manga,
        &fanfic.fanfic_slug,
        &fanfic.name,
        fanfic.updated_at,
        &fanfic.creator_credits,
        &genre_names,
        fanfic.contains_ai,
    );
    let views: f64 = page
        .comic_episodes()
        .iter()
        .map(|episode| episode.views.unwrap_or(0.0))
        .sum();
    let mut builder = Builder::default();
    builder.info(&[
        Some(format!("{} episodes", page.comic_episodes().len())),
        (views > 0.0).then(|| format!("{} views", to_long(views))),
        page.followers
            .map(|followers| format!("{followers} followers")),
    ]);
    builder.description(fanfic.description.as_deref());
    builder.field("What if", fanfic.what_if.as_deref());
    builder.links(&[("Adapted from", fanfic.adapted_from.as_deref())]);
    manga.extra_info = [("What if", fanfic.what_if.clone())]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.into(),
                    value,
                })
        })
        .collect();
    manga.stats.views = (views > 0.0).then(|| to_long(views));
    manga.stats.followers = page.followers.map(i64::from);
    manga.external_links = fanfic
        .adapted_from
        .iter()
        .map(|url| ext_common::api::ExternalLink {
            label: "Adapted from".into(),
            url: url.clone(),
            language: None,
        })
        .collect();
    manga.description = builder.build();
    manga.status = status_of(fanfic.status.as_deref());
    manga
}

fn to_schapter(episode: &EpisodeDto, slug: &str) -> SChapter {
    let label = format!("Episode {}", episode.number);
    let title = episode.title.as_deref().unwrap_or_default().trim();
    let starts_with_label = title
        .get(..label.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&label));
    let label_followed_by_digit = title
        .chars()
        .nth(label.chars().count())
        .is_some_and(|ch| ch.is_ascii_digit());
    let name = if starts_with_label && !label_followed_by_digit {
        title.to_owned()
    } else if title.is_empty() {
        label
    } else {
        format!("{label}: {title}")
    };
    SChapter {
        url: format!("/fanfics/{slug}/episodes/{}", episode.name),
        name,
        number: Some(ext_common::metadata::chapter_number_string(f64::from(
            episode.number,
        ))),
        chapter_number: episode.number.to_string().parse().unwrap_or_default(),
        date_upload: episode.last_released_at.map_or(0, to_long),
        ..SChapter::default()
    }
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn path_segments(url: &str) -> Result<Vec<String>, SourceError> {
    let parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(parsed
        .path_segments()
        .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect()))
}

fn selected(
    pairs: &[(&'static str, &'static str)],
    changes: &[FilterChange],
    at: usize,
) -> &'static str {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(at))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < pairs.len())
        .unwrap_or_default();
    pairs.get(state).map_or("", |pair| pair.1)
}

const SORTS: &[(&str, &str)] = &[
    ("Popular", "Popular"),
    ("Latest", "Latest"),
    ("A to Z", "A to Z"),
];

#[async_trait]
impl Source for Fanon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Text search ignores the filters".to_owned(),
            },
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_fanfics(page, "Popular", None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_fanfics(page, "Latest", None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let sort_by = selected(SORTS, filters, 1);
            return self.get_fanfics(page, sort_by, None).await;
        }
        let args = format!("{{\"searchText\":{}}}", json_string(query.trim()));
        let results: SearchResultsDto = self
            .convex("action", "search:globalElasticsearch", &args)
            .await?;
        let mangas = results
            .fanfics
            .iter()
            .filter(|card| card.medium == COMIC)
            .map(|card| {
                let mut manga = SManga::default();
                set_fanfic(
                    &mut manga,
                    &card.fanfic_slug,
                    &card.name,
                    card.version,
                    &[],
                    &[],
                    false,
                );
                manga
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data = self.get_fanfic_page(&manga_url(&manga)).await?;
        let slug = data.fanfic.fanfic_slug.clone();
        let mut episodes: Vec<&EpisodeDto> = data.episodes.iter().collect();
        episodes.sort_by_key(|episode| std::cmp::Reverse(episode.number));
        let chapters: Vec<SChapter> = episodes
            .into_iter()
            .map(|episode| to_schapter(episode, &slug))
            .collect();
        let mut updated = to_smanga_page(&data);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let segments = path_segments(&chapter_url(chapter))?;
        let slug = segments
            .get(1)
            .ok_or_else(|| SourceError::Other("Missing comic slug".to_owned()))?;
        let name = segments
            .get(3)
            .ok_or_else(|| SourceError::Other("Missing episode name".to_owned()))?;
        let data = self
            .get_fanfic_page(&format!("{BASE_URL}/fanfics/{slug}"))
            .await?;
        let episode = data
            .episodes
            .iter()
            .find(|episode| &episode.name == name)
            .ok_or_else(|| SourceError::Other("Episode not found".to_owned()))?;
        let Some(fancomic) = episode.fancomic.as_ref() else {
            return Ok(Vec::new());
        };
        self.grant_episode(slug, episode.number, None).await?;
        let mut pages = Vec::new();
        for index in 0..fancomic.page_count {
            let version = usize::try_from(index)
                .ok()
                .and_then(|index| fancomic.pages.get(index))
                .and_then(|page| page.updated_at)
                .map_or(1, to_long);
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(format!(
                    "{MEDIA_URL}/v_{version}/w_1440/f_auto/c_fill/src/Fanfics/{slug}/Episode-{}/{number}",
                    episode.number,
                    number = index + 1
                )),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let sent_at = (self.now)();
        let mut response = self.net.send(Request::get(&url)).await?;
        if response.code == 403
            && Url::parse(&url).is_ok_and(|parsed| parsed.host_str() == Some(MEDIA_HOST))
        {
            let segments = path_segments(&url)?;
            if let Some(index) = segments.iter().position(|segment| segment == "Fanfics")
                && let (Some(slug), Some(episode)) =
                    (segments.get(index + 1), segments.get(index + 2))
                && let Ok(number) = episode.trim_start_matches("Episode-").parse::<i32>()
            {
                self.grant_episode(slug, number, Some(sent_at)).await?;
                response = self.net.send(Request::get(&url)).await?;
            }
        }
        let fetched = response.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_cursors_like_kotlin_doubles() {
        assert_eq!(java_double(43979.0), "43979.0");
        assert_eq!(java_double(1_763_018_889_526.936), "1.763018889526936E12");
        assert_eq!(java_double(1.0), "1.0");
        assert_eq!(java_double(0.5), "0.5");
        assert_eq!(java_double(0.0001), "1.0E-4");
        assert_eq!(java_double(-2.5), "-2.5");
    }

    #[test]
    fn builds_the_paged_list_request_body() {
        let cursor = serde_json::json!(["FANCOMIC", 43979.0, 1_763_018_889_526.936, "id"]);
        assert_eq!(
            list_args(24, "Popular", None, None),
            r#"{"numItems":24,"sortBy":"Popular","fanficFilter":"Comic"}"#
        );
        assert_eq!(
            list_args(24, "Popular", None, Some(&cursor)),
            r#"{"numItems":24,"sortBy":"Popular","fanficFilter":"Comic","startIndexKey":["FANCOMIC",43979.0,1.763018889526936E12,"id"]}"#
        );
    }

    #[test]
    fn names_episodes_from_their_title() {
        let episode = |title: Option<&str>| EpisodeDto {
            name: "Episode-5".to_owned(),
            number: 5,
            title: title.map(str::to_owned),
            last_released_at: None,
            views: None,
            fancomic: None,
        };
        assert_eq!(to_schapter(&episode(None), "0149").name, "Episode 5");
        assert_eq!(
            to_schapter(&episode(Some("Episode 5: Sundered")), "0149").name,
            "Episode 5: Sundered"
        );
        assert_eq!(
            to_schapter(&episode(Some("Sundered")), "0149").name,
            "Episode 5: Sundered"
        );
        assert_eq!(
            to_schapter(&episode(Some("Episode 50")), "0149").name,
            "Episode 5: Episode 50"
        );
    }

    #[test]
    fn reads_the_sort_filter_position() {
        let change = FilterChange {
            position: 1,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(selected(SORTS, &[change], 1), "Latest");
        assert_eq!(selected(SORTS, &[], 1), "Popular");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
