use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Europe::Istanbul;
use ext_common::api::{
    ExtraInfo, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, STATUS_COMPLETED, STATUS_DROPPED,
    STATUS_ON_HIATUS, STATUS_ONGOING, STATUS_UNKNOWN, STATUS_UPCOMING, Source, SourceError,
    SourceInfo, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::Mutex;
use url::Url;

use crate::html::{abs_url, document_base, jsoup_text, largest_copy, parse_selector};

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Son Güncellenen", "updated"),
    ("Yeni Eklenen", "newest"),
    ("İlk Eklenen", "oldest"),
    ("Ad: A-Z", "az"),
    ("Ad: Z-A", "za"),
    ("En Yüksek Puan", "score"),
    ("En Çok Okunan", "popular"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Devam ediyor", "Ongoing"),
    ("Ara verildi", "Hiatus"),
    ("Bırakıldı", "Dropped"),
    ("Askıya alındı", "Suspended"),
    ("Yazar arası", "Author Hiatus"),
    ("Yakında başlayacak", "Coming Soon"),
    ("Sezon finali", "Season End"),
    ("Final", "Completed"),
];

const FORMAT_OPTIONS: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("Comic", "Comic"),
];

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Clone)]
struct FilterData {
    portals: Vec<(String, String)>,
    genres: Vec<(String, String)>,
}

pub(crate) struct SniperConfig {
    pub(crate) id: i64,
    pub(crate) name: &'static str,
    pub(crate) lang: &'static str,
    pub(crate) base_url: &'static str,
}

pub struct SniperReader {
    config: SniperConfig,
    info: SourceInfo,
    net: Net,
    _clock: Clock,
    filter_data: Mutex<Option<FilterData>>,
}

impl SniperReader {
    pub(crate) fn new(config: SniperConfig, net: Net, clock: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.to_owned(),
            lang: config.lang.to_owned(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.to_owned()),
            home_url: Some(config.base_url.to_owned()),
        };
        Self {
            config,
            info,
            net,
            _clock: clock,
            filter_data: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_catalogue(
        &self,
        page: i32,
        params: &[(String, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/manga/", self.config.base_url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if page > 1 {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            segments.pop_if_empty();
            segments.push("page");
            segments.push(&page.to_string());
            segments.push("");
        }
        {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in params {
                pairs.append_pair(key, value);
            }
        }
        let (document, base) = self.get_document(url.as_str()).await?;
        let card_sel = parse_selector(".nk-catalog-card")?;
        let format_sel = parse_selector(".nk-catalog-format")?;
        let next_sel = parse_selector("a[aria-label=\"Sonraki sayfa\"]")?;
        let mut mangas = Vec::new();
        for card in document.select(&card_sel) {
            if card
                .select(&format_sel)
                .next()
                .is_some_and(|el| jsoup_text(el) == "Novel")
            {
                continue;
            }
            mangas.push(card_to_smanga(card, &base)?);
        }
        let has_next_page = document.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn load_filter_data(&self) -> Result<FilterData, SourceError> {
        let cached = self.filter_data.lock().await.clone();
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let data = {
            let (document, _) = self
                .get_document(&format!("{}/manga/", self.config.base_url))
                .await?;
            let portal_sel = parse_selector("select[name=nk_portal] option")?;
            let label_sel = parse_selector("label")?;
            let input_sel = parse_selector("input[name^=nk_genres]")?;

            let mut portals: Vec<(String, String)> = Vec::new();
            for option in document.select(&portal_sel) {
                let name = jsoup_text(option);
                if name == "Novel" {
                    continue;
                }
                let value = option.attr("value").unwrap_or("").to_owned();
                if let Some(existing) = portals.iter_mut().find(|(k, _)| *k == name) {
                    existing.1 = value;
                } else {
                    portals.push((name, value));
                }
            }

            let mut genres: Vec<(String, String)> = Vec::new();
            for label in document.select(&label_sel) {
                if let Some(input) = label.select(&input_sel).next() {
                    let name = jsoup_text(label);
                    let value = input.attr("value").unwrap_or("").to_owned();
                    if let Some(existing) = genres.iter_mut().find(|(k, _)| *k == name) {
                        existing.1 = value;
                    } else {
                        genres.push((name, value));
                    }
                }
            }
            FilterData { portals, genres }
        };
        *self.filter_data.lock().await = Some(data.clone());
        Ok(data)
    }

    fn build_filters(data: Option<&FilterData>) -> Vec<Filter> {
        let mut filters = vec![Filter::Select {
            name: "Sıralama".to_owned(),
            values: SORT_OPTIONS.iter().map(|(n, _)| (*n).to_owned()).collect(),
            default: 0,
        }];
        if let Some(data) = data {
            filters.push(Filter::Select {
                name: "Portal".to_owned(),
                values: data.portals.iter().map(|(n, _)| n.clone()).collect(),
                default: 0,
            });
        }
        filters.push(Filter::Select {
            name: "Durum".to_owned(),
            values: STATUS_OPTIONS
                .iter()
                .map(|(n, _)| (*n).to_owned())
                .collect(),
            default: 0,
        });
        filters.push(Filter::Select {
            name: "Format".to_owned(),
            values: FORMAT_OPTIONS
                .iter()
                .map(|(n, _)| (*n).to_owned())
                .collect(),
            default: 0,
        });
        if let Some(data) = data {
            filters.push(Filter::Group {
                name: "Türler".to_owned(),
                filters: data
                    .genres
                    .iter()
                    .map(|(name, _)| Filter::CheckBox {
                        name: name.clone(),
                        default: false,
                    })
                    .collect(),
            });
        } else {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        filters
    }

    fn build_search_params(
        query: &str,
        filters: &[FilterChange],
        data: &FilterData,
    ) -> Vec<(String, String)> {
        let mut params = vec![("nk_portal".to_owned(), "all".to_owned())];
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            params.push(("nk_q".to_owned(), trimmed.to_owned()));
        }
        let sort_state = select_state(filters, 0);
        if let Some((_, value)) = SORT_OPTIONS.get(sort_state)
            && !value.is_empty()
        {
            set_query_param(&mut params, "nk_sort", value);
        }
        let portal_state = select_state(filters, 1);
        if let Some((_, value)) = data.portals.get(portal_state)
            && !value.is_empty()
        {
            set_query_param(&mut params, "nk_portal", value);
        }
        let status_state = select_state(filters, 2);
        if let Some((_, value)) = STATUS_OPTIONS.get(status_state)
            && !value.is_empty()
        {
            set_query_param(&mut params, "nk_status", value);
        }
        let format_state = select_state(filters, 3);
        if let Some((_, value)) = FORMAT_OPTIONS.get(format_state)
            && !value.is_empty()
        {
            set_query_param(&mut params, "nk_format", value);
        }
        let group_changes: Vec<&FilterChange> = filters
            .iter()
            .filter(|change| change.position == 4)
            .filter_map(|change| change.group_change.as_deref())
            .collect();
        if !group_changes.is_empty() {
            let mut idx = 0_usize;
            for (pos, (_, id)) in data.genres.iter().enumerate() {
                let checked = group_changes
                    .iter()
                    .find(|child| usize::try_from(child.position).ok() == Some(pos))
                    .and_then(|child| child.check_box_state)
                    .unwrap_or(false);
                if checked {
                    params.push((format!("nk_genres[{idx}]"), id.clone()));
                    idx += 1;
                }
            }
        }
        params
    }
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn set_query_param(params: &mut Vec<(String, String)>, key: &str, value: &str) {
    params.retain(|(existing, _)| existing != key);
    params.push((key.to_owned(), value.to_owned()));
}

fn card_to_smanga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = parse_selector("a")?;
    let title_sel = parse_selector("h3, strong")?;
    let img_sel = parse_selector("img")?;
    let link = card
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
    let title = card
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
    let full_url = abs_url(base, link, "href");
    let path = Url::parse(&full_url)
        .map_err(|error| SourceError::Other(error.to_string()))?
        .path()
        .to_owned();
    let thumbnail_url = card
        .select(&img_sel)
        .next()
        .map(|img| largest_copy(base, img));
    Ok(SManga {
        url: path,
        title: Some(jsoup_text(title)),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..SManga::default()
    })
}

fn info_value(document: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let span_sel = parse_selector(".nk-series-facts span")?;
    for span in document.select(&span_sel) {
        if jsoup_text(span).contains(label) {
            for sibling in span.next_siblings() {
                if let Some(el) = ElementRef::wrap(sibling) {
                    if el.value().name() == "b" {
                        let text = jsoup_text(el);
                        return Ok((!text.is_empty()).then_some(text));
                    }
                    break;
                }
            }
        }
    }
    Ok(None)
}

fn parse_extra_info(document: &Html) -> Result<Vec<ExtraInfo>, SourceError> {
    let mut years = Vec::new();
    let mut publishers = Vec::new();
    for value in [
        info_value(document, "Yayın yılı")?,
        info_value(document, "Yayıncı / Dergi")?,
    ]
    .into_iter()
    .flatten()
    {
        if value.parse::<i32>().is_ok() {
            years.push(value);
        } else {
            publishers.push(value);
        }
    }
    let mut extra_info = Vec::new();
    if !years.is_empty() {
        extra_info.push(ExtraInfo {
            label: "Yayın yılı".to_owned(),
            value: years.join(", "),
        });
    }
    if !publishers.is_empty() {
        extra_info.push(ExtraInfo {
            label: "Yayıncı / Dergi".to_owned(),
            value: publishers.join(", "),
        });
    }
    if let Some(day) = info_value(document, "Yayın günü")? {
        extra_info.push(ExtraInfo {
            label: "Yayın günü".to_owned(),
            value: day,
        });
    }
    Ok(extra_info)
}

fn parse_details(document: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let h1_sel = parse_selector("h1")?;
    let alt_sel = parse_selector(".nk-alt")?;
    let poster_sel = parse_selector("img.nk-series-poster")?;
    let banner_sel = parse_selector("img.sr-series-banner")?;
    let rating_sel = parse_selector(".nk-rating small")?;
    let desc_sel = parse_selector(".nk-series-desc")?;
    let genres_sel = parse_selector(".nk-genres a")?;

    let title = document
        .select(&h1_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let format = info_value(document, "Format")?;
    let cover = document
        .select(&poster_sel)
        .next()
        .map(|img| largest_copy(base, img));
    let banner = document
        .select(&banner_sel)
        .next()
        .map(|img| largest_copy(base, img))
        .filter(|b| Some(b.as_str()) != cover.as_deref());
    let alt_titles: Vec<String> = document
        .select(&alt_sel)
        .next()
        .map_or_else(String::new, jsoup_text)
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty() && *part != title)
        .map(str::to_owned)
        .collect();

    let status = match info_value(document, "Durum")?.as_deref() {
        Some("Devam ediyor") => STATUS_ONGOING,
        Some("Final") => STATUS_COMPLETED,
        Some("Ara verildi" | "Askıya alındı" | "Yazar arası" | "Sezon finali") => {
            STATUS_ON_HIATUS
        }
        Some("Bırakıldı") => STATUS_DROPPED,
        Some("Yakında başlayacak") => STATUS_UPCOMING,
        _ => STATUS_UNKNOWN,
    };

    let rating = document
        .select(&rating_sel)
        .next()
        .map(jsoup_text)
        .and_then(|text| {
            text.trim_matches(|ch| ch == '(' || ch == ')')
                .parse::<f64>()
                .ok()
        })
        .filter(|val| *val > 0.0)
        .and_then(|val| rating_from_scale(val, 10.0, None));

    let mut desc = MarkdownDescription::default();
    if let Some(el) = document.select(&desc_sel).next() {
        desc.description_html(&el.inner_html(), base.as_str(), false);
    }

    let mut genres = Vec::new();
    if let Some(fmt) = &format {
        genres.push(fmt.clone());
    }
    for link in document.select(&genres_sel) {
        let name = jsoup_text(link);
        if !name.is_empty() && !genres.contains(&name) {
            genres.push(name);
        }
    }

    let extra_info = parse_extra_info(document)?;

    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url: cover,
        banner,
        author: info_value(document, "Yazar")?,
        artist: info_value(document, "Çizer")?,
        status,
        original_language: format
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned),
        rating,
        description: desc.build(),
        genre: None,
        genres,
        extra_info,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let chapter_sel = parse_selector("a[data-sr-chapter]")?;
    let name_sel = parse_selector("strong")?;
    let time_sel = parse_selector("time")?;
    let mut chapters = Vec::new();
    for chapter in document.select(&chapter_sel) {
        let full_url = abs_url(base, chapter, "href");
        let path = Url::parse(&full_url)
            .map_err(|error| SourceError::Other(error.to_string()))?
            .path()
            .to_owned();
        let name = chapter
            .select(&name_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date_upload = chapter
            .select(&time_sel)
            .next()
            .map(jsoup_text)
            .map_or(0, |text| parse_date(&text));
        chapters.push(SChapter {
            url: path,
            name,
            chapter_number: -1.0,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%d.%m.%Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Istanbul
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

#[async_trait]
impl Source for SniperReader {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let params = vec![
            ("nk_portal".to_owned(), "all".to_owned()),
            ("nk_sort".to_owned(), "popular".to_owned()),
        ];
        self.get_catalogue(page, &params).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let params = vec![
            ("nk_portal".to_owned(), "all".to_owned()),
            ("nk_sort".to_owned(), "updated".to_owned()),
        ];
        self.get_catalogue(page, &params).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let data = self.load_filter_data().await?;
        let params = Self::build_search_params(query, filters, &data);
        self.get_catalogue(page, &params).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.filter_data.lock().await.clone();
        if let Some(data) = cached {
            return Ok(Self::build_filters(Some(&data)));
        }
        let initial = Self::build_filters(None);
        let _preload = self.load_filter_data().await;
        Ok(initial)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.config.base_url, manga.url);
        let (document, base) = self.get_document(&url).await?;
        let updated = parse_details(&document, &base, &manga.url)?;
        let chapters = parse_chapters(&document, &base)?;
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
        let manga_url = manga.map(|item| format!("{}{}", self.config.base_url, item.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{}{}", self.config.base_url, chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}{}", self.config.base_url, chapter.url);
        let (document, base) = self.get_document(&url).await?;
        let img_sel = parse_selector("[data-image-reader] img")?;
        let mut pages = Vec::new();
        for (idx, img) in document.select(&img_sel).enumerate() {
            let index =
                i32::try_from(idx).map_err(|error| SourceError::Other(error.to_string()))?;
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let image = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        let Ok(base) = Url::parse(self.config.base_url) else {
            return Ok(false);
        };
        Ok(parsed.host_str() == base.host_str())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|_err| SourceError::NotFound)?;
        let base = Url::parse(self.config.base_url).map_err(|_err| SourceError::NotFound)?;
        if parsed.host_str() != base.host_str() {
            return Err(SourceError::NotFound);
        }
        let segments: Vec<&str> = parsed
            .path_segments()
            .map_or_else(Vec::new, Iterator::collect);
        let series_url = if segments.first().copied() == Some("manga") {
            parsed
        } else {
            let (doc, doc_base) = self.get_document(url).await?;
            let link_sel = parse_selector("a.nk-reader-series")?;
            let link = doc.select(&link_sel).next().ok_or(SourceError::NotFound)?;
            let href = abs_url(&doc_base, link, "href");
            Url::parse(&href).map_err(|_err| SourceError::NotFound)?
        };
        let series_segments: Vec<&str> = series_url
            .path_segments()
            .map_or_else(Vec::new, Iterator::collect);
        let slug = series_segments.get(1).copied().unwrap_or("");
        if slug.is_empty() || slug == "page" {
            return Err(SourceError::NotFound);
        }
        let stub = SManga {
            url: format!("/manga/{slug}/"),
            title: Some(String::new()),
            ..SManga::default()
        };
        let update = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(ResolvedResource::Manga {
            manga: update.manga,
            chapter: None,
        })
    }
}
