#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://myhentaicomics.com";
const SOURCE_ID: i64 = 4_899_971_628_155_084_225;
const SORT_FILTER_POSITION: i32 = 2;
const CATEGORY_FILTER_POSITION: i32 = 4;

const SORTS: &[(&str, &str)] = &[
    ("Newest", "gallery"),
    ("Most Viewed", "views"),
    ("Most Favorited", "favorites"),
    ("Most Commented", "comments"),
    ("Longest", "amount"),
];

const CATEGORIES: &[(&str, &str)] = &[
    ("All", ""),
    ("3D Comic", "3"),
    ("Ahegao", "23"),
    ("Anal", "25"),
    ("Animated", "10"),
    ("Asian", "54"),
    ("Ass Expansion", "5"),
    ("Aunt", "6"),
    ("BBW", "7"),
    ("Beastiality", "8"),
    ("Bimbofication", "2049"),
    ("Bisexual", "9"),
    ("Black | Interracial", "20"),
    ("Body Swap", "11"),
    ("Bondage", "12"),
    ("Breast Expansion", "13"),
    ("Brother", "1012"),
    ("Bukkake", "15"),
    ("Catgirl", "1201"),
    ("Cbt", "8133"),
    ("Censored", "5136"),
    ("Cheating", "49"),
    ("Cosplay", "8157"),
    ("Cousin", "17"),
    ("CrimsonCoax", "11531"),
    ("Crossdressing", "43"),
    ("Cuntboy", "8134"),
    ("Dad | Father", "788"),
    ("Daughter", "546"),
    ("Dick Growth", "21"),
    ("Double Penetration", "8135"),
    ("Ebony", "29"),
    ("Elf", "1714"),
    ("Exhibitionism", "1838"),
    ("Family", "2094"),
    ("Femboy | Tomgirl | Sissy", "8136"),
    ("Femdom", "24"),
    ("Foot Fetish", "1873"),
    ("Forced", "18"),
    ("Furry", "14"),
    ("Futanari | Shemale | Dickgirl", "19"),
    ("Futanari X Female", "1951"),
    ("Futanari X Futanari", "1885"),
    ("Futanari X Male", "26"),
    ("Gangbang", "27"),
    ("Gay | Yaoi", "28"),
    ("Gender Bender", "16"),
    ("Giant", "8137"),
    ("Giantess", "452"),
    ("Gilf", "8138"),
    ("Gloryhole", "31"),
    ("Group", "101"),
    ("Hairy Female", "1986"),
    ("Hardcore", "36"),
    ("Harem", "53"),
    ("Inflation | Stomach Bulge", "57"),
    ("Inseki", "1978"),
    ("Kemonomimi", "1875"),
    ("Lactation", "39"),
    ("Legendary", "6293"),
    ("Lesbian | Yuri | Girls Only", "41"),
    ("Milf", "30"),
    ("Mind Break", "2023"),
    ("Mind Control | Hypnosis", "42"),
    ("Mom | Mother", "56"),
    ("Monster", "8140"),
    ("Monster Girl", "8139"),
    ("Most Popular", "52"),
    ("Muscle Girl", "45"),
    ("Muscle Growth", "46"),
    ("Nephew", "47"),
    ("Niece", "48"),
    ("Nipple Fuck | Nipple Penetration", "8141"),
    ("Pegging", "50"),
    ("Possession", "51"),
    ("Pregnant | Impregnation", "55"),
    ("Public Use", "8142"),
    ("Selfcest", "8143"),
    ("Sister", "58"),
    ("Slave", "8144"),
    ("Smegma", "8145"),
    ("Solo", "1865"),
    ("Solo Futa", "8154"),
    ("Solo Girl", "8146"),
    ("Solo Male", "8147"),
    ("Son", "62"),
    ("Spanking", "38"),
    ("Speechless", "8148"),
    ("Strap-On", "61"),
    ("Stuck In Wall", "8149"),
    ("Superheroes", "59"),
    ("Tentacles", "60"),
    ("Threesome", "40"),
    ("Tickling", "2065"),
    ("Titty Fuck | Paizuri", "8150"),
    ("Tomboy", "8153"),
    ("Transformation", "37"),
    ("Uncle", "63"),
    ("Urination", "64"),
    ("Vanilla | Wholesome", "8151"),
    ("Variant Set", "8152"),
    ("Vore | Unbirth", "65"),
    ("Weight Gain", "66"),
];

const ENCODE_SET: &[char] = &[' ', '"', '\'', '<', '>', '#', '&', '='];

pub struct MyHentaiComics {
    info: SourceInfo,
    net: Net,
}

impl MyHentaiComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MyHentaiComics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MyHentaiComics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn document(&self, url: String) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        Ok((document, response.url))
    }

    async fn parse_comic_listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (document, response_url) = self.document(url).await?;
        let base = doc_base_url(&document, &response_url)?;
        let cards = selector("li.item:not(.image-block) .comic-inner a")?;
        let name = selector("h2.comic-name")?;
        let images = selector("img")?;
        let mut mangas = Vec::new();
        for card in document.select(&cards) {
            mangas.push(SManga {
                url: url_path(&abs_url(&base, card, "href")),
                title: card.select(&name).next().map(jsoup_text),
                thumbnail_url: card
                    .select(&images)
                    .next()
                    .map(|image| encode_spaces(&abs_url(&base, image, "src"))),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&selector("li.next a")?).next().is_some(),
        })
    }

    fn parse_details(
        manga: &mut SManga,
        document: &Html,
        base: &Url,
    ) -> Result<Option<String>, SourceError> {
        let description = document.select(&selector("div.comic-description")?).next();
        let categories = links_of(description, "a[href*='/gallery/category/']")?;
        let artists = links_of(description, "a[href*='/gallery/artist/']")?;
        let groups = links_of(description, "a[href*='/gallery/group/']")?;
        let pages = match description {
            Some(div) => div
                .select(&selector("div")?)
                .find(|candidate| own_text(*candidate).starts_with("Pages:"))
                .map(jsoup_text),
            None => None,
        };
        if let Some(title) = description
            .and_then(|div| div.select(&selector("h1").ok()?).next())
            .map(jsoup_text)
        {
            manga.title = Some(title);
        }
        manga.thumbnail_url = document
            .select(&selector("div.comic-cover img")?)
            .next()
            .map(|image| encode_spaces(&abs_url(base, image, "src")));
        manga.genre = Some(
            categories
                .iter()
                .chain(&artists)
                .chain(&groups)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
        );
        manga.status = 2;
        let mut text = String::new();
        if !artists.is_empty() {
            let _formatted = writeln!(text, "Artists: {}", artists.join(", "));
        }
        if !groups.is_empty() {
            let _formatted = writeln!(text, "Groups: {}", groups.join(", "));
        }
        let mut extra_info = Vec::new();
        if !artists.is_empty() {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Artists".to_owned(),
                value: artists.join(", "),
            });
        }
        if !groups.is_empty() {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Groups".to_owned(),
                value: groups.join(", "),
            });
        }
        if let Some(pages) = pages.filter(|pages| !pages.is_empty()) {
            text.push_str(&pages);
            let stripped = pages.strip_prefix("Pages:").unwrap_or(&pages).trim();
            if !stripped.is_empty() {
                extra_info.push(ext_common::api::ExtraInfo {
                    label: "Pages".to_owned(),
                    value: stripped.to_owned(),
                });
            }
        }
        manga.extra_info = extra_info;
        manga.description = Some(text.trim_end().to_owned());
        Ok(document
            .select(&selector("div.comic-cover a")?)
            .next()
            .map(|link| abs_url(base, link, "href")))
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

fn links_of(parent: Option<ElementRef<'_>>, css: &str) -> Result<Vec<String>, SourceError> {
    let Some(parent) = parent else {
        return Ok(Vec::new());
    };
    Ok(parent.select(&selector(css)?).map(jsoup_text).collect())
}

#[async_trait]
impl Source for MyHentaiComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Note: Text search ignores all filters below".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Sort By".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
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
        self.parse_comic_listing(format!("{BASE_URL}/views/{page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_comic_listing(format!("{BASE_URL}/gallery/{page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            let url = format!("{BASE_URL}/search/{page}?query={}", encode_query(query));
            return self.parse_comic_listing(url).await;
        }
        let category = selected_value(filters, CATEGORY_FILTER_POSITION, CATEGORIES);
        if !category.is_empty() {
            return self
                .parse_comic_listing(format!("{BASE_URL}/gallery/category/{category}/{page}"))
                .await;
        }
        let sort = selected_value(filters, SORT_FILTER_POSITION, SORTS);
        self.parse_comic_listing(format!("{BASE_URL}/{sort}/{page}"))
            .await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, response_url) = self.document(Self::manga_url(&manga)).await?;
        let base = doc_base_url(&document, &response_url)?;
        let first_page = Self::parse_details(&mut manga, &document, &base)?;
        manga.initialized = true;
        let Some(first_page) = first_page else {
            return Ok(MangaUpdate {
                manga,
                chapters: Vec::new(),
                related: None,
            });
        };
        let comic_id = comic_id(&first_page);
        Ok(MangaUpdate {
            manga,
            chapters: vec![SChapter {
                url: format!("/gallery/show/{comic_id}/1"),
                name: "Chapter 1".to_owned(),
                chapter_number: 1.0,
                number: Some("1".to_owned()),
                date_upload: 0,
                ..SChapter::default()
            }],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, response_url) = self.document(Self::chapter_url(chapter)).await?;
        let base = doc_base_url(&document, &response_url)?;
        let comic_id = comic_id(&response_url);
        let Some(image_url) = document
            .select(&selector("ul.gallery-slide li img")?)
            .next()
            .map(|image| abs_url(&base, image, "src"))
        else {
            return Ok(Vec::new());
        };
        let image_base = image_url
            .rsplit_once('/')
            .map_or_else(|| format!("{image_url}/"), |(head, _)| format!("{head}/"));
        let file_name = image_url.rsplit('/').next().unwrap_or_default();
        let extension = file_name
            .split_once('.')
            .map_or(file_name, |(_, rest)| rest);
        let mut total_pages = 1;
        let links = selector(&format!("ul li a[href*='/gallery/show/{comic_id}/']"))?;
        for link in document.select(&links) {
            if let Some(page) = link
                .attr("href")
                .unwrap_or_default()
                .rsplit('/')
                .next()
                .and_then(|last| last.parse::<i32>().ok())
            {
                total_pages = total_pages.max(page);
            }
        }
        Ok((1..=total_pages)
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(encode_spaces(&format!("{image_base}{page:03}.{extension}"))),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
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
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_sel) = Selector::parse("base[href]")
        && let Some(base) = document.select(&base_sel).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn url_path(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.path().to_owned())
}

fn encode_spaces(value: &str) -> String {
    value.replace(' ', "%20")
}

fn comic_id(href: &str) -> String {
    let after = href
        .split_once("/gallery/show/")
        .map_or(href, |(_, rest)| rest);
    after
        .split_once('/')
        .map_or_else(String::new, |(id, _)| id.to_owned())
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = char::from(byte);
        if (0x20..0x7f).contains(&byte) && !ENCODE_SET.contains(&ch) {
            out.push(ch);
        } else {
            out.push('%');
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02X}"));
        }
    }
    out
}

fn selected_value(filters: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_use_the_sort_and_category_paths() {
        assert_eq!(
            format!("{BASE_URL}/search/2?query={}", encode_query("love me")),
            "https://myhentaicomics.com/search/2?query=love%20me"
        );
        assert_eq!(encode_query("a&b=c"), "a%26b%3Dc");
        assert_eq!(encode_query("x+y"), "x+y");
    }

    #[test]
    fn comic_ids_come_from_the_show_path() {
        assert_eq!(
            comic_id("https://myhentaicomics.com/gallery/show/59109/1"),
            "59109"
        );
        assert_eq!(
            comic_id("https://myhentaicomics.com/gallery/thumbnails/20251"),
            "https:"
        );
    }

    #[test]
    fn page_numbers_are_padded_to_three_digits() {
        let image_url = "https://cdn.myhentaicomics.com/mhc/images/A B/original/001_11.jpg?22";
        let base = format!("{}/", image_url.rsplit_once('/').unwrap().0);
        let name = image_url.rsplit('/').next().unwrap();
        let extension = name.split_once('.').unwrap().1;
        assert_eq!(
            encode_spaces(&format!("{base}{:03}.{extension}", 7)),
            "https://cdn.myhentaicomics.com/mhc/images/A%20B/original/007.jpg?22"
        );
    }
}
