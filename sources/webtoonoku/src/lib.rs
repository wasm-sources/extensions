#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://webtoonoku.org";
const SOURCE_ID: i64 = 5_965_966_687_692_704_047;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_DROPPED: i32 = 7;
const STATUS_ON_HIATUS: i32 = 6;

const OKHTTP_QUERY_COMPONENT_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'\'')
    .add(b'<')
    .add(b'>')
    .add(b'#')
    .add(b'&')
    .add(b'=');

const ORDER_OPTIONS: &[(&str, &str)] = &[
    ("Popüler", "popular"),
    ("En Yeniler", "latest"),
    ("Puan", "rating"),
    ("A-Z", "title"),
    ("Z-A", "title-desc"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Devam Ediyor", "Ongoing"),
    ("Tamamlandı", "Completed"),
    ("Ara Verildi", "Hiatus"),
    ("Bırakıldı", "Dropped"),
];

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
];

const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("Adaptasyon", "adaptasyon"),
    ("Aksiyon", "aksiyon"),
    ("Aşçılık", "ascilik"),
    ("Bilim Kurgu", "bilim-kurgu"),
    ("Doğaüstü", "dogaustu"),
    ("Dövüş Sanatları", "dovus-sanatlari"),
    ("Dram", "dram"),
    ("Drama", "drama"),
    ("Fantastik", "fantastik"),
    ("Gerilim", "gerilim"),
    ("Gizem", "gizem"),
    ("Hayatta Kalma", "hayatta-kalma"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Kesitler", "kesitler"),
    ("Kıyamet", "kiyamet"),
    ("Komedi", "komedi"),
    ("Korku", "korku"),
    ("Macera", "macera"),
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Mecha", "mecha"),
    ("Medikal", "medikal"),
    ("Okul", "okul"),
    ("Okul Hayatı", "okul-hayati"),
    ("Oyun", "oyun"),
    ("Psikolojik", "psikolojik"),
    ("Reenkarnasyon", "reenkarnasyon"),
    ("Reenkarne", "reenkarne"),
    ("Romantik", "romantik"),
    ("Romantizm", "romantizm"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Sistem", "sistem"),
    ("Slice of Life", "slice-of-life"),
    ("Spor", "spor"),
    ("Tarihi", "tarihi"),
    ("Trajedi", "trajedi"),
    ("Webtoon", "webtoon"),
    ("Yapay Zeka Çeviri", "yapay-zeka-ceviri"),
];

pub struct WebtoonOku {
    info: SourceInfo,
    net: Net,
}

impl WebtoonOku {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "WebtoonOku".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("WebtoonOku ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Url, Html), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((base, Html::parse_document(&response.text())))
    }

    async fn list_page(
        &self,
        page: i32,
        extras: &[(String, String)],
    ) -> Result<MangasPage, SourceError> {
        let (base, doc) = self.get_document(list_url(page, extras)).await?;
        Ok(MangasPage {
            mangas: parse_listing(&doc, &base)?,
            has_next_page: first(&doc, "a.next.page-numbers")?.is_some(),
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<String> = url.path_segments().map_or_else(Vec::new, |segments| {
            segments
                .filter(|segment| !segment.is_empty())
                .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
                .collect()
        });
        let slug = match segments.as_slice() {
            [first, slug] if first == "manhwa" => slug.clone(),
            [single] if single.contains("-chapter-") => single
                .rsplit_once("-chapter-")
                .map_or_else(|| single.clone(), |(slug, _)| slug.to_owned()),
            _ => return Ok(None),
        };
        let (base, doc) = self
            .get_document(format!("{BASE_URL}/manhwa/{slug}/"))
            .await?;
        let mut manga = manga_details(&doc, &base)?;
        manga.url = slug;
        Ok(Some(manga))
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select<'a>(doc: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).collect())
}

fn first<'a>(doc: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).next())
}

fn normalize(text: &str) -> String {
    text.split(|character: char| character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    normalize(&el.text().collect::<String>())
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    normalize(&raw)
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map_or_else(|_| String::new(), String::from),
        _ => String::new(),
    }
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_COMPONENT_SET).to_string()
}

fn list_url(page: i32, extras: &[(String, String)]) -> String {
    let mut url = format!("{BASE_URL}/manhwa/");
    if page > 1 {
        let _formatted = write!(url, "page/{page}/");
    }
    url.push('?');
    let mut first_param = true;
    for (key, value) in extras {
        if !first_param {
            url.push('&');
        }
        first_param = false;
        url.push_str(&encode_query(key));
        url.push('=');
        url.push_str(&encode_query(value));
    }
    url
}

fn parse_listing(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let mut mangas = Vec::new();
    for element in select(doc, "article.manga-item")? {
        let link = element
            .select(&parse_selector(".manga-title a")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let href = abs_url(base, link, "href");
        let url = Url::parse(&href)
            .ok()
            .and_then(|url| {
                url.path_segments().map(|segments| {
                    segments
                        .filter(|segment| !segment.is_empty())
                        .nth(1)
                        .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
                })
            })
            .flatten()
            .ok_or_else(|| SourceError::Other(format!("invalid manga url {href}")))?;
        let thumbnail_url = element
            .select(&parse_selector(".manga-thumb img")?)
            .next()
            .map(|img| abs_url(base, img, "data-src"));
        mangas.push(SManga {
            url,
            title: Some(jsoup_text(link)),
            thumbnail_url,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let needle = label.to_lowercase();
    for item in select(doc, ".info-item")? {
        let labelled = item
            .select(&parse_selector(".info-label")?)
            .any(|label_element| own_text(label_element).to_lowercase().contains(&needle));
        if !labelled {
            continue;
        }
        let value = item
            .select(&parse_selector(".info-value")?)
            .next()
            .map(jsoup_text)
            .filter(|value| value != "-");
        return Ok(value);
    }
    Ok(None)
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("devam ediyor") => STATUS_ONGOING,
        Some("tamamlandı") => STATUS_COMPLETED,
        Some("ara verildi") => STATUS_ON_HIATUS,
        Some("bırakıldı") => STATUS_DROPPED,
        _ => STATUS_UNKNOWN,
    }
}

fn manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = first(doc, "h1.manga-title-main")?
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = first(doc, ".manga-cover-img")?.map(|img| abs_url(base, img, "data-src"));
    let genre = {
        let genres: Vec<String> = select(doc, ".manga-genres a")?
            .into_iter()
            .map(jsoup_text)
            .collect();
        if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        }
    };
    let description = first(doc, ".synopsis-content")?
        .map(|element| element.text().collect::<String>().trim().to_owned())
        .filter(|text| !text.is_empty());
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author: info_value(doc, "Yazar")?,
        artist: info_value(doc, "Sanatçı")?,
        genres: genre
            .as_deref()
            .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
        genre,
        description,
        status: status_code(info_value(doc, "Durum")?.as_deref()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..SManga::default()
    })
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters: Vec<SChapter> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for element in select(doc, "a.chapter-box")? {
        let url = Url::parse(&abs_url(base, element, "href"))
            .ok()
            .and_then(|url| {
                url.path_segments().and_then(|mut segments| {
                    segments
                        .next()
                        .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
                })
            })
            .unwrap_or_default();
        let name = element
            .select(&parse_selector(".chapter-num")?)
            .next()
            .map_or_else(String::new, own_text);
        let chapter_number = element
            .attr("data-chapter")
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(-1.0);
        let date_upload = element
            .select(&parse_selector(".chapter-date")?)
            .next()
            .and_then(|date| date.attr("data-time-iso"))
            .map_or(0, |iso| parse_instant(Some(iso)));
        if seen.contains(&url) {
            continue;
        }
        seen.push(url.clone());
        chapters.push(SChapter {
            url,
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                element
                    .attr("data-chapter")
                    .unwrap_or_default()
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(f64::NAN),
            )),
            chapter_number,
            scanlator: None,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn selected_options(filters: &[FilterChange], position: i32, count: usize) -> Vec<usize> {
    let mut indexes: Vec<usize> = filters
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .filter(|inner| inner.check_box_state == Some(true))
        .filter_map(|inner| usize::try_from(inner.position).ok())
        .filter(|index| *index < count)
        .collect();
    indexes.sort_unstable();
    indexes.dedup();
    indexes
}

fn group_filter(name: &str, options: &[(&str, &str)]) -> Filter {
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

fn add_group(
    extras: &mut Vec<(String, String)>,
    filters: &[FilterChange],
    position: i32,
    param: &str,
    options: &[(&str, &str)],
) {
    for index in selected_options(filters, position, options.len()) {
        extras.push((
            param.to_owned(),
            options.get(index).map_or("", |pair| pair.1).to_owned(),
        ));
    }
}

#[async_trait]
impl Source for WebtoonOku {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filtreler yalnızca arama metni boşken uygulanır".to_owned(),
            },
            Filter::Select {
                name: "Sıralama".to_owned(),
                values: ORDER_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            group_filter("Durum", STATUS_OPTIONS),
            group_filter("Tip", TYPE_OPTIONS),
            group_filter("Türler", GENRE_OPTIONS),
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
        self.list_page(page, &[("order".to_owned(), "popular".to_owned())])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_page(page, &[("order".to_owned(), "latest".to_owned())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut extras: Vec<(String, String)> = Vec::new();
        if !query.trim().is_empty() {
            extras.push(("order".to_owned(), "latest".to_owned()));
            extras.push(("s".to_owned(), query.trim().to_owned()));
            return self.list_page(page, &extras).await;
        }
        let order = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| ORDER_OPTIONS.get(state))
            .map_or("popular", |(_, value)| *value);
        extras.push(("order".to_owned(), order.to_owned()));
        add_group(&mut extras, filters, 2, "status[]", STATUS_OPTIONS);
        add_group(&mut extras, filters, 3, "type[]", TYPE_OPTIONS);
        add_group(&mut extras, filters, 4, "genre[]", GENRE_OPTIONS);
        self.list_page(page, &extras).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (base, doc) = self
            .get_document(format!("{BASE_URL}/manhwa/{}/", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: manga_details(&doc, &base)?,
            chapters: chapter_list(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manhwa/{}/", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/{}/", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (base, doc) = self
            .get_document(format!("{BASE_URL}/{}/", chapter.url))
            .await?;
        Ok(select(&doc, "#readerImages img[data-src]")?
            .into_iter()
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "data-src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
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
    fn list_urls_match_the_site_routes() {
        assert_eq!(
            list_url(1, &[("order".to_owned(), "popular".to_owned())]),
            "https://webtoonoku.org/manhwa/?order=popular"
        );
        assert_eq!(
            list_url(2, &[("order".to_owned(), "latest".to_owned())]),
            "https://webtoonoku.org/manhwa/page/2/?order=latest"
        );
        assert_eq!(
            list_url(
                2,
                &[
                    ("order".to_owned(), "latest".to_owned()),
                    ("s".to_owned(), "a b".to_owned())
                ]
            ),
            "https://webtoonoku.org/manhwa/page/2/?order=latest&s=a%20b"
        );
    }

    #[test]
    fn statuses_map_to_the_extension_values() {
        assert_eq!(status_code(Some("Devam Ediyor")), STATUS_ONGOING);
        assert_eq!(status_code(Some("Tamamlandı")), STATUS_COMPLETED);
        assert_eq!(status_code(Some("Ara Verildi")), STATUS_ON_HIATUS);
        assert_eq!(status_code(Some("Bırakıldı")), STATUS_DROPPED);
        assert_eq!(status_code(Some("-")), STATUS_UNKNOWN);
        assert_eq!(status_code(None), STATUS_UNKNOWN);
    }

    #[test]
    fn selected_options_keep_the_filter_order() {
        let change = |position: i32, item: i32| FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: item,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(
            selected_options(&[change(4, 3), change(4, 1), change(2, 0)], 4, 42),
            vec![1, 3]
        );
        assert_eq!(
            selected_options(&[change(3, 0)], 4, 42),
            Vec::<usize>::new()
        );
        assert_eq!(
            selected_options(&[change(4, 99)], 4, 42),
            Vec::<usize>::new()
        );
    }
}
