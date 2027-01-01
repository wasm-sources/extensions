mod dto;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::dto::{ChapterDto, PageDto, SeriesDto, to_media_url, unescape_entities};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hmcdrscan.site";
const SITE_HOST: &str = "hmcdrscan.site";
const IMAGE_ORIGIN: &str = "https://img.hmcdrscan.site";
const API_URL: &str = "https://kthamteivomlodjtpwzj.supabase.co/rest/v1";
const API_KEY: &str = "sb_publishable_a-98BfNs0TprI-0qAfug8w_a3hmsxHa";
const SOURCE_ID: i64 = 4_240_915_782_000_403_343;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

const LIST_FIELDS: &str = "id,title,type,status,genres,cover_url";
const SERIES_FIELDS: &str = "id,title,type,status,genres,cover_url,alt_title,author,artist,release_year,synopsis,warning_text,series_editorial(profile,volumes)";
const COMIC_TYPES: &str = "not.in.(novela,novel)";
const ADULT_GENRES: &str = r#"{"NSFW","Maduro (+18)"}"#;
const PAGE_SIZE: usize = 24;
const REGEX_SPECIAL: &str = r"\.^$|?*+()[]{}";

const STATUS_OPTIONS: [(&str, Option<&str>); 4] = [
    ("Todos", None),
    ("En curso", Some("not.in.(Finalizado,Próximamente)")),
    ("Finalizado", Some("eq.Finalizado")),
    ("Próximo", Some("eq.Próximamente")),
];

const SORT_OPTIONS: [(&str, &str); 2] = [
    ("Agregados recientemente", "created_at.desc"),
    ("A–Z", "title.asc"),
];

const ADULT_OPTIONS: [(&str, Option<&str>); 3] = [
    ("Todos", None),
    ("Ocultar +18", Some("not.ov")),
    ("Solo +18", Some("ov")),
];

static SERIES_ID: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^obra-[0-9a-f-]{36}$").ok());
static DIACRITICS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\p{M}").ok());
static SLUG_SEPARATOR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").ok());

pub struct Homocdrs {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

fn search_accents(ch: char) -> Option<&'static str> {
    match ch {
        'a' => Some("aáàäâãå"),
        'e' => Some("eéèëê"),
        'i' => Some("iíìïî"),
        'o' => Some("oóòöôõ"),
        'u' => Some("uúùüû"),
        'n' => Some("nñ"),
        'c' => Some("cç"),
        _ => None,
    }
}

fn strip_diacritics(input: &str) -> String {
    let normalized: String = input.nfkd().collect();
    DIACRITICS.as_ref().map_or_else(
        || normalized.clone(),
        |re| re.replace_all(&normalized, "").into_owned(),
    )
}

fn to_search_pattern(term: &str) -> String {
    let stripped = strip_diacritics(term);
    let mut out = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        if let Some(accents) = search_accents(lower) {
            out.push('[');
            out.push_str(accents);
            out.push(']');
        } else if REGEX_SPECIAL.contains(ch) {
            out.push('\\');
            out.push(ch);
        } else {
            out.push(ch);
        }
    }
    out
}

fn to_search_condition(query: &str) -> Option<String> {
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return None;
    }
    let parts: Vec<String> = terms
        .into_iter()
        .map(|term| {
            let pattern = serde_json::to_string(&to_search_pattern(term))
                .unwrap_or_else(|_| format!("\"{}\"", to_search_pattern(term)));
            format!("or(title.imatch.{pattern},alt_title.imatch.{pattern},author.imatch.{pattern})")
        })
        .collect();
    Some(format!("({})", parts.join(",")))
}

fn slug(input: &str) -> String {
    let unescaped = unescape_entities(input);
    let lowered = strip_diacritics(&unescaped).to_lowercase();
    let replaced = SLUG_SEPARATOR.as_ref().map_or_else(
        || lowered.clone(),
        |re| re.replace_all(&lowered, "-").into_owned(),
    );
    replaced.trim_matches('-').to_owned()
}

fn selected_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|index| usize::try_from(index).ok())
        .unwrap_or(0)
}

impl Homocdrs {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HOMOcdrs".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("HOMOcdrs ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/serie/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        chapter
            .memo
            .get("path")
            .and_then(Value::as_str)
            .map_or_else(|| BASE_URL.to_owned(), |path| format!("{BASE_URL}{path}"))
    }

    fn api_request(url: String) -> Request {
        Request::get(url)
            .header("User-Agent", USER_AGENT)
            .header("apikey", API_KEY)
            .header("Accept", "application/json")
    }

    async fn get_rows<T: DeserializeOwned>(
        &self,
        table: &str,
        select: &str,
        params: &[(&str, &str)],
    ) -> Result<Vec<T>, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/{table}"))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("select", select);
            for (key, value) in params {
                pairs.append_pair(key, value);
            }
        }
        let response = self
            .net
            .send(Self::api_request(url.into()))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid {table} json: {error}")))
    }

    async fn series(
        &self,
        select: &str,
        params: &[(&str, &str)],
    ) -> Result<Vec<SeriesDto>, SourceError> {
        let mut all = Vec::with_capacity(params.len() + 1);
        all.push(("publication_status", "eq.published"));
        all.extend_from_slice(params);
        self.get_rows("series", select, &all).await
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.to_owned()).header("User-Agent", USER_AGENT))
            .await?
            .success()?
            .into_fetched())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(SITE_HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if !matches!(segments.first().copied(), Some("serie" | "leer")) {
            return Ok(None);
        }
        let Some(key) = segments
            .get(1)
            .copied()
            .filter(|segment| !segment.trim().is_empty())
        else {
            return Ok(None);
        };
        let id = key.rsplit("--").next().unwrap_or(key);
        let entry = if SERIES_ID.as_ref().is_some_and(|re| re.is_match(id)) {
            let id_filter = format!("eq.{id}");
            self.series(
                SERIES_FIELDS,
                &[("type", COMIC_TYPES), ("id", &id_filter), ("limit", "1")],
            )
            .await?
            .into_iter()
            .next()
        } else {
            self.series(SERIES_FIELDS, &[("type", COMIC_TYPES), ("limit", "1000")])
                .await?
                .into_iter()
                .find(|series| slug(&series.title) == key)
        };
        Ok(entry.map(|series| {
            let mut manga = series.to_manga(IMAGE_ORIGIN);
            manga.initialized = true;
            manga
        }))
    }
}

#[async_trait]
impl Source for Homocdrs {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Estado".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Ordenar".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Contenido +18".to_owned(),
                values: ADULT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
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
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other("latest not supported".to_owned()))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
            && let Some(manga) = self.manga_by_url(&parsed).await?
        {
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        let status = STATUS_OPTIONS
            .get(selected_state(filters, 0))
            .and_then(|(_, value)| *value);
        let sort = SORT_OPTIONS
            .get(selected_state(filters, 1))
            .map_or("created_at.desc", |(_, value)| *value);
        let adult = ADULT_OPTIONS
            .get(selected_state(filters, 2))
            .and_then(|(_, prefix)| prefix.map(|op| format!("{op}.{ADULT_GENRES}")));
        let search = to_search_condition(query);

        let order = format!("{sort},id.asc");
        let limit = (PAGE_SIZE + 1).to_string();
        let page_index = i64::from(page).saturating_sub(1).max(0);
        let offset = (page_index * i64::try_from(PAGE_SIZE).unwrap_or(24)).to_string();

        let mut params: Vec<(&str, &str)> = vec![
            ("type", COMIC_TYPES),
            ("order", &order),
            ("limit", &limit),
            ("offset", &offset),
        ];
        if let Some(status) = status {
            params.push(("status", status));
        }
        if let Some(adult) = adult.as_deref() {
            params.push(("genres", adult));
        }
        if let Some(search) = search.as_deref() {
            params.push(("and", search));
        }

        let entries = self.series(LIST_FIELDS, &params).await?;
        let has_next_page = entries.len() > PAGE_SIZE;
        let mangas = entries
            .into_iter()
            .take(PAGE_SIZE)
            .map(|entry| entry.to_manga(IMAGE_ORIGIN))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id_filter = format!("eq.{}", manga.url);
        let entry = if fetch_details || fetch_chapters {
            self.series(SERIES_FIELDS, &[("id", &id_filter), ("limit", "1")])
                .await?
                .into_iter()
                .next()
        } else {
            None
        };
        let updated_manga = if fetch_details {
            entry
                .as_ref()
                .map(|series| series.to_manga(IMAGE_ORIGIN))
                .ok_or_else(|| SourceError::Other("No se encontró la serie".to_owned()))?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            let now = (self.now)();
            let rows: Vec<ChapterDto> = self
                .get_rows(
                    "chapters",
                    "id,series_id,number,title,publish_at,created_at",
                    &[
                        ("series_id", &id_filter),
                        ("status", "eq.published"),
                        ("order", "number.desc,created_at.desc,id.desc"),
                        ("limit", "1000"),
                    ],
                )
                .await?;
            rows.into_iter()
                .filter(|chapter| chapter.date() <= now)
                .map(|chapter| {
                    let volume = entry
                        .as_ref()
                        .and_then(|series| series.editorial.as_ref())
                        .and_then(|editorial| editorial.volume_for(chapter.number));
                    chapter.to_chapter(volume)
                })
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_filter = format!("eq.{}", chapter.url);
        let pages: Vec<PageDto> = self
            .get_rows(
                "chapter_pages",
                "image_url",
                &[
                    ("chapter_id", &chapter_filter),
                    ("order", "position.asc"),
                    ("limit", "1000"),
                ],
            )
            .await?;
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(to_media_url(&page.image_url, IMAGE_ORIGIN)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{EditorialDto, EditorialProfileDto, VolumeDto};
    use ext_common::api::UpdateStrategy;

    #[test]
    fn builds_accent_folded_search_condition_and_slug() {
        assert_eq!(
            to_search_condition("café").as_deref(),
            Some(
                r#"(or(title.imatch."[cç][aáàäâãå]f[eéèëê]",alt_title.imatch."[cç][aáàäâãå]f[eéèëê]",author.imatch."[cç][aáàäâãå]f[eéèëê]"))"#
            )
        );
        assert_eq!(slug("Café &amp; Amor!"), "cafe-amor");
    }

    #[test]
    fn converts_series_chapter_and_media_urls() {
        let editorial = EditorialDto {
            profile: Some(EditorialProfileDto {
                publisher: Some("Editorial X".to_owned()),
            }),
            volumes: Some(vec![VolumeDto {
                number: 1,
                chapter_numbers: vec![],
                chapter_from: Some(1.0),
                chapter_to: Some(5.0),
                excluded_chapter_numbers: vec![3.0],
            }]),
        };
        assert_eq!(editorial.volume_for(2.0), Some(1));
        assert_eq!(editorial.volume_for(3.0), None);

        let series = SeriesDto {
            id: "obra-1".to_owned(),
            title: "A &amp; B".to_owned(),
            alt_title: Some("Alt".to_owned()),
            kind: Some("oneshot".to_owned()),
            author: Some("Alice / Bob / Alice".to_owned()),
            artist: Some("Artist".to_owned()),
            status: Some("Finalizado".to_owned()),
            release_year: Some(2024),
            genres: Some(vec!["Drama".to_owned()]),
            cover_url: Some(
                "https://pub-3a1dddd315de495ba2d6c9a173eba726.r2.dev/covers/1.jpg".to_owned(),
            ),
            synopsis: Some("Synopsis".to_owned()),
            warning_text: Some("18+".to_owned()),
            editorial: Some(editorial),
        };
        let manga = series.to_manga(IMAGE_ORIGIN);
        assert_eq!(manga.title.as_deref(), Some("A & B"));
        assert_eq!(manga.author.as_deref(), Some("Alice, Bob"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://img.hmcdrscan.site/covers/1.jpg")
        );
        assert_eq!(manga.genre.as_deref(), Some("Oneshot, Drama"));
        assert_eq!(manga.status, 2);
        assert_eq!(manga.update_strategy, UpdateStrategy::OnlyFetchOnce);
        assert_eq!(
            manga.description.as_deref(),
            Some(
                "Synopsis\n\n**Alternative Names:**\n- Alt\n\n**Año:** 2024 · **Editorial:** Editorial X · **Advertencia:** 18+"
            )
        );

        let chapter = ChapterDto {
            id: "ch-1".to_owned(),
            series_id: "obra-1".to_owned(),
            number: 2.0,
            title: Some(String::new()),
            publish_at: None,
            created_at: "2025-01-01T00:00:00Z".to_owned(),
        }
        .to_chapter(Some(1));
        assert_eq!(chapter.name, "Vol. 1 · Capítulo 2");
        assert_eq!(
            Homocdrs::chapter_url(&chapter),
            "https://hmcdrscan.site/leer/obra-1/2"
        );
    }
}
