mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    ExtraInfo, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    SChapter, SManga, Source, SourceError, SourceInfo, TriState, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://one.mgkomik.to";
const SOURCE_ID: i64 = 385_263_422_541_320_229;

const SORTS: &[(&str, &str)] = &[
    ("Relevan", ""),
    ("Update Terbaru", "latest"),
    ("Trending", "trending"),
    ("Paling Dilihat", "views"),
    ("Rating", "rating"),
    ("Chapter Terbanyak", "chapters"),
    ("Baru Ditambahkan", "new"),
    ("A-Z", "alphabet"),
    ("Z-A", "za"),
];

const TYPES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
];

const OPERATORS: &[(&str, &str)] = &[("Salah satu genre", ""), ("Semua genre", "and")];

#[derive(Debug, Clone, Default)]
struct FilterData {
    genres: Vec<(String, String)>,
    years: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct BrowseDto {
    html: String,
    page: i32,
    pages: i32,
}

pub struct MGKomik {
    info: SourceInfo,
    net: Net,
    filter_data: Mutex<Option<FilterData>>,
}

impl MGKomik {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MG Komik".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MG Komik ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            filter_data: Mutex::new(None),
        }
    }

    fn manga_url(path: &str) -> String {
        format!("{BASE_URL}/{}", path.trim_start_matches('/'))
    }

    fn cached_filter_data(&self) -> Option<FilterData> {
        self.filter_data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn browse(
        &self,
        page: i32,
        params: &[(String, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut pairs = params.to_vec();
        pairs.push(("page".to_owned(), page.to_string()));
        let query: Vec<String> = pairs
            .iter()
            .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
            .collect();
        let url = format!("{BASE_URL}/api/browse?{}", query.join("&"));
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let data: BrowseDto = serde_json::from_slice(&response.body)
            .map_err(|err| SourceError::Other(err.to_string()))?;
        let base = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        let doc = Html::parse_fragment(&data.html);
        let card_sel = parse_selector("article.card")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            mangas.push(manga_from_card(card, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: data.page < data.pages,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn encode(part: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn path_of(href: &str) -> String {
    if href.starts_with("http") {
        Url::parse(href).map_or_else(|_| href.to_owned(), |url| url.path().to_owned())
    } else {
        href.to_owned()
    }
}

fn manga_from_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let cover_sel = parse_selector("a.card-cover")?;
    let title_sel = parse_selector(".card-title")?;
    let img_sel = parse_selector("img")?;
    let cover = card
        .select(&cover_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing card cover".to_owned()))?;
    let title = card
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
    let thumbnail_url = cover
        .select(&img_sel)
        .find(|img| img.parent().is_some_and(|p| p.id() == cover.id()))
        .map(|img| abs_url(base, img, "src"));
    Ok(SManga {
        url: path_of(&abs_url(base, cover, "href")),
        title: Some(title),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn parse_info_table(doc: &Html) -> Result<HashMap<String, String>, SourceError> {
    let row_sel = parse_selector("dl.info-table > div")?;
    let term_sel = parse_selector("dt")?;
    let value_sel = parse_selector("dd")?;
    let mut info = HashMap::new();
    for row in doc.select(&row_sel) {
        if let (Some(dt), Some(dd)) = (row.select(&term_sel).next(), row.select(&value_sel).next())
        {
            let value = jsoup_text(dd);
            if !value.is_empty() && value != "-" {
                info.insert(jsoup_text(dt), value);
            }
        }
    }
    Ok(info)
}

fn parse_manga_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let info = parse_info_table(doc)?;
    let title_sel = parse_selector("h1.d-title")?;
    let cover_sel = parse_selector("#dCover")?;
    let syn_sel = parse_selector(".info-syn .syn-body")?;
    let avg_sel = parse_selector("#rateAvg")?;
    let votes_sel = parse_selector("#rateVotes")?;
    let alt_sel = parse_selector(".info-alts li")?;
    let genre_sel = parse_selector(".d-genres a.chip")?;
    let status_sel = parse_selector(".d-badges [class*=st-txt-]")?;

    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|el| abs_url(base, el, "src"));
    let mut desc = MarkdownDescription::default();
    if let Some(body) = doc.select(&syn_sel).next() {
        desc.description_html(&body.inner_html(), base.as_str(), false);
    }
    let avg = doc
        .select(&avg_sel)
        .next()
        .and_then(|el| jsoup_text(el).parse::<f64>().ok());
    let votes = doc.select(&votes_sel).next().and_then(|el| {
        jsoup_text(el)
            .split(' ')
            .next()
            .and_then(|v| v.parse::<i32>().ok())
    });
    let rating = avg.and_then(|value| rating_from_scale(value, 5.0, votes));
    let extra_info = info.get("Rilis").map_or_default(|value| {
        vec![ExtraInfo {
            label: "Rilis".to_owned(),
            value: value.clone(),
        }]
    });
    let alt_titles: Vec<String> = doc.select(&alt_sel).map(jsoup_text).collect();
    let genres: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
    let genre = (!genres.is_empty()).then(|| genres.join(", "));
    let status = match doc
        .select(&status_sel)
        .next()
        .map(|el| jsoup_text(el).to_lowercase())
        .as_deref()
    {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        _ => 0,
    };
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        thumbnail_url,
        author: info.get("Author").cloned(),
        artist: info.get("Artist").cloned(),
        description: desc.build(),
        genre,
        genres,
        status,
        rating,
        extra_info,
        alt_titles,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = parse_selector("#chList > li")?;
    let link_sel = parse_selector("a")?;
    let name_sel = parse_selector(".ch-name")?;
    let time_sel = parse_selector("time")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let Some(title_node) = link.select(&name_sel).next() else {
            continue;
        };
        let parsed = item
            .attr("data-n")
            .and_then(|raw| raw.parse::<f64>().ok())
            .filter(|n| n.is_finite());
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is legacy f32 alongside string number"
        )]
        let chapter_number = parsed.map_or(-1.0, |n| n as f32);
        let date_upload = link
            .select(&time_sel)
            .next()
            .and_then(|el| el.attr("datetime"))
            .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
            .map_or(0, |dt| dt.timestamp_millis());
        chapters.push(SChapter {
            url: path_of(&abs_url(base, link, "href")),
            name: jsoup_text(title_node),
            chapter_number,
            number: Some(chapter_number_string(parsed.unwrap_or(f64::NAN))),
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn select_value<'a>(
    changes: &[FilterChange],
    position: i32,
    options: &'a [(&str, &str)],
) -> &'a str {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .map_or("", |(_, value)| *value)
}

fn search_params(
    query: &str,
    changes: &[FilterChange],
    data: Option<&FilterData>,
) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let trimmed = query.trim();
    if !trimmed.is_empty() {
        pairs.push(("q".to_owned(), trimmed.to_owned()));
    }
    let order = select_value(changes, 0, SORTS);
    if !order.is_empty() {
        pairs.push(("order".to_owned(), order.to_owned()));
    }
    for change in changes.iter().filter(|c| c.position == 1) {
        if let Some(inner) = change.group_change.as_deref()
            && inner.check_box_state == Some(true)
            && let Ok(index) = usize::try_from(inner.position)
            && let Some((_, value)) = TYPES.get(index)
        {
            pairs.push(("types[]".to_owned(), (*value).to_owned()));
        }
    }
    let status = select_value(changes, 2, STATUSES);
    if !status.is_empty() {
        pairs.push(("status".to_owned(), status.to_owned()));
    }
    if changes
        .iter()
        .find(|c| c.position == 3)
        .and_then(|c| c.check_box_state)
        == Some(true)
    {
        pairs.push(("tag".to_owned(), "project".to_owned()));
    }
    let (min_pos, max_pos) = if let Some(filter_data) = data {
        if let Some(idx) = changes
            .iter()
            .find(|c| c.position == 4)
            .and_then(|c| c.select_state)
            .and_then(|s| usize::try_from(s).ok())
            && idx > 0
            && let Some(year) = filter_data.years.get(idx - 1)
        {
            pairs.push(("year".to_owned(), year.clone()));
        }
        (5, 6)
    } else {
        (4, 5)
    };
    for (pos, param) in [(min_pos, "chmin"), (max_pos, "chmax")] {
        if let Some(val) = changes
            .iter()
            .find(|c| c.position == pos)
            .and_then(|c| c.text_state.as_deref())
            .and_then(|s| s.trim().parse::<i32>().ok())
            .filter(|n| *n > 0)
        {
            pairs.push((param.to_owned(), val.to_string()));
        }
    }
    if let Some(filter_data) = data {
        let op = select_value(changes, 7, OPERATORS);
        if !op.is_empty() {
            pairs.push(("op".to_owned(), op.to_owned()));
        }
        for change in changes.iter().filter(|c| c.position == 8) {
            if let Some(inner) = change.group_change.as_deref()
                && let Ok(index) = usize::try_from(inner.position)
                && let Some((_, value)) = filter_data.genres.get(index)
            {
                match inner.tri_state {
                    Some(TriState::Include) => pairs.push(("genres[]".to_owned(), value.clone())),
                    Some(TriState::Exclude) => pairs.push(("exclude[]".to_owned(), value.clone())),
                    _ => {}
                }
            }
        }
    }
    pairs
}

fn build_filters(data: Option<&FilterData>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            name: "Urutkan".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Group {
            name: "Tipe".to_owned(),
            filters: TYPES
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::CheckBox {
            name: "Project".to_owned(),
            default: false,
        },
    ];
    if let Some(filter_data) = data {
        let mut years = vec!["Semua tahun".to_owned()];
        years.extend(filter_data.years.iter().cloned());
        filters.push(Filter::Select {
            name: "Tahun rilis".to_owned(),
            values: years,
            default: 0,
        });
    }
    filters.push(Filter::Text {
        name: "Jumlah chapter minimal".to_owned(),
        default: String::new(),
    });
    filters.push(Filter::Text {
        name: "Jumlah chapter maksimal".to_owned(),
        default: String::new(),
    });
    if let Some(filter_data) = data {
        filters.push(Filter::Select {
            name: "Cocokan genre".to_owned(),
            values: OPERATORS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        });
        filters.push(Filter::Group {
            name: "Genre".to_owned(),
            filters: filter_data
                .genres
                .iter()
                .map(|(label, _)| Filter::TriState {
                    name: label.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        });
    }
    filters
}

fn parse_filter_data(doc: &Html) -> Result<FilterData, SourceError> {
    let genre_sel = parse_selector("#genrePick button[data-g]")?;
    let year_sel = parse_selector("select[name=year] option[value]")?;
    let genres = doc
        .select(&genre_sel)
        .filter_map(|el| {
            let value = el.attr("data-g")?.to_owned();
            let label = el
                .children()
                .filter_map(|node| node.value().as_text().map(|t| t.trim()))
                .collect::<Vec<_>>()
                .join(" ")
                .trim()
                .to_owned();
            Some((label, value))
        })
        .collect();
    let years = doc
        .select(&year_sel)
        .filter_map(|el| {
            let value = el.attr("value")?.trim();
            (!value.is_empty()).then(|| value.to_owned())
        })
        .collect();
    Ok(FilterData { genres, years })
}

#[async_trait]
impl Source for MGKomik {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(data) = self.cached_filter_data() {
            return Ok(build_filters(Some(&data)));
        }
        if let Ok((doc, _)) = self.get_doc(format!("{BASE_URL}/search/")).await
            && let Ok(data) = parse_filter_data(&doc)
        {
            *self
                .filter_data
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(data.clone());
            return Ok(build_filters(Some(&data)));
        }
        Ok(build_filters(None))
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
        self.browse(page, &[("order".to_owned(), "trending".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, &[("order".to_owned(), "latest".to_owned())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
            && url.host_str()
                == Url::parse(BASE_URL)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .as_deref()
        {
            let mut segments = url.path_segments().into_iter().flatten();
            if segments.next() == Some("komik")
                && let Some(slug) = segments.next().filter(|s| !s.is_empty())
            {
                let input = SManga {
                    url: format!("/komik/{slug}/"),
                    ..SManga::default()
                };
                let update = self.manga_update(input, Vec::new(), true, false).await?;
                return Ok(MangasPage {
                    mangas: vec![update.manga],
                    has_next_page: false,
                });
            }
            return Ok(MangasPage::default());
        }
        let data = self.cached_filter_data();
        let params = search_params(query, filters, data.as_ref());
        self.browse(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga.url)).await?;
        let details = parse_manga_details(&doc, &base, &manga.url)?;
        let chapters = parse_chapters(&doc, &base)?;
        let related_sel = parse_selector("[data-dpane=mirip] article.card")?;
        let mut related = Vec::new();
        for card in doc.select(&related_sel) {
            related.push(manga_from_card(card, &base)?);
        }
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: (!related.is_empty()).then_some(related),
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| Self::manga_url(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::manga_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&chapter.url)).await?;
        let image_sel = parse_selector("figure.rd-page img")?;
        Ok(doc
            .select(&image_sel)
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
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

    #[test]
    fn info_matches_the_extension() {
        let source = MGKomik::new("id", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "MG Komik (ID)");
        assert_eq!(source.info().base_url.as_deref(), Some(BASE_URL));
        assert!(source.info().supports_latest);
    }

    #[test]
    fn search_params_skip_defaults_and_apply_filters() {
        let sort = [FilterChange {
            position: 0,
            select_state: Some(7),
            ..FilterChange::default()
        }];
        assert_eq!(
            search_params("love", &sort, None),
            vec![
                ("q".to_owned(), "love".to_owned()),
                ("order".to_owned(), "alphabet".to_owned()),
            ]
        );
    }

    #[test]
    fn relative_paths_strip_host_and_query() {
        assert_eq!(path_of("/komik/test/"), "/komik/test/");
        assert_eq!(
            path_of("https://one.mgkomik.to/komik/test/?x=1"),
            "/komik/test/"
        );
    }
}
