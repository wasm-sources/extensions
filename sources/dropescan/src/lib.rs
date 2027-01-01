#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://beta.dropescan.com";
const API_URL: &str = "https://api.dropescan.com/v1";
const CDN_URL: &str = "https://bucket-1.dropescan.com/";
const PAGE_SIZE: i32 = 20;
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

const SORT_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Padrão", None),
    ("Melhor Match", Some("relevance")),
    ("Título (A-Z)", Some("titleAsc")),
    ("Título (Z-A)", Some("titleDesc")),
    ("Adicionado Recentemente", Some("recentlyAdded")),
    ("Adicionado Mais Antigo", Some("oldestAdded")),
    ("Ano de Lançamento (Crescente)", Some("yearAsc")),
    ("Ano de Lançamento (Decrescente)", Some("yearDesc")),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Em Andamento", "Active"),
    ("Inativo", "Inactive"),
    ("Completo", "Completed"),
    ("Hiato", "Hiatus"),
    ("Cancelado", "Cancelled"),
];

const DEMOGRAPHIC_OPTIONS: &[(&str, &str)] = &[
    ("Shounen", "Shounen"),
    ("Shoujo", "Shoujo"),
    ("Josei", "Josei"),
    ("Seinen", "Seinen"),
    ("Nenhum", "Not Applicable"),
];

const CONTENT_RATING_OPTIONS: &[(&str, &str)] = &[
    ("Seguro", "Safe"),
    ("Sugestivo", "Sugestive"),
    ("Erótico", "Erotic"),
    ("Pornográfico", "Pornografic"),
];

const CONTENT_WARNING_OPTIONS: &[(&str, &str)] =
    &[("Gore", "Gore"), ("Violência Sexual", "Sexual Violence")];

const LANGUAGE_OPTIONS: &[(&str, &str)] = &[
    ("Japonês", "jp"),
    ("Coreano", "kr"),
    ("Chinês", "cn"),
    ("Inglês", "gb"),
    ("Português (Brasil)", "br"),
    ("Português", "pt"),
    ("Espanhol", "es"),
    ("Francês", "fr"),
    ("Alemão", "de"),
    ("Italiano", "it"),
    ("Russo", "ru"),
    ("Indonésio", "id"),
    ("Tailandês", "th"),
    ("Vietnamita", "vi"),
    ("Árabe", "ar"),
];

pub struct DropeScan {
    info: SourceInfo,
    net: Net,
}

impl DropeScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_529_658_920_665_636_296,
                name: "Drope Scan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Drope Scan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn fetch_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.fetch(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.fetch(url).await?.into_fetched())
    }

    async fn obras(
        &self,
        page: i32,
        parameters: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = parse_url(&format!("{API_URL}/obras"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("limit", &PAGE_SIZE.to_string());
            pairs.append_pair("offset", &((page - 1) * PAGE_SIZE).to_string());
            for (key, value) in parameters {
                pairs.append_pair(key, value);
            }
        }
        let result: ObrasDto = self.fetch_json(url.as_str()).await?;
        let has_next_page =
            result.meta.offset + i32::try_from(result.data.len()).unwrap_or(0) < result.meta.total;
        Ok(MangasPage {
            mangas: result.data.into_iter().map(ObraDto::into_manga).collect(),
            has_next_page,
        })
    }

    async fn manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let response = self.fetch(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = extract_next_data(&response.body)?;
        details.initialized = true;
        Ok(details)
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let manga_url = format!("{BASE_URL}{}", manga.url);
        let obra_id = obra_id(&manga.url);
        let request = Request::get(format!("{API_URL}/obras/{obra_id}/chapters"))
            .header("Referer", manga_url);
        let response = self.net.send(request).await?.success()?;
        let result: DataDto<ChapterListDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let mut chapters: Vec<SChapter> = result
            .data
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&obra_id))
            .collect();
        let number = |chapter: &SChapter| {
            chapter
                .number
                .as_deref()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .unwrap_or(f64::NEG_INFINITY)
        };
        chapters.sort_by(|left, right| number(right).total_cmp(&number(left)));
        Ok(chapters)
    }
}

#[async_trait]
impl Source for DropeScan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("Ordenar por", SORT_OPTIONS),
            check_group("Status de Publicação", STATUS_OPTIONS),
            check_group("Demografia", DEMOGRAPHIC_OPTIONS),
            check_group("Classificação de Conteúdo", CONTENT_RATING_OPTIONS),
            check_group("Avisos de Conteúdo", CONTENT_WARNING_OPTIONS),
            check_group("Língua Original", LANGUAGE_OPTIONS),
            Filter::Text {
                name: "Ano de Publicação".to_owned(),
                default: String::new(),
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
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.obras(page, &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let recent: DataDto<RecentPageDto> = self
            .fetch_json(&format!("{API_URL}/chapters/recent?page={page}"))
            .await?;
        let recent = recent.data;
        Ok(MangasPage {
            mangas: recent.data.into_iter().map(ObraDto::into_manga).collect(),
            has_next_page: recent.meta.current_page < recent.meta.last_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut state = FilterState::new();
        for change in filters {
            state.apply(change);
        }
        let mut parameters: Vec<(&str, String)> = Vec::new();
        if !query.trim().is_empty() {
            parameters.push(("query", query.trim().to_owned()));
        }
        if let Some(value) = SORT_OPTIONS.get(state.sort).and_then(|(_, value)| *value) {
            parameters.push(("sortBy", value.to_owned()));
        }
        push_checked(&mut parameters, "status[]", STATUS_OPTIONS, &state.statuses);
        push_checked(
            &mut parameters,
            "publicationDemographic[]",
            DEMOGRAPHIC_OPTIONS,
            &state.demographics,
        );
        push_checked(
            &mut parameters,
            "contentRating[]",
            CONTENT_RATING_OPTIONS,
            &state.content_ratings,
        );
        push_checked(
            &mut parameters,
            "contentWarning[]",
            CONTENT_WARNING_OPTIONS,
            &state.warnings,
        );
        push_checked(
            &mut parameters,
            "originalLanguage[]",
            LANGUAGE_OPTIONS,
            &state.languages,
        );
        if !state.year.trim().is_empty() {
            parameters.push(("year", state.year.trim().to_owned()));
        }
        self.obras(page, &parameters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            self.manga_details(&manga).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapter_list(&details).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let chapter_id = chapter.url.split('/').nth(3).unwrap_or("");
        let request =
            Request::get(format!("{API_URL}/chapter/{chapter_id}")).header("Referer", chapter_url);
        let response = self.net.send(request).await?.success()?;
        let result: DataDto<ChapterDetailsDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(result
            .data
            .chapter
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url(&page.path())),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing image url".to_owned())),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

#[derive(Deserialize)]
struct ObrasDto {
    data: Vec<ObraDto>,
    meta: MetaDto,
}

#[derive(Deserialize)]
struct MetaDto {
    offset: i32,
    total: i32,
}

#[derive(Deserialize)]
struct DataDto<T> {
    data: T,
}

#[derive(Deserialize)]
struct RecentPageDto {
    meta: RecentMetaDto,
    data: Vec<ObraDto>,
}

#[derive(Deserialize)]
struct RecentMetaDto {
    #[serde(rename = "CurrentPage")]
    current_page: i32,
    #[serde(rename = "LastPage")]
    last_page: i32,
}

#[derive(Deserialize)]
struct ObraDto {
    #[serde(rename = "ObraId")]
    id: String,
    #[serde(rename = "Title")]
    title: String,
    #[serde(rename = "OtherTitles")]
    other_titles: Option<Vec<OtherTitleDto>>,
    #[serde(rename = "Synopsis")]
    synopsis: Option<String>,
    #[serde(rename = "OfficialLanguage")]
    official_language: Option<String>,
    #[serde(rename = "PublicationYear")]
    year: Option<i32>,
    #[serde(rename = "DemographicTarget")]
    demographic: Option<String>,
    #[serde(rename = "Status")]
    status: Option<String>,
    #[serde(rename = "Banners")]
    banners: Option<Vec<BannerDto>>,
    #[serde(rename = "Authors")]
    authors: Option<Vec<AuthorDto>>,
    #[serde(rename = "Artists")]
    artists: Option<Vec<ArtistDto>>,
    #[serde(rename = "Formats")]
    formats: Option<Vec<FormatDto>>,
    #[serde(rename = "Genres")]
    genres: Option<Vec<GenreDto>>,
    #[serde(rename = "Themes")]
    themes: Option<Vec<ThemeDto>>,
}

impl ObraDto {
    fn into_manga(self) -> SManga {
        let thumbnail_url = self
            .banners
            .as_ref()
            .and_then(|banners| {
                banners
                    .iter()
                    .find(|banner| banner.is_primary)
                    .or_else(|| banners.first())
            })
            .and_then(BannerDto::path)
            .map(|path| image_url(&path));
        let author = self
            .authors
            .as_ref()
            .map(|authors| {
                authors
                    .iter()
                    .map(|author| author.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|author| !author.is_empty());
        let artist = self
            .artists
            .as_ref()
            .map(|artists| {
                artists
                    .iter()
                    .map(|artist| artist.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|artist| !artist.is_empty());
        let genres: Vec<_> = self
            .formats
            .iter()
            .flatten()
            .map(|v| v.name.clone())
            .chain(self.genres.iter().flatten().map(|v| v.name.clone()))
            .chain(self.themes.iter().flatten().map(|v| v.name.clone()))
            .collect();
        let genre = (!genres.is_empty()).then(|| genres.join(", "));
        let mut builder = markdown::MarkdownDescription::default();
        let demographic = self
            .demographic
            .as_deref()
            .filter(|demographic| *demographic != "Not Applicable")
            .map(str::to_owned);
        builder.info(&[self.year.map(|year| year.to_string()), demographic.clone()]);
        builder.description(self.synopsis.as_deref());
        let titles: Vec<String> = self
            .other_titles
            .unwrap_or_default()
            .iter()
            .filter_map(OtherTitleDto::name)
            .map(str::to_owned)
            .collect();
        builder.alt_titles(&titles, "Títulos alternativos");
        SManga {
            url: format!("/obras/{}", self.id),
            title: Some(self.title),
            artist,
            author,
            description: builder.build(),
            genres,
            alt_titles: titles,
            original_language: self
                .official_language
                .as_deref()
                .and_then(official_language),
            extra_info: [
                ("Ano", self.year.map(|v| v.to_string())),
                ("Demografia", demographic),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
            genre,
            status: status_code(self.status.as_deref()),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct OtherTitleDto {
    title: Option<String>,
    #[serde(rename = "Title")]
    other_title: Option<String>,
}

impl OtherTitleDto {
    fn name(&self) -> Option<&str> {
        self.title.as_deref().or(self.other_title.as_deref())
    }
}

#[derive(Deserialize)]
struct BannerDto {
    #[serde(rename = "isPrimary", default)]
    is_primary: bool,
    #[serde(rename = "Variants")]
    variants: Option<VariantsDto>,
    #[serde(rename = "SourceHigh")]
    source_high: Option<String>,
    #[serde(rename = "Source")]
    source: Option<String>,
}

impl BannerDto {
    fn path(&self) -> Option<String> {
        self.variants
            .as_ref()
            .and_then(|variants| variants.high.as_ref())
            .map(|variant| variant.source.clone())
            .or_else(|| self.source_high.clone())
            .or_else(|| self.source.clone())
    }
}

#[derive(Deserialize)]
struct VariantsDto {
    high: Option<VariantDto>,
}

#[derive(Deserialize)]
struct VariantDto {
    source: String,
}

#[derive(Deserialize)]
struct AuthorDto {
    #[serde(rename = "AuthorName")]
    name: String,
}

#[derive(Deserialize)]
struct ArtistDto {
    #[serde(rename = "ArtistName")]
    name: String,
}

#[derive(Deserialize)]
struct FormatDto {
    #[serde(rename = "FormatName")]
    name: String,
}

#[derive(Deserialize)]
struct GenreDto {
    #[serde(rename = "GenreName")]
    name: String,
}

#[derive(Deserialize)]
struct ThemeDto {
    #[serde(rename = "ThemeName")]
    name: String,
}

#[derive(Deserialize)]
struct ChapterListDto {
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    #[serde(rename = "ChapterId")]
    id: String,
    #[serde(rename = "ChapterNumber")]
    number: String,
    #[serde(rename = "ChapterName")]
    name: Option<String>,
    #[serde(rename = "CreatedAt")]
    created_at: Option<String>,
    #[serde(rename = "Groups")]
    groups: Option<Vec<GroupDto>>,
}

impl ChapterDto {
    fn to_schapter(&self, obra_id: &str) -> SChapter {
        let mut name = format!("Capítulo {}", self.number);
        let generated = name.clone();
        if let Some(title) = self.name.as_deref() {
            let title = title.trim();
            if !title.is_empty() && title != generated {
                name.push_str(" - ");
                name.push_str(title);
            }
        }
        let scanlators: Vec<_> = self
            .groups
            .iter()
            .flatten()
            .map(|group| group.name.clone())
            .collect();
        let scanlator = (!scanlators.is_empty()).then(|| scanlators.join(", "));
        SChapter {
            url: format!("/obras/{obra_id}/{}/1", self.id),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                self.number.parse::<f64>().unwrap_or(f64::NAN),
            )),
            scanlators,
            chapter_number: self.number.parse::<f32>().unwrap_or(-1.0),
            scanlator,
            date_upload: self
                .created_at
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct GroupDto {
    #[serde(rename = "Name")]
    name: String,
}

#[derive(Deserialize)]
struct ChapterDetailsDto {
    chapter: ChapterContentDto,
}

#[derive(Deserialize)]
struct ChapterContentDto {
    #[serde(rename = "ChapterContent")]
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    variants: Option<VariantsDto>,
    #[serde(rename = "sourceHigh")]
    source_high: Option<String>,
    source: Option<String>,
}

impl PageDto {
    fn path(&self) -> String {
        self.variants
            .as_ref()
            .and_then(|variants| variants.high.as_ref())
            .map(|variant| variant.source.clone())
            .or_else(|| self.source_high.clone())
            .or_else(|| self.source.clone())
            .unwrap_or_default()
    }
}

fn extract_next_data(body: &[u8]) -> Result<SManga, SourceError> {
    let doc = Html::parse_document(&String::from_utf8_lossy(body));
    let selector = Selector::parse("script#__NEXT_DATA__")
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let script = doc.select(&selector).next().ok_or_else(null_pointer)?;
    let text: String = script.text().collect();
    let value: Value =
        serde_json::from_str(&text).map_err(|error| SourceError::Other(error.to_string()))?;
    let data = value
        .get("props")
        .and_then(|props| props.get("pageProps"))
        .and_then(|page| page.get("data"))
        .filter(|data| data.get("ObraId").is_some() && data.get("Chapters").is_some())
        .ok_or_else(null_pointer)?;
    let obra: ObraDto = serde_json::from_value(data.clone())
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(obra.into_manga())
}

fn null_pointer() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("Active") => 1,
        Some("Completed") => 2,
        Some("Hiatus") => 6,
        Some("Cancelled") => 5,
        _ => 0,
    }
}

fn obra_id(url: &str) -> String {
    url.trim_end_matches('/')
        .split('/')
        .nth(2)
        .unwrap_or("")
        .to_owned()
}

fn image_url(path: &str) -> String {
    Url::parse(CDN_URL)
        .ok()
        .and_then(|base| base.join(path).ok())
        .map_or_else(|| path.to_owned(), |url| url.to_string())
}

fn parse_url(raw: &str) -> Result<Url, SourceError> {
    Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))
}

fn select_filter(name: &str, options: &[(&str, Option<&str>)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn check_group(name: &str, options: &[(&str, &str)]) -> Filter {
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

fn push_checked<'a>(
    parameters: &mut Vec<(&'a str, String)>,
    key: &'a str,
    options: &[(&str, &str)],
    states: &[bool],
) {
    for ((_, value), checked) in options.iter().zip(states) {
        if *checked {
            parameters.push((key, (*value).to_owned()));
        }
    }
}

struct FilterState {
    sort: usize,
    statuses: Vec<bool>,
    demographics: Vec<bool>,
    content_ratings: Vec<bool>,
    warnings: Vec<bool>,
    languages: Vec<bool>,
    year: String,
}

impl FilterState {
    fn new() -> Self {
        Self {
            sort: 0,
            statuses: vec![false; STATUS_OPTIONS.len()],
            demographics: vec![false; DEMOGRAPHIC_OPTIONS.len()],
            content_ratings: vec![false; CONTENT_RATING_OPTIONS.len()],
            warnings: vec![false; CONTENT_WARNING_OPTIONS.len()],
            languages: vec![false; LANGUAGE_OPTIONS.len()],
            year: String::new(),
        }
    }

    fn apply(&mut self, change: &FilterChange) {
        match change.position {
            0 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                {
                    self.sort = index;
                }
            }
            1 => apply_checkbox(&mut self.statuses, change),
            2 => apply_checkbox(&mut self.demographics, change),
            3 => apply_checkbox(&mut self.content_ratings, change),
            4 => apply_checkbox(&mut self.warnings, change),
            5 => apply_checkbox(&mut self.languages, change),
            6 => {
                if let Some(value) = &change.text_state {
                    self.year.clone_from(value);
                }
            }
            _ => {}
        }
    }
}

fn apply_checkbox(target: &mut [bool], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let Some(checked) = inner.check_box_state
        && let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(position)
    {
        *slot = checked;
    }
}

fn official_language(raw: &str) -> Option<String> {
    let code = raw.to_lowercase();
    match code.as_str() {
        "" => None,
        "hk" => Some("zh-HK".into()),
        "gb" => Some("en".into()),
        "br" => Some("pt-BR".into()),
        "jp" | "kr" | "cn" => ext_common::metadata::country_language(&code).map(str::to_owned),
        _ => Some(code),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obra_ids_come_from_the_second_path_segment() {
        assert_eq!(
            obra_id("/obras/002f0e5c-7621-454d-997f-2fc2eb347da9"),
            "002f0e5c-7621-454d-997f-2fc2eb347da9"
        );
        assert_eq!(obra_id(""), "");
    }

    #[test]
    fn chapter_names_skip_the_duplicated_generated_title() {
        let chapter = ChapterDto {
            id: "x".to_owned(),
            number: "5".to_owned(),
            name: Some("Capítulo 5".to_owned()),
            created_at: None,
            groups: None,
        };
        assert_eq!(chapter.to_schapter("obra").name, "Capítulo 5");
        let named = ChapterDto {
            name: Some("Extra".to_owned()),
            ..chapter
        };
        assert_eq!(named.to_schapter("obra").name, "Capítulo 5 - Extra");
    }

    #[test]
    fn image_paths_resolve_against_the_cdn() {
        assert_eq!(
            image_url("covers/a.webp"),
            "https://bucket-1.dropescan.com/covers/a.webp"
        );
    }
}
