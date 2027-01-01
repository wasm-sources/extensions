#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    ChapterStats, ChapterThumbnail, ExtraInfo, Fetched, Filter, FilterChange, MangaRating,
    MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter, SManga, Source, SourceError,
    SourceInfo,
};
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use ext_common::{Net, Request};
use scraper::{Html, Node};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.ysk-comics.com";
const API_URL: &str = "https://api.ysk-comics.com";
const SOURCE_ID_AR: i64 = 9_170_389_107_417_152_397;
const SOURCE_ID_EN: i64 = 177_448_809_266_948_921;
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

pub struct YSKComics {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct NamedEntity {
    name: String,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(rename = "link_next")]
    link_next: Option<String>,
}

#[derive(Deserialize)]
struct Inner<T> {
    #[serde(rename = "data_messages")]
    data_messages: Vec<T>,
    meta: Metadata,
}

#[derive(Deserialize)]
struct PopularDto {
    data: Vec<MangaPopularRaw>,
}

#[derive(Deserialize)]
struct LatestDto {
    data: Inner<MangaLatestRaw>,
}

#[derive(Deserialize)]
struct SearchDto {
    data: Vec<MangaSearchRaw>,
}

#[derive(Deserialize)]
struct DetailsDto {
    data: DetailsRaw,
}

#[derive(Deserialize)]
struct ChapterDto {
    data: Inner<ChapterRaw>,
}

#[derive(Deserialize)]
struct PageDto {
    data: Vec<String>,
}

#[derive(Deserialize)]
struct MangaPopularRaw {
    image: String,
    full_name: String,
    slug: String,
    rate: String,
    writer: NamedEntity,
    publisher: NamedEntity,
    genres: Vec<NamedEntity>,
    #[serde(alias = "descrition")]
    description: String,
}

#[derive(Deserialize)]
struct MangaLatestRaw {
    image: String,
    full_name: String,
    slug: String,
    rate: String,
    rate_count: i32,
    writer: String,
    genres: Vec<NamedEntity>,
}

#[derive(Deserialize)]
struct MangaSearchRaw {
    full_name: String,
    slug: String,
    image: String,
}

#[derive(Deserialize)]
struct DetailsRaw {
    full_name: String,
    slug: String,
    image: String,
    rate: String,
    rate_count: i32,
    language_code: String,
    writer: NamedEntity,
    publisher: NamedEntity,
    genres: Vec<NamedEntity>,
    artists: Vec<NamedEntity>,
    status: String,
    description: String,
    published_at: String,
}

#[derive(Deserialize)]
struct ChapterRaw {
    slug: String,
    rank: String,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    visitors: Option<i64>,
}

fn parse_rating(rate: &str, rate_count: Option<i32>) -> Option<MangaRating> {
    let value = rate.parse::<f64>().ok().filter(|v| *v > 0.0)?;
    rating_from_scale(value, 5.0, rate_count.filter(|c| *c > 0))
}

fn join_names(entities: &[NamedEntity]) -> String {
    entities
        .iter()
        .map(|entity| entity.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn rating_stars(rating: f64, max: u32) -> String {
    let halves = (rating * 10.0 / f64::from(max) - 0.5).ceil();
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the value is clamped to 0..=10 right after"
    )]
    let halves = (halves as i32).clamp(0, 10);
    let full = halves / 2;
    let half = halves % 2;
    let empty = 5 - (halves + 1) / 2;
    "★".repeat(usize::try_from(full).unwrap_or(0))
        + &"✬".repeat(usize::try_from(half).unwrap_or(0))
        + &"☆".repeat(usize::try_from(empty).unwrap_or(0))
}

fn rating_string(rate: &str, rate_count: i32) -> String {
    let rating = rate.parse::<f64>().unwrap_or(0.0);
    if rating <= 0.0 {
        return String::new();
    }
    let mut out = format!("{} {rate}", rating_stars(rating, 5));
    if rate_count > 0 {
        let _formatted = write!(out, " ({rate_count})");
    }
    out
}

fn whole_text(html: &str) -> String {
    let crlf = '\u{E000}';
    let cr = '\u{E001}';
    let protected = html
        .replace("\r\n", &crlf.to_string())
        .replace('\r', &cr.to_string());
    let document = Html::parse_fragment(&protected);
    let mut out = String::new();
    for node in document.root_element().descendants() {
        match node.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(element) if element.name() == "br" => out.push('\n'),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out.replace(crlf, "\r\n").replace(cr, "\r")
}

fn plain_description(html: &str) -> String {
    whole_text(html).trim().to_owned()
}

fn language_name(lang: &str) -> String {
    match lang {
        "ar" => "Arabic".to_owned(),
        "en" => "English".to_owned(),
        other => other.to_owned(),
    }
}

fn extract_slug(path: &str) -> Result<String, SourceError> {
    let url = Url::parse(&format!("{BASE_URL}{path}"))
        .map_err(|_error| SourceError::Other(format!("Unable to parse URL:\n{BASE_URL}{path}")))?;
    url.path_segments()
        .and_then(|mut segments| segments.next_back())
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("Unable to parse URL:\n{BASE_URL}{path}")))
}

impl MangaPopularRaw {
    fn to_s_manga(&self, lang: &str) -> SManga {
        let mut description = String::new();
        let rating = rating_string(&self.rate, 0);
        if !rating.is_empty() {
            description.push_str(&rating);
            description.push('\n');
        }
        description.push_str("Publisher: ");
        description.push_str(&self.publisher.name);
        description.push('\n');
        description.push('\n');
        description.push_str(&plain_description(&self.description));
        SManga {
            url: format!("/{lang}/comic/{}", self.slug),
            title: Some(self.full_name.clone()),
            author: Some(self.writer.name.clone()),
            description: Some(description),
            genre: Some(join_names(&self.genres)),
            genres: self.genres.iter().map(|g| g.name.clone()).collect(),
            rating: parse_rating(&self.rate, None),
            extra_info: vec![ExtraInfo {
                label: "Publisher".to_owned(),
                value: self.publisher.name.clone(),
            }],
            status: STATUS_UNKNOWN,
            thumbnail_url: Some(self.image.clone()),
            ..SManga::default()
        }
    }
}

impl MangaLatestRaw {
    fn to_s_manga(&self, lang: &str) -> SManga {
        let mut description = String::new();
        let rating = rating_string(&self.rate, self.rate_count);
        if !rating.is_empty() {
            description.push_str(&rating);
            description.push('\n');
        }
        SManga {
            url: format!("/{lang}/comic/{}", self.slug),
            title: Some(self.full_name.clone()),
            author: Some(self.writer.clone()),
            description: Some(description),
            genre: Some(join_names(&self.genres)),
            genres: self.genres.iter().map(|g| g.name.clone()).collect(),
            rating: parse_rating(&self.rate, Some(self.rate_count)),
            status: STATUS_UNKNOWN,
            thumbnail_url: Some(self.image.clone()),
            ..SManga::default()
        }
    }
}

impl MangaSearchRaw {
    fn to_s_manga(&self, lang: &str) -> SManga {
        SManga {
            url: format!("/{lang}/comic/{}", self.slug),
            title: Some(self.full_name.clone()),
            status: STATUS_UNKNOWN,
            thumbnail_url: Some(self.image.clone()),
            ..SManga::default()
        }
    }
}

impl DetailsRaw {
    fn to_s_manga(&self, lang: &str) -> SManga {
        let mut description = String::new();
        if lang != self.language_code {
            let _formatted = write!(
                description,
                "**Sorry, this content is not available in {}.**\n\n",
                language_name(lang)
            );
        }
        let rating = rating_string(&self.rate, self.rate_count);
        if !rating.is_empty() {
            description.push_str(&rating);
            description.push('\n');
        }
        description.push_str("Publisher: ");
        description.push_str(&self.publisher.name);
        description.push('\n');
        description.push_str("Published at: ");
        description.push_str(&self.published_at);
        description.push('\n');
        description.push('\n');
        description.push_str(&plain_description(&self.description));
        SManga {
            url: format!("/{lang}/comic/{}", self.slug),
            title: Some(self.full_name.clone()),
            artist: Some(join_names(&self.artists)),
            author: Some(self.writer.name.clone()),
            description: Some(description),
            genre: Some(join_names(&self.genres)),
            genres: self.genres.iter().map(|g| g.name.clone()).collect(),
            rating: parse_rating(&self.rate, Some(self.rate_count)),
            extra_info: vec![
                ExtraInfo {
                    label: "Publisher".to_owned(),
                    value: self.publisher.name.clone(),
                },
                ExtraInfo {
                    label: "Published at".to_owned(),
                    value: self.published_at.clone(),
                },
            ],
            status: match self.status.as_str() {
                "ongoing" => STATUS_ONGOING,
                "completed" => STATUS_COMPLETED,
                _ => STATUS_UNKNOWN,
            },
            thumbnail_url: Some(self.image.clone()),
            ..SManga::default()
        }
    }
}

impl ChapterRaw {
    fn to_s_chapter(&self, lang: &str) -> SChapter {
        SChapter {
            url: format!("/{lang}/chapter/{}", self.slug),
            name: format!("#{}", self.rank),
            number: self.rank.parse::<f64>().ok().map(chapter_number_string),
            thumbnail: self
                .image
                .as_deref()
                .and_then(|url| ChapterThumbnail::clamped(url, 0.65)),
            stats: ChapterStats {
                views: self.visitors,
                likes: None,
            },
            ..SChapter::default()
        }
    }
}

impl YSKComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "ar" {
            SOURCE_ID_AR
        } else {
            SOURCE_ID_EN
        };
        Self {
            info: SourceInfo {
                id,
                name: "YSK Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("YSK Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let request = Request::get(url).header("x-localization", &self.info.lang);
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let slug = extract_slug(&manga.url)?;
        let dto: DetailsDto = self.get(&format!("{BASE_URL}/api/comic/{slug}")).await?;
        Ok(dto.data.to_s_manga(&self.info.lang))
    }

    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let slug = extract_slug(&manga.url)?;
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let dto: ChapterDto = self
                .get(&format!("{BASE_URL}/api/comic/chapter/{slug}?page={page}"))
                .await?;
            chapters.extend(
                dto.data
                    .data_messages
                    .iter()
                    .map(|chapter| chapter.to_s_chapter(&self.info.lang)),
            );
            if dto.data.meta.link_next.is_none() {
                break;
            }
            page += 1;
        }
        chapters.reverse();
        Ok(chapters)
    }
}

#[async_trait]
impl Source for YSKComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let dto: PopularDto = self
            .get(&format!("{BASE_URL}/api/home/best-comics"))
            .await?;
        Ok(MangasPage {
            mangas: dto
                .data
                .iter()
                .map(|manga| manga.to_s_manga(&self.info.lang))
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let dto: LatestDto = self
            .get(&format!("{BASE_URL}/api/home/latest-comics?page={page}"))
            .await?;
        Ok(MangasPage {
            mangas: dto
                .data
                .data_messages
                .iter()
                .map(|manga| manga.to_s_manga(&self.info.lang))
                .collect(),
            has_next_page: dto.data.meta.link_next.is_some(),
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().chars().count() < 3 {
            return Err(SourceError::Other(
                "Search query must be at least 3 characters".to_owned(),
            ));
        }
        let mut url = Url::parse(&format!("{API_URL}/api/v1/search-comics-home"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut().append_pair("name", query);
        let dto: SearchDto = self.get(url.as_str()).await?;
        Ok(MangasPage {
            mangas: dto
                .data
                .iter()
                .map(|manga| manga.to_s_manga(&self.info.lang))
                .collect(),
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
        let mut manga = if fetch_details {
            self.fetch_details(&manga).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&manga).await?
        } else {
            chapters
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = extract_slug(&chapter.url)?;
        let dto: PageDto = self
            .get(&format!("{BASE_URL}/api/chapters/images/{slug}"))
            .await?;
        Ok(dto
            .data
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn rating_stars_match_kotlin() {
        assert_eq!(rating_stars(5.0, 5), "★★★★★");
        assert_eq!(rating_stars(4.5, 5), "★★★★✬");
        assert_eq!(rating_stars(0.0, 5), "☆☆☆☆☆");
        assert_eq!(rating_stars(0.4, 5), "✬☆☆☆☆");
        assert_eq!(rating_stars(4.0, 5), "★★★★☆");
    }

    #[test]
    fn rating_strings_skip_zero_ratings() {
        assert_eq!(rating_string("0.00", 12), "");
        assert_eq!(rating_string("4.50", 3), "★★★★✬ 4.50 (3)");
        assert_eq!(rating_string("not a number", 3), "");
    }

    #[test]
    fn slugs_come_from_the_last_path_segment() {
        assert_eq!(
            extract_slug("/en/comic/ghost-pepper-2025").unwrap(),
            "ghost-pepper-2025"
        );
        assert_eq!(
            extract_slug("/en/chapter/ghost-pepper-2025-10").unwrap(),
            "ghost-pepper-2025-10"
        );
    }

    #[test]
    fn whole_text_keeps_crlf_and_joins_breaks() {
        assert_eq!(whole_text("a\r\n\r\nb").trim(), "a\r\n\r\nb");
        assert_eq!(whole_text("a<br>b").trim(), "a\nb");
        assert_eq!(whole_text("a &amp; b").trim(), "a & b");
    }

    #[test]
    fn search_urls_encode_the_query() {
        let mut url = Url::parse(&format!("{API_URL}/api/v1/search-comics-home")).unwrap();
        url.query_pairs_mut().append_pair("name", "love");
        assert_eq!(
            url.as_str(),
            "https://api.ysk-comics.com/api/v1/search-comics-home?name=love"
        );
    }
}
