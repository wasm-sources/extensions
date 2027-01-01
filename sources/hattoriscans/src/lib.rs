#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hattoriscans.com";
const SOURCE_ID: i64 = 6_626_267_008_161_352_237;
const LIST_LIMIT: i32 = 50;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Son Eklenen", "newest"),
    ("En Yüksek Puan", "rating"),
    ("İlk Eklenen", "oldest"),
    ("A → Z", "az"),
    ("Z → A", "za"),
];

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Webtoon", "webtoon"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Devam Ediyor", "ongoing"),
    ("Güncel", "current"),
    ("Tamamlandı", "completed"),
    ("Ara Verildi", "hiatus"),
    ("İptal Edildi", "cancelled"),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaListItemDto {
    #[serde(rename = "_id")]
    id: String,
    slug: String,
    title: String,
    #[serde(rename = "type")]
    manga_type: String,
    status: String,
    bayesian_rating: f32,
    created_at: String,
    cover_image: String,
}

#[derive(Deserialize)]
struct SearchItemDto {
    #[serde(rename = "_id")]
    id: String,
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

#[derive(Deserialize)]
struct PersonDto {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MangaDetailsDto {
    slug: String,
    title: String,
    cover_image: Option<String>,
    description: Option<String>,
    #[serde(default)]
    alternative_titles: Vec<String>,
    author: Option<String>,
    artist: Option<String>,
    #[serde(default)]
    authors: Vec<PersonDto>,
    #[serde(default)]
    artists: Vec<PersonDto>,
    #[serde(rename = "type")]
    manga_type: Option<String>,
    status: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    rating_average: Option<f32>,
    rating_count: Option<i32>,
}

#[derive(Deserialize)]
struct ChapterListDto {
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    slug: String,
    title: String,
    subtitle: Option<String>,
    chapter_number: f32,
    release_date: Option<String>,
}

pub struct HattoriScans {
    info: SourceInfo,
    net: Net,
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing" | "current") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        Some("cancelled") => 5,
        _ => 0,
    }
}

fn parse_iso_ms(value: Option<&str>) -> i64 {
    value
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn capitalize_first(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => {
            let mut out = first.to_uppercase().to_string();
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

fn format_rating_value(value: f32) -> String {
    let formatted = format!("{value:.1}");
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_owned()
}

fn build_description(dto: &MangaDetailsDto) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(avg) = dto.rating_average.filter(|_| dto.rating_count != Some(0)) {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "Preserve the upstream numeric rounding and conversion rules"
        )]
        let filled = (avg.round().clamp(0.0, 5.0)) as usize;
        let stars = format!("{}{}", "★".repeat(filled), "☆".repeat(5 - filled));
        let score = format_rating_value(avg);
        let line = match dto.rating_count {
            Some(votes) => format!("{stars} {score} ({votes})"),
            None => format!("{stars} {score}"),
        };
        sections.push(line);
    }
    if let Some(desc) = dto.description.as_deref().map(str::trim)
        && !desc.is_empty()
    {
        sections.push(desc.to_owned());
    }
    let alt_lines: Vec<String> = dto
        .alternative_titles
        .iter()
        .map(|title| title.trim())
        .filter(|title| !title.is_empty())
        .map(|title| format!("- {title}"))
        .collect();
    if !alt_lines.is_empty() {
        sections.push(format!("**Alternatif isimler:**\n{}", alt_lines.join("\n")));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn join_people(people: &[PersonDto], fallback: Option<&str>) -> Option<String> {
    let joined = people
        .iter()
        .map(|person| person.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if joined.trim().is_empty() {
        fallback.map(str::to_owned)
    } else {
        Some(joined)
    }
}

fn list_item_to_smanga(dto: &MangaListItemDto) -> SManga {
    SManga {
        url: dto.slug.clone(),
        title: Some(dto.title.clone()),
        thumbnail_url: Some(format!("{BASE_URL}{}", dto.cover_image)),
        memo: Map::new(),
        ..SManga::default()
    }
}

fn details_to_smanga(dto: &MangaDetailsDto) -> SManga {
    let mut genre_parts = Vec::new();
    if let Some(manga_type) = &dto.manga_type {
        genre_parts.push(capitalize_first(manga_type));
    }
    for genre in &dto.genres {
        genre_parts.push(genre.name.clone());
    }
    let genre = if genre_parts.is_empty() {
        None
    } else {
        Some(genre_parts.join(", "))
    };

    SManga {
        url: dto.slug.clone(),
        title: Some(dto.title.clone()),
        thumbnail_url: dto
            .cover_image
            .as_deref()
            .map(|cover| format!("{BASE_URL}{cover}")),
        artist: join_people(&dto.artists, dto.artist.as_deref()),
        author: join_people(&dto.authors, dto.author.as_deref()),
        original_language: dto
            .manga_type
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        alt_titles: dto.alternative_titles.clone(),
        rating: dto
            .rating_average
            .filter(|_| dto.rating_count != Some(0))
            .and_then(|v| {
                ext_common::metadata::rating_from_scale(f64::from(v), 5.0, dto.rating_count)
            }),
        description: build_description(dto),
        genre,
        status: parse_status(dto.status.as_deref()),
        initialized: true,
        memo: Map::new(),
        ..SManga::default()
    }
}

fn to_schapter(dto: &ChapterDto, manga_slug: &str) -> SChapter {
    let mut memo = Map::new();
    memo.insert("manga".to_owned(), Value::String(manga_slug.to_owned()));
    let name = match dto.subtitle.as_deref().filter(|sub| !sub.trim().is_empty()) {
        Some(subtitle) => format!("{} - {subtitle}", dto.title),
        None => dto.title.clone(),
    };
    SChapter {
        url: dto.slug.clone(),
        name,
        number: Some(dto.chapter_number.to_string()),
        chapter_number: dto.chapter_number,
        scanlator: None,
        date_upload: parse_iso_ms(dto.release_date.as_deref()),
        memo,
        ..Default::default()
    }
}

fn turkish_char_rank(ch: char) -> (u32, u8) {
    match ch {
        'a' => (10, 0),
        'A' => (10, 1),
        'b' => (20, 0),
        'B' => (20, 1),
        'c' => (30, 0),
        'C' => (30, 1),
        'ç' => (35, 0),
        'Ç' => (35, 1),
        'd' => (40, 0),
        'D' => (40, 1),
        'e' => (50, 0),
        'E' => (50, 1),
        'f' => (60, 0),
        'F' => (60, 1),
        'g' => (70, 0),
        'G' => (70, 1),
        'ğ' => (75, 0),
        'Ğ' => (75, 1),
        'h' => (80, 0),
        'H' => (80, 1),
        'ı' => (85, 0),
        'I' => (85, 1),
        'i' => (90, 0),
        'İ' => (90, 1),
        'j' => (100, 0),
        'J' => (100, 1),
        'k' => (110, 0),
        'K' => (110, 1),
        'l' => (120, 0),
        'L' => (120, 1),
        'm' => (130, 0),
        'M' => (130, 1),
        'n' => (140, 0),
        'N' => (140, 1),
        'o' => (150, 0),
        'O' => (150, 1),
        'ö' => (155, 0),
        'Ö' => (155, 1),
        'p' => (160, 0),
        'P' => (160, 1),
        'q' => (170, 0),
        'Q' => (170, 1),
        'r' => (180, 0),
        'R' => (180, 1),
        's' => (190, 0),
        'S' => (190, 1),
        'ş' => (195, 0),
        'Ş' => (195, 1),
        't' => (200, 0),
        'T' => (200, 1),
        'u' => (210, 0),
        'U' => (210, 1),
        'ü' => (215, 0),
        'Ü' => (215, 1),
        'v' => (220, 0),
        'V' => (220, 1),
        'w' => (230, 0),
        'W' => (230, 1),
        'x' => (240, 0),
        'X' => (240, 1),
        'y' => (250, 0),
        'Y' => (250, 1),
        'z' => (260, 0),
        'Z' => (260, 1),
        other => (1000 + u32::from(other), 0),
    }
}

fn turkish_cmp(left: &str, right: &str) -> Ordering {
    let left_ranks: Vec<(u32, u8)> = left.chars().map(turkish_char_rank).collect();
    let right_ranks: Vec<(u32, u8)> = right.chars().map(turkish_char_rank).collect();
    for (a, b) in left_ranks.iter().zip(right_ranks.iter()) {
        let primary = a.0.cmp(&b.0);
        if primary != Ordering::Equal {
            return primary;
        }
    }
    let len_ord = left_ranks.len().cmp(&right_ranks.len());
    if len_ord != Ordering::Equal {
        return len_ord;
    }
    for (a, b) in left_ranks.iter().zip(right_ranks.iter()) {
        let secondary = a.1.cmp(&b.1);
        if secondary != Ordering::Equal {
            return secondary;
        }
    }
    Ordering::Equal
}

fn select_value<'a>(
    filters: &[FilterChange],
    position: i32,
    options: &'a [(&str, &str)],
    default: &'a str,
) -> &'a str {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|idx| usize::try_from(idx).ok())
        .and_then(|idx| options.get(idx))
        .map_or(default, |(_, value)| *value)
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn parse_latest_html(body: &str) -> Vec<SManga> {
    let document = Html::parse_document(body);
    let Ok(article_sel) = Selector::parse("article") else {
        return Vec::new();
    };
    let Ok(manga_link_sel) = Selector::parse(r#"a[href^="/manga/"]"#) else {
        return Vec::new();
    };
    let Ok(h3_link_sel) = Selector::parse("h3 > a") else {
        return Vec::new();
    };
    let Ok(h3_sel) = Selector::parse("h3") else {
        return Vec::new();
    };
    let Ok(img_sel) = Selector::parse("img[src]") else {
        return Vec::new();
    };
    let Ok(base) = Url::parse(BASE_URL) else {
        return Vec::new();
    };
    let mut mangas = Vec::new();
    for card in document.select(&article_sel) {
        if card.select(&manga_link_sel).next().is_none() {
            continue;
        }
        let Some(link) = card.select(&h3_link_sel).next() else {
            continue;
        };
        let Some(href) = link.value().attr("href") else {
            continue;
        };
        let Ok(resolved) = base.join(href) else {
            continue;
        };
        let Some(slug) = resolved
            .path_segments()
            .and_then(|mut segs| segs.nth(1).map(str::to_owned))
        else {
            continue;
        };
        let Some(title) = card.select(&h3_sel).next().map(|el| {
            el.text()
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        }) else {
            continue;
        };
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| base.join(src).ok())
            .map(String::from);
        mangas.push(SManga {
            url: slug,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    mangas
}

fn decrypt_pages(cipher: &str, version: i32, chapter_id: &str) -> Result<Vec<String>, SourceError> {
    use base64::Engine as _;
    use sha2::{Digest as _, Sha256};

    let key = Sha256::digest(
        format!("hs_anti_scrape_v1_2026_salt_default:{version}:{chapter_id}").as_bytes(),
    );
    let data = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cipher.trim_end_matches('='))
        .map_err(|err| SourceError::Other(format!("base64 decode: {err}")))?;
    if data.len() < 16 {
        return Err(SourceError::Other("encrypted payload too short".to_owned()));
    }
    let salt = data
        .get(..8)
        .ok_or_else(|| SourceError::Other("invalid data index".to_owned()))?;
    let encrypted = data
        .get(16..)
        .ok_or_else(|| SourceError::Other("invalid data index".to_owned()))?;
    let mut block = Vec::with_capacity(key.len() + salt.len() + 4);
    block.extend_from_slice(&key);
    block.extend_from_slice(salt);
    block.extend_from_slice(&[0u8; 4]);
    let mut decrypted = Vec::with_capacity(encrypted.len());
    let mut offset = 0usize;
    while offset < encrypted.len() {
        let counter = u32::try_from(offset / 32).unwrap_or(u32::MAX);
        let len = block.len();
        block
            .get_mut(len - 4..)
            .ok_or_else(|| SourceError::Other("invalid block index".to_owned()))?
            .copy_from_slice(&counter.to_be_bytes());
        let stream = Sha256::digest(&block);
        decrypted.extend(
            encrypted
                .iter()
                .skip(offset)
                .zip(stream)
                .map(|(byte, mask)| byte ^ mask),
        );
        offset += 32;
    }
    let text = String::from_utf8(decrypted)
        .map_err(|err| SourceError::Other(format!("decrypted utf8: {err}")))?;
    serde_json::from_str(&text)
        .map_err(|err| SourceError::Other(format!("decrypted pages json: {err}")))
}

fn extract_chapter_images(html: &str) -> Result<Vec<String>, SourceError> {
    #[derive(serde::Deserialize)]
    struct EncPagesDto {
        #[serde(rename = "_id")]
        id: String,
        #[serde(rename = "_scPayload")]
        payload: String,
        #[serde(rename = "_scV")]
        version: i32,
    }
    let dto: Option<EncPagesDto> =
        ext_common::nextjs::extract_optional("text/html", html.as_bytes(), |v| {
            v.as_object().is_some_and(|o| o.contains_key("_scPayload"))
        })?;
    let dto = dto.ok_or_else(|| SourceError::Other("pages data not found".to_owned()))?;
    decrypt_pages(&dto.payload, dto.version, &dto.id)
}

impl HattoriScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _clock: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hattori Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hattori Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_text(&self, url: &str) -> Result<String, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(response.text())
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/manga/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let manga_slug = chapter
            .memo
            .get("manga")
            .and_then(Value::as_str)
            .unwrap_or_default();
        format!("{BASE_URL}/manga/{manga_slug}/{}", chapter.url)
    }
}

#[async_trait]
impl Source for HattoriScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("Sıralama", SORT_OPTIONS),
            select_filter("Tür", TYPE_OPTIONS),
            select_filter("Durum", STATUS_OPTIONS),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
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
        let html = self.get_text(&format!("{BASE_URL}/latest")).await?;
        Ok(MangasPage {
            mangas: parse_latest_html(&html),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let list_url = format!("{BASE_URL}/api/manga?limit={LIST_LIMIT}");
        let all_items: Vec<MangaListItemDto> = self.get_json(&list_url).await?;
        let trimmed = query.trim();
        let matched_ids: Option<HashSet<String>> = if trimmed.is_empty() {
            None
        } else {
            let mut search_url = Url::parse(&format!("{BASE_URL}/api/manga/search"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            search_url.query_pairs_mut().append_pair("q", trimmed);
            let items: Vec<SearchItemDto> = self.get_json(search_url.as_str()).await?;
            Some(items.into_iter().map(|item| item.id).collect())
        };

        let sort = select_value(filters, 0, SORT_OPTIONS, "rating");
        let manga_type = select_value(filters, 1, TYPE_OPTIONS, "");
        let status = select_value(filters, 2, STATUS_OPTIONS, "");

        let mut filtered: Vec<MangaListItemDto> = all_items
            .into_iter()
            .filter(|item| {
                matched_ids
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&item.id))
            })
            .filter(|item| manga_type.is_empty() || item.manga_type == manga_type)
            .filter(|item| status.is_empty() || item.status == status)
            .collect();

        match sort {
            "rating" => filtered.sort_by(|a, b| b.bayesian_rating.total_cmp(&a.bayesian_rating)),
            "oldest" => filtered.sort_by(|a, b| a.created_at.cmp(&b.created_at)),
            "az" => filtered.sort_by(|a, b| turkish_cmp(&a.title, &b.title)),
            "za" => filtered.sort_by(|a, b| turkish_cmp(&b.title, &a.title)),
            _ => filtered.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
        }

        let mangas = filtered.iter().map(list_item_to_smanga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let dto: MangaDetailsDto = self
                .get_json(&format!("{BASE_URL}/api/manga/{}", manga.url))
                .await?;
            details_to_smanga(&dto)
        } else {
            manga
        };
        let chapter_list = if fetch_chapters {
            let dto: ChapterListDto = self
                .get_json(&format!("{BASE_URL}/api/manga/{}/chapters", details.url))
                .await?;
            dto.chapters
                .iter()
                .map(|ch| to_schapter(ch, &details.url))
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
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
        let chapter_url = Self::chapter_url(chapter);
        let html = self.get_text(&chapter_url).await?;
        let images = extract_chapter_images(&html)?;
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut pages = Vec::with_capacity(images.len());
        for (index, img) in images.into_iter().enumerate() {
            let mut resolved = base
                .join(&img)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            resolved.set_fragment(Some(&chapter_url));
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(resolved.to_string()),
                music_key: None,
            });
        }
        Ok(pages)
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
