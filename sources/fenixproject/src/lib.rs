#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{Element, ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://fenixproject.website";
const SOURCE_ID: i64 = 8_852_449_878_379_679_769;
const DETAIL_CHAPTER_LIMIT: usize = 10;

static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"capitulo-(\d+(?:\.\d+)?)").ok());
static DATE_LINE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\d{2}/\d{2}/\d{4}$").ok());

const GENRES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Adaptação", "12"),
    ("Amigos de Infância", "14"),
    ("Angústia", "15"),
    ("Animais", "51"),
    ("Aventura", "2"),
    ("Ação", "1"),
    ("Casamento Arranjado", "17"),
    ("Comédia", "3"),
    ("Conto", "18"),
    ("Dark Romance", "9"),
    ("Demônios", "50"),
    ("Drama", "4"),
    ("Escolar", "19"),
    ("Escritório", "20"),
    ("Familia", "48"),
    ("Fantasia", "5"),
    ("Ficção Científica", "49"),
    ("Harém Reverso", "24"),
    ("Histórico", "11"),
    ("Josei", "25"),
    ("Magia", "26"),
    ("Mistério", "6"),
    ("Moderno", "10"),
    ("Médico", "38"),
    ("Oneshot", "29"),
    ("Redenção", "30"),
    ("Reencarnação", "31"),
    ("Romance", "7"),
    ("Shoujo", "33"),
    ("Shounen", "34"),
    ("Slice of Life", "35"),
    ("Sobrenatural", "36"),
    ("Stalker", "37"),
    ("Terror", "8"),
    ("Tragédia", "39"),
    ("Traição", "40"),
    ("Transmigração", "41"),
    ("Troca de Corpos", "42"),
    ("Vampiro", "43"),
    ("Viagem no Tempo", "44"),
    ("Vingança", "47"),
    ("Yuri", "46"),
];

pub struct FenixProject {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(el) = doc.select(&sel).next()
        && let Some(href) = el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%d/%m/%Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(offset) = FixedOffset::west_opt(3 * 3600) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .single()
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn chapter_number(href: &str) -> Option<f32> {
    CHAPTER_NUMBER_RE
        .as_ref()?
        .captures(href)?
        .get(1)?
        .as_str()
        .parse::<f32>()
        .ok()
}

fn format_number(number: f32) -> String {
    number.to_string().trim_end_matches(".0").to_owned()
}

fn card_date(card: ElementRef<'_>) -> Option<String> {
    card.select(&selector("span").ok()?)
        .map(jsoup_text)
        .find(|text| DATE_LINE_RE.as_ref().is_some_and(|re| re.is_match(text)))
}

fn detail_chapter(card: ElementRef<'_>) -> Option<SChapter> {
    let link = card
        .select(&selector("a[href*='/capitulo-']").ok()?)
        .next()?;
    let href = link.attr("href").unwrap_or_default().to_owned();
    let number = chapter_number(&href);
    let date = card_date(card);
    let name = card
        .select(&selector("span[title]").ok()?)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .or_else(|| number.map(|value| format!("Capítulo {}", format_number(value))))
        .unwrap_or_else(|| "Capítulo".to_owned());
    let mut chapter = SChapter {
        url: href,
        name,
        date_upload: date.map_or(0, |text| parse_date(&text)),
        ..SChapter::default()
    };
    if let Some(value) = number {
        chapter.chapter_number = value;
        chapter.number = Some(ext_common::metadata::chapter_number_string(f64::from(
            value,
        )));
    }
    Some(chapter)
}

impl FenixProject {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Fenix Project".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Fenix Project ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response: Response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let cards_sel = selector("#works-grid > div")?;
        let next_sel = selector("a[rel=next]")?;
        let mangas = doc
            .select(&cards_sel)
            .filter_map(|card| parse_card(card, &base))
            .collect();
        let has_next_page = doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn details(&self, manga: &SManga) -> Result<(Html, Url), SourceError> {
        self.get_doc(format!("{BASE_URL}/manga/{}", manga.url))
            .await
    }
}

fn parse_card(card: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let link = card
        .select(&Selector::parse("a[href^='/manga/']").ok()?)
        .next()?;
    let slug = link
        .attr("href")
        .unwrap_or_default()
        .trim_start_matches("/manga/")
        .trim_matches('/')
        .to_owned();
    let image = card.select(&Selector::parse("img").ok()?).next();
    let title = card
        .select(&Selector::parse("h3").ok()?)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .or_else(|| {
            image
                .and_then(|img| img.attr("alt"))
                .map(|alt| alt.trim().to_owned())
                .filter(|alt| !alt.is_empty())
        })?;
    if slug.is_empty() {
        return None;
    }
    Some(SManga {
        url: slug,
        title: Some(title),
        thumbnail_url: image.map(|img| abs_url(base, img, "src")),
        ..SManga::default()
    })
}

fn detail_fields(doc: &Html) -> Vec<(String, String)> {
    let Ok(sel) = Selector::parse("dl dt") else {
        return Vec::new();
    };
    doc.select(&sel)
        .map(|term| {
            let value = term
                .next_sibling_element()
                .map_or_else(String::new, jsoup_text);
            (jsoup_text(term), value)
        })
        .collect()
}

fn field<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
        .filter(|value| *value != "—")
}

fn parse_status(status: Option<&str>) -> i32 {
    let value = status.unwrap_or_default().to_lowercase();
    if value.contains("andamento") {
        1
    } else if value.contains("conclu") {
        2
    } else if value.contains("hiato") {
        6
    } else if value.contains("cancel") {
        5
    } else {
        0
    }
}

fn parse_details(doc: &Html, base: &Url, manga: &mut SManga) {
    if let Ok(sel) = Selector::parse("main h1")
        && let Some(title) = doc.select(&sel).next()
    {
        manga.title = Some(jsoup_text(title));
    }
    if let Ok(sel) = Selector::parse("main img[alt]:not([alt=''])") {
        manga.thumbnail_url = doc.select(&sel).next().map(|img| abs_url(base, img, "src"));
    }
    let fields = detail_fields(doc);
    manga.author = field(&fields, "Autor").map(str::to_owned);
    manga.artist = field(&fields, "Artista").map(str::to_owned);
    manga.status = parse_status(field(&fields, "Status"));
    if let Ok(sel) = Selector::parse("a[href*='genero=']") {
        manga.genres = doc.select(&sel).map(jsoup_text).collect();
    }
    manga.description = selector("h2").ok().and_then(|sel| {
        doc.select(&sel)
            .find(|heading| jsoup_text(*heading) == "Sinopse")
            .and_then(|heading| heading.next_sibling_element())
            .map(jsoup_text)
    });
}

enum ChapterPlan {
    Detail(Vec<SChapter>),
    Full {
        dates: Vec<(String, i64)>,
        latest: String,
        cards: Vec<SChapter>,
    },
}

fn plan_chapters(doc: &Html, base: &Url) -> Result<ChapterPlan, SourceError> {
    let cards: Vec<ElementRef<'_>> = doc.select(&selector("div[id^='chapter-card-']")?).collect();
    if cards.len() < DETAIL_CHAPTER_LIMIT {
        return Ok(ChapterPlan::Detail(
            cards.into_iter().filter_map(detail_chapter).collect(),
        ));
    }

    let link_sel = selector("a[href*='/capitulo-']")?;
    let mut dates: Vec<(String, i64)> = Vec::new();
    for card in &cards {
        let Some(href) = card
            .select(&link_sel)
            .next()
            .and_then(|link| link.attr("href"))
            .map(str::to_owned)
        else {
            continue;
        };
        if let Some(date) = card_date(*card) {
            dates.push((href, parse_date(&date)));
        }
    }

    let latest = cards
        .first()
        .and_then(|card| card.select(&link_sel).next())
        .map(|link| abs_url(base, link, "href"))
        .filter(|url| !url.is_empty());
    match latest {
        Some(latest) => Ok(ChapterPlan::Full {
            dates,
            latest,
            cards: cards.into_iter().filter_map(detail_chapter).collect(),
        }),
        None => Ok(ChapterPlan::Detail(
            cards.into_iter().filter_map(detail_chapter).collect(),
        )),
    }
}

fn full_chapters(doc: &Html, dates: &[(String, i64)]) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters: Vec<SChapter> = doc
        .select(&selector("#chapter-select-top a[href*='/capitulo-']")?)
        .map(|link| {
            let href = link.attr("href").unwrap_or_default().to_owned();
            let number = chapter_number(&href);
            let text = jsoup_text(link);
            let name = if text.is_empty() {
                number.map_or_else(
                    || "Capítulo".to_owned(),
                    |value| format!("Capítulo {}", format_number(value)),
                )
            } else {
                text
            };
            let mut chapter = SChapter {
                date_upload: dates
                    .iter()
                    .rev()
                    .find(|(key, _)| *key == href)
                    .map_or(0, |(_, date)| *date),
                url: href,
                name,
                ..SChapter::default()
            };
            if let Some(value) = number {
                chapter.chapter_number = value;
                chapter.number = Some(ext_common::metadata::chapter_number_string(f64::from(
                    value,
                )));
            }
            chapter
        })
        .collect();
    chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
    Ok(chapters)
}

#[async_trait]
impl Source for FenixProject {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "O gênero é ignorado ao buscar por texto".to_owned(),
            },
            Filter::Select {
                name: "Gênero".to_owned(),
                values: GENRES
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
        self.fetch_listing(format!("{BASE_URL}/manhwas?pagina={page}"))
            .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other(
            "UnsupportedOperationException".to_owned(),
        ))
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/pesquisar"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut()
                .append_pair("q", query.trim())
                .append_pair("pagina", &page.to_string());
            return self.fetch_listing(url.to_string()).await;
        }
        let state = filters
            .iter()
            .rev()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        match GENRES
            .get(state)
            .map(|(_, id)| *id)
            .filter(|id| !id.is_empty())
        {
            Some(genre) => {
                self.fetch_listing(format!("{BASE_URL}/manhwas?genero={genre}&pagina={page}"))
                    .await
            }
            None => {
                self.fetch_listing(format!("{BASE_URL}/manhwas?pagina={page}"))
                    .await
            }
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, plan) = {
            let (doc, base) = self.details(&manga).await?;
            let mut details = manga;
            parse_details(&doc, &base, &mut details);
            if !fetch_chapters {
                return Ok(MangaUpdate {
                    manga: details,
                    chapters,
                    related: None,
                });
            }
            (details, plan_chapters(&doc, &base)?)
        };
        let chapters = match plan {
            ChapterPlan::Detail(list) => list,
            ChapterPlan::Full {
                dates,
                latest,
                cards,
            } => {
                let response = self.net.send(Request::get(latest)).await?.success()?;
                let doc = Html::parse_document(&response.text());
                let list = full_chapters(&doc, &dates)?;
                if list.is_empty() { cards } else { list }
            }
        };
        let mut details = details;
        details.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        Ok(doc
            .select(&selector("img[alt^='Página ']")?)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
                music_key: None,
            })
            .collect())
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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
    fn parses_chapter_numbers() {
        assert_eq!(chapter_number("/manga/x/capitulo-49"), Some(49.0));
        assert_eq!(chapter_number("/manga/x/capitulo-12.5"), Some(12.5));
        assert_eq!(chapter_number("/manga/x/capitulo-"), None);
        assert_eq!(chapter_number("https://site/manga/x/capitulo-7"), Some(7.0));
    }

    #[test]
    fn formats_chapter_numbers_like_kotlin() {
        assert_eq!(format_number(49.0), "49");
        assert_eq!(format_number(3.5), "3.5");
    }

    #[test]
    fn parses_site_dates_at_sao_paulo_midnight() {
        assert_eq!(parse_date("05/12/2026"), 1_796_439_600_000);
        assert_eq!(parse_date("01/01/2020"), 1_577_847_600_000);
        assert_eq!(parse_date("nonsense"), 0);
    }

    #[test]
    fn date_line_matches_whole_text() {
        let re = DATE_LINE_RE.as_ref().expect("regex");
        assert!(re.is_match("05/12/2026"));
        assert!(!re.is_match("05/12/2026 extra"));
    }
}
