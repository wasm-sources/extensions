mod unpacker;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangahere.cc";

const TYPES: &[(&str, i32); 8] = &[
    ("American Manga", 5),
    ("Any", 0),
    ("Chinese Manhua", 3),
    ("European Manga", 4),
    ("Hong Kong Manga", 6),
    ("Japanese Manga", 1),
    ("Korean Manhwa", 2),
    ("Other Manga", 7),
];
const TYPE_DEFAULT: usize = 1;

const COMPLETIONS: &[&str] = &["Either", "No", "Yes"];
const RATINGS: &[&str] = &[
    "No Stars", "1 Star", "2 Stars", "3 Stars", "4 Stars", "5 Stars",
];

const GENRES: &[(&str, i32)] = &[
    ("Action", 1),
    ("Adventure", 2),
    ("Comedy", 3),
    ("Fantasy", 4),
    ("Historical", 5),
    ("Horror", 6),
    ("Martial Arts", 7),
    ("Mystery", 8),
    ("Romance", 9),
    ("Shounen Ai", 10),
    ("Supernatural", 11),
    ("Drama", 12),
    ("Shounen", 13),
    ("School Life", 14),
    ("Shoujo", 15),
    ("Gender Bender", 16),
    ("Josei", 17),
    ("Psychological", 18),
    ("Seinen", 19),
    ("Slice of Life", 20),
    ("Sci-fi", 21),
    ("Ecchi", 22),
    ("Harem", 23),
    ("Shoujo Ai", 24),
    ("Yuri", 25),
    ("Mature", 26),
    ("Tragedy", 27),
    ("Yaoi", 28),
    ("Doujinshi", 29),
    ("Sports", 30),
    ("Adult", 31),
    ("One Shot", 32),
    ("Smut", 33),
    ("Mecha", 34),
    ("Shotacon", 35),
    ("Lolicon", 36),
    ("Webtoons", 37),
];

pub struct Mangahere {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Mangahere {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 2,
                name: "Mangahere".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Mangahere ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn directory(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let items = selector(".manga-list-1-list li")?;
        let cover = selector("img.manga-list-1-cover")?;
        let mut mangas = Vec::new();
        for item in doc.select(&items) {
            let title_element = item
                .select(&selector("a")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing entry link".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, title_element, "href")),
                title: Some(title_element.attr("title").unwrap_or_default().to_owned()),
                thumbnail_url: item
                    .select(&cover)
                    .next()
                    .map(|image| abs_url(&base, image, "src"))
                    .filter(|url| !url.is_empty()),
                ..SManga::default()
            });
        }
        let has_next_page = doc
            .select(&selector("div.pager-list-left a:last-child")?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> String {
        let type_state = select_state(filters, 0, TYPES.len(), TYPE_DEFAULT);
        let mut include = Vec::new();
        let mut exclude = Vec::new();
        if let Some(group) = filters
            .iter()
            .find(|change| change.position == 3)
            .and_then(|change| change.group_change.as_deref())
            && let Ok(index) = usize::try_from(group.position)
            && let Some((_, id)) = GENRES.get(index)
        {
            match group.tri_state {
                Some(TriState::Include) => include.push(*id),
                Some(TriState::Exclude) => exclude.push(*id),
                _ => {}
            }
        }
        let parts = vec![
            format!("type={}", TYPES.get(type_state).unwrap_or(&TYPES[0]).1),
            String::from("artist_method=cw"),
            format!("artist={}", text_state(filters, 1)),
            String::from("author_method=cw"),
            format!("author={}", text_state(filters, 2)),
            format!("genres={}", join_ids(&include)),
            format!("nogenres={}", join_ids(&exclude)),
            String::from("rating_method=gt"),
            format!("rating={}", select_state(filters, 4, RATINGS.len(), 0)),
            String::from("released_method=eq"),
            format!("released={}", text_state(filters, 5)),
            format!("st={}", select_state(filters, 6, COMPLETIONS.len(), 0)),
            format!("page={page}"),
            format!("title={query}"),
            String::from("sort"),
            String::from("stype=1"),
            String::from("name"),
        ];
        format!("{BASE_URL}/search?{}", parts.join("&"))
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(Self::search_url(page, query, filters)).await?;
        let items = selector(".manga-list-4-list > li")?;
        let title_selector = selector(".manga-list-4-item-title > a")?;
        let cover = selector("img.manga-list-4-cover")?;
        let mut mangas = Vec::new();
        for item in doc.select(&items) {
            let title_element = item.select(&title_selector).next();
            mangas.push(SManga {
                url: strip_domain(
                    &title_element
                        .map_or_else(String::new, |element| abs_url(&base, element, "href")),
                ),
                title: Some(
                    title_element
                        .and_then(|element| element.attr("title"))
                        .unwrap_or_default()
                        .to_owned(),
                ),
                thumbnail_url: item
                    .select(&cover)
                    .next()
                    .map(|image| abs_url(&base, image, "src"))
                    .filter(|url| !url.is_empty()),
                ..SManga::default()
            });
        }
        let has_next_page = doc
            .select(&selector("div.pager-list-left a:last-child")?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_image_url(text: &str) -> Result<String, SourceError> {
        let stripped = text.strip_prefix("eval").unwrap_or(text);
        let script = unpacker::unpack(stripped)
            .ok_or_else(|| SourceError::Other("Unpacking the image script failed".to_owned()))?;
        let base_start = script
            .find("pix=")
            .map(|index| index + 5)
            .ok_or_else(|| SourceError::Other("Missing image host".to_owned()))?;
        let base_end = script[base_start..]
            .find(';')
            .map(|offset| base_start + offset - 1)
            .ok_or_else(|| SourceError::Other("Invalid image host".to_owned()))?;
        let base_link = &script[base_start..base_end];
        let image_start = script
            .find("pvalue=")
            .map(|index| index + 9)
            .ok_or_else(|| SourceError::Other("Missing image path".to_owned()))?;
        let image_end = script[image_start..]
            .find('"')
            .map(|offset| image_start + offset)
            .ok_or_else(|| SourceError::Other("Invalid image path".to_owned()))?;
        let image_link = &script[image_start..image_end];
        Ok(format!("https:{base_link}{image_link}"))
    }

    async fn page_list_pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let stripped = chapter.url.strip_prefix("/manga/").unwrap_or(&chapter.url);
        let dir = stripped
            .rsplit_once('/')
            .map_or(stripped, |(prefix, _)| prefix);
        let mobile_url = format!("https://m.mangahere.cc/roll_manga/{dir}/");
        let mobile_resp = self.net.send(Request::get(&mobile_url)).await?;
        let is_roll = Url::parse(&mobile_resp.url)
            .ok()
            .and_then(|u| {
                u.path_segments()
                    .and_then(|mut s| s.next().map(str::to_owned))
            })
            .as_deref()
            == Some("roll_manga");
        if mobile_resp.code != 404 && is_roll {
            let ok = mobile_resp.success()?;
            let mbase = Url::parse(&ok.url).map_err(|err| SourceError::Other(err.to_string()))?;
            let mdoc = Html::parse_document(&ok.text());
            let imgs: Vec<Page> = mdoc
                .select(&selector("img[data-original]")?)
                .enumerate()
                .map(|(i, img)| Page {
                    index: i32::try_from(i).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(abs_url(&mbase, img, "data-original")),
                    music_key: None,
                })
                .collect();
            if imgs.is_empty() {
                return Err(SourceError::Other(
                    "No images found on the mobile reader page".to_owned(),
                ));
            }
            return Ok(imgs);
        }
        let url = chapter_url(chapter);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let html = response.text();
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let pages = {
            let doc = Html::parse_document(&html);
            if doc
                .select(&selector("script[src*=chapter_bar]")?)
                .next()
                .is_some()
            {
                webtoon_pages(&doc)?
            } else {
                let secret = extract_secret_key(&html)?;
                let chapter_id = chapter_id(&html)?;
                let pages_number = pages_number(&doc)?;
                let link = base.as_str().to_owned();
                let page_base = link
                    .rfind('/')
                    .map(|index| link[..index].to_owned())
                    .ok_or_else(|| SourceError::Other("Invalid chapter url".to_owned()))?;
                let mut pages = Vec::new();
                for page in 1..=pages_number {
                    let mut page_url = Url::parse(&format!("{page_base}/chapterfun.ashx"))
                        .map_err(|error| SourceError::Other(error.to_string()))?;
                    page_url
                        .query_pairs_mut()
                        .append_pair("cid", &chapter_id.to_string())
                        .append_pair("page", &page.to_string())
                        .append_pair("key", &secret);
                    page_url.set_fragment(Some(&link));
                    pages.push(Page {
                        index: page - 1,
                        url: page_url.to_string(),
                        image_url: None,
                        music_key: None,
                    });
                }
                pages
            }
        };
        self.drop_last_if_broken(pages).await
    }

    async fn drop_last_if_broken(&self, mut pages: Vec<Page>) -> Result<Vec<Page>, SourceError> {
        let len = pages.len();
        if len < 2 {
            return Ok(pages);
        }
        for page in pages.iter_mut().skip(len - 2) {
            if page.image_url.is_none() {
                let url = self.image_url(page).await?;
                page.image_url = Some(url);
            }
        }
        let mut numbers = Vec::new();
        for page in pages
            .get(len - 2..)
            .ok_or_else(|| SourceError::Other("invalid pages index".to_owned()))?
        {
            let Some(number) = page.image_url.as_deref().and_then(last_number) else {
                return Ok(pages
                    .get(..len - 1)
                    .ok_or_else(|| SourceError::Other("invalid pages index".to_owned()))?
                    .to_vec());
            };
            numbers.push(number);
        }
        if *numbers
            .get(1)
            .ok_or_else(|| SourceError::Other("invalid numbers index".to_owned()))?
            - *numbers
                .first()
                .ok_or_else(|| SourceError::Other("invalid numbers index".to_owned()))?
            == 1
            || (*numbers
                .first()
                .ok_or_else(|| SourceError::Other("invalid numbers index".to_owned()))?
                == 0
                && *numbers
                    .get(1)
                    .ok_or_else(|| SourceError::Other("invalid numbers index".to_owned()))?
                    == 99)
        {
            Ok(pages)
        } else {
            Ok(pages
                .get(..len - 1)
                .ok_or_else(|| SourceError::Other("invalid pages index".to_owned()))?
                .to_vec())
        }
    }
}

fn parse_chapter_date(text: &str, now: i64) -> i64 {
    if text.contains("Today") || text.contains(" ago") {
        return start_of_day(now);
    }
    if text.contains("Yesterday") {
        return start_of_day(now - 86_400_000);
    }
    NaiveDate::parse_from_str(text.trim(), "%b %d,%Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn start_of_day(now: i64) -> i64 {
    Local
        .timestamp_millis_opt(now)
        .single()
        .and_then(|date| date.date_naive().and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| base.join(value).ok())
        .map_or_else(String::new, |url| url.to_string())
}

fn strip_domain(url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |parsed| {
            let mut path = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                path.push('?');
                path.push_str(query);
            }
            path
        },
    )
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn select_state(changes: &[FilterChange], position: i32, options: usize, default: usize) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < options)
        .unwrap_or(default)
}

fn text_state(changes: &[FilterChange], position: i32) -> String {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default()
}

fn join_ids(ids: &[i32]) -> String {
    ids.iter().map(i32::to_string).collect::<Vec<_>>().join(",")
}

fn last_number(url: &str) -> Option<i32> {
    let base = url.rsplit_once('.').map(|(base, _)| base)?;
    let name = base.rsplit('/').next()?;
    let digits: String = name
        .chars()
        .rev()
        .take(2)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse().ok()
}

fn extract_secret_key(html: &str) -> Result<String, SourceError> {
    let start = html
        .find("eval(function(p,a,c,k,e,d)")
        .ok_or_else(|| SourceError::Other("Missing secret key script".to_owned()))?;
    let end = html[start..]
        .find("</script>")
        .map(|offset| start + offset)
        .ok_or_else(|| SourceError::Other("Invalid secret key script".to_owned()))?;
    let script = unpacker::unpack(&html[start..end])
        .ok_or_else(|| SourceError::Other("Unpacking the secret key failed".to_owned()))?;
    let quote = script
        .find('\'')
        .ok_or_else(|| SourceError::Other("Missing secret key".to_owned()))?;
    let semicolon = script
        .find(';')
        .ok_or_else(|| SourceError::Other("Missing secret key end".to_owned()))?;
    unpacker::eval_string_expression(&script[quote..semicolon])
        .ok_or_else(|| SourceError::Other("Invalid secret key".to_owned()))
}

fn chapter_id(html: &str) -> Result<i64, SourceError> {
    let start = html
        .find("chapterid")
        .map(|index| index + 11)
        .ok_or_else(|| SourceError::Other("Missing chapter id".to_owned()))?;
    let end = html[start..]
        .find(';')
        .map(|offset| start + offset)
        .ok_or_else(|| SourceError::Other("Invalid chapter id".to_owned()))?;
    html[start..end]
        .trim()
        .parse()
        .map_err(|error: std::num::ParseIntError| SourceError::Other(error.to_string()))
}

fn pages_number(doc: &Html) -> Result<i32, SourceError> {
    let element = doc
        .select(&selector(".pager-list-left > span")?)
        .next()
        .ok_or_else(|| SourceError::Other("Missing page list".to_owned()))?;
    let links: Vec<ElementRef<'_>> = element.select(&selector("a")?).collect();
    let index = links
        .len()
        .checked_sub(2)
        .ok_or_else(|| SourceError::Other("Invalid page list".to_owned()))?;
    links
        .get(index)
        .ok_or_else(|| SourceError::Other("invalid links index".to_owned()))?
        .attr("data-page")
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| SourceError::Other("Invalid page number".to_owned()))
}

fn webtoon_pages(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let scripts: String = doc
        .select(&selector("script")?)
        .filter(|script| {
            script
                .text()
                .collect::<String>()
                .contains("function(p,a,c,k,e,d)")
        })
        .map(|script| script.html())
        .collect();
    let script = scripts.strip_prefix("eval").unwrap_or(&scripts);
    let unpacked = unpacker::unpack(script)
        .ok_or_else(|| SourceError::Other("Unpacking the reader failed".to_owned()))?;
    let urls = unpacked
        .split_once("newImgs=['")
        .and_then(|(_, rest)| rest.split_once("'];").map(|(inner, _)| inner))
        .ok_or_else(|| SourceError::Other("Missing reader images".to_owned()))?;
    Ok(urls
        .split("','")
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(format!("https:{url}")),
            music_key: None,
        })
        .collect())
}

fn clear_key(url: &Url) -> Url {
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let mut cleared = url.clone();
    cleared.set_query(None);
    {
        let mut query = cleared.query_pairs_mut();
        for (key, value) in pairs {
            if key == "key" {
                query.append_pair("key", "");
            } else {
                query.append_pair(&key, &value);
            }
        }
    }
    cleared
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn details_from_document(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info = doc
        .select(&selector(".detail-info-right")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing .detail-info-right".to_owned()))?;
    let title = info
        .select(&selector(".detail-info-right-title-font")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let authors: Vec<String> = info
        .select(&selector(".detail-info-right-say > a")?)
        .map(jsoup_text)
        .collect();
    let author = (!authors.is_empty()).then(|| authors.join(", "));
    let genres: Vec<String> = info
        .select(&selector(".detail-info-right-tag-list > a")?)
        .map(jsoup_text)
        .collect();
    let genre = (!genres.is_empty()).then(|| genres.join(", "));
    let score = info
        .select(&selector(".item-score")?)
        .next()
        .and_then(|el| jsoup_text(el).parse::<f64>().ok())
        .filter(|v| *v > 0.0);
    let mut md = ext_common::markdown::MarkdownDescription::default();
    if let Some(score) = score {
        let clamped = score.clamp(0.0, 5.0);
        let mut stars = String::new();
        for i in 0..5u8 {
            let rem = clamped - f64::from(i);
            if rem >= 0.75 {
                stars.push('★');
            } else if rem >= 0.25 {
                stars.push('✬');
            } else {
                stars.push('☆');
            }
        }
        let num = format!("{score:.2}");
        let num = num.trim_end_matches('0').trim_end_matches('.');
        md.info(&format!("{stars} {num}"));
    }
    if let Some(body) = info
        .select(&selector(".fullcontent")?)
        .next()
        .map(jsoup_text)
        .filter(|t| !t.is_empty())
    {
        md.description_text(&body);
    }
    let description = md.build();
    let thumbnail_url = doc
        .select(&selector("img.detail-info-cover-img")?)
        .next()
        .map(|image| abs_url(base, image, "src"))
        .filter(|url| !url.is_empty());
    let status = info
        .select(&selector(".detail-info-right-title-tip")?)
        .next()
        .map(jsoup_text)
        .map_or(0, |text| match text.to_lowercase().as_str() {
            "ongoing" => 1,
            "completed" => 2,
            _ => 0,
        });
    Ok(SManga {
        title: Some(title),
        author,
        genres,
        rating: score.and_then(|v| ext_common::metadata::rating_from_scale(v, 5., None)),
        genre,
        description,
        thumbnail_url,
        status,
        ..SManga::default()
    })
}

fn chapters_from_document(doc: &Html, base: &Url, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let items = selector("ul.detail-main-list > li")?;
    let link_selector = selector("a")?;
    let title_selector = selector("a p.title3")?;
    let date_selector = selector("a p.title2")?;
    let mut chapters = Vec::new();
    for item in doc.select(&items) {
        let link = item
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let name = item
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        let date_upload = item
            .select(&date_selector)
            .next()
            .map(jsoup_text)
            .map_or(0, |text| parse_chapter_date(&text, now));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: -1.0,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for Mangahere {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: i32::try_from(TYPE_DEFAULT).unwrap_or(1),
            },
            Filter::Text {
                name: "Artist".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Author".to_owned(),
                default: String::new(),
            },
            Filter::Group {
                name: "Genres".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|(name, _)| Filter::TriState {
                        name: (*name).to_owned(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            },
            Filter::Select {
                name: "Minimum rating".to_owned(),
                values: RATINGS.iter().map(|label| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Text {
                name: "Year released".to_owned(),
                default: String::new(),
            },
            Filter::Select {
                name: "Completed series".to_owned(),
                values: COMPLETIONS
                    .iter()
                    .map(|label| (*label).to_owned())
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
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.directory(format!("{BASE_URL}/directory/{page}.htm"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.directory(format!("{BASE_URL}/directory/{page}.htm?latest"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_page(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut updated, chapters) = {
            let (doc, base) = self.get_doc(manga_url(&manga)).await?;
            let updated = details_from_document(&doc, &base)?;
            let chapters = chapters_from_document(&doc, &base, (self.now)())?;
            (updated, chapters)
        };
        updated.url = manga.url;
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
        self.page_list_pages(chapter).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let page_url =
            Url::parse(&page.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let referer = page_url
            .fragment()
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("Missing chapter referer".to_owned()))?;
        let mut request_url = page_url;
        request_url.set_fragment(None);
        for attempt in 0..=2 {
            let url = if attempt == 0 {
                request_url.clone()
            } else {
                clear_key(&request_url)
            };
            let request = Request::get(url.as_str())
                .header("Referer", &referer)
                .header("Accept-Language", "en-US,en;q=0.9")
                .header("X-Requested-With", "XMLHttpRequest");
            let text = self.net.send(request).await?.success()?.text();
            if !text.is_empty() {
                return Self::parse_image_url(&text);
            }
        }
        Err(SourceError::Other("Empty image response".to_owned()))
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
    fn builds_the_recorded_search_query() {
        assert_eq!(
            Mangahere::search_url(1, "", &[]),
            "https://www.mangahere.cc/search?type=0&artist_method=cw&artist=&author_method=cw&author=&genres=&nogenres=&rating_method=gt&rating=0&released_method=eq&released=&st=0&page=1&title=&sort&stype=1&name"
        );
        let change = FilterChange {
            position: 0,
            select_state: Some(5),
            ..FilterChange::default()
        };
        assert!(Mangahere::search_url(1, "love", &[change]).contains("type=1"));
    }

    #[test]
    fn strips_domains_and_reads_page_numbers() {
        assert_eq!(
            strip_domain("https://www.mangahere.cc/manga/onepunch_man/"),
            "/manga/onepunch_man/"
        );
        assert_eq!(
            last_number(
                "https://zjcdn.mangahere.org/store/manga/11912/243.0/compressed/ip_019.jpg"
            ),
            Some(19)
        );
        assert_eq!(last_number("https://host/x/ip_001.jpg"), Some(1));
    }

    #[test]
    fn reads_dates_at_the_start_of_the_local_day() {
        let now = 1_796_230_800_000;
        assert_eq!(
            parse_chapter_date("Today", now),
            parse_chapter_date("2 ago", now)
        );
        assert_eq!(parse_chapter_date("nonsense", now), 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
