#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod zip;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{Archive, ArchiveResponse, ImageRequest};
use crate::zip::{MAX_EOCD_SEARCH, data_range, locate_central_directory, read_entry};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://panda.chaika.moe";
const SOURCE_ID_ALL: i64 = 8_212_157_560_459_310_944;
const PREFIX_ID_SEARCH: &str = "id:";
const PREFIX_FAKKU_ID_SEARCH: &str = "fakku:";
const PREFIX_EHENTAI_ID_SEARCH: &str = "ehentai:";
const PREFIX_SOURCE_SEARCH: &str = "source:";

const SORT_POSITION: i32 = 0;
const TYPE_POSITION: i32 = 1;
const PAGES_POSITION: i32 = 17;
const REASON_POSITION: i32 = 13;
const UPLOADER_POSITION: i32 = 14;

const TEXT_FILTERS: &[(i32, &str)] = &[
    (6, ""),
    (7, "male"),
    (8, "female"),
    (9, "artist"),
    (10, "parody"),
    (11, "character"),
];

const TYPES: &[&str] = &[
    "All",
    "Doujinshi",
    "Manga",
    "Image Set",
    "Artist CG",
    "Game CG",
    "Western",
    "Non-H",
    "Misc",
];

const SORTS: &[(&str, &str); 8] = &[
    ("Public Date", "public_date"),
    ("Posted Date", "posted"),
    ("Title", "title"),
    ("Japanese Title", "title_jpn"),
    ("Rating", "rating"),
    ("Images", "filecount"),
    ("File Size", "filesize"),
    ("Category", "category"),
];

const HEADERS: &[&str] = &[
    "Separate tags with commas (,)",
    "Prepend with dash (-) to exclude",
    "Use 'Male Tags' or 'Female Tags' for specific categories. 'Tags' searches all categories.",
];

const TEXT_NAMES: &[&str] = &[
    "Tags",
    "Male Tags",
    "Female Tags",
    "Artists",
    "Parodies",
    "Characters",
];

pub struct PandaChaika {
    info: SourceInfo,
    net: Net,
}

impl PandaChaika {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = match lang {
            "en" => 3_599_272_016_034_823_454,
            "id" => 2_553_504_349_329_211_397,
            "ja" => 3_512_076_228_855_715_276,
            "zh" => 7_139_811_400_769_884_559,
            _ => SOURCE_ID_ALL,
        };
        Self {
            info: SourceInfo {
                id,
                name: "PandaChaika".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("PandaChaika ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn lang(&self) -> &str {
        &self.info.lang
    }

    fn search_lang(&self) -> &str {
        match self.lang() {
            "en" => "english",
            "zh" => "chinese",
            "ja" => "japanese",
            "id" => "indonesian",
            _ => "",
        }
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()
    }

    fn parse_search(&self, response: &Response) -> Result<MangasPage, SourceError> {
        let library: ArchiveResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: library
                .archives
                .iter()
                .map(|archive| archive.to_manga(self.lang()))
                .collect(),
            has_next_page: library.has_next,
        })
    }

    async fn search_first_archive(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response = self.get(url).await?;
        let library: ArchiveResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let archive = library
            .archives
            .first()
            .ok_or_else(|| SourceError::Other("Not Found".to_owned()))?;
        Ok(MangasPage {
            mangas: vec![archive.to_manga(self.lang())],
            has_next_page: false,
        })
    }

    async fn search_manga_by_id(&self, id: i32) -> Result<MangasPage, SourceError> {
        let response = self.get(&format!("{BASE_URL}/api?archive={id}")).await?;
        let archive: Archive = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let url = search_url_with(&[("qsearch", &archive.title), ("json", "")]);
        let response = self.get(&url).await?;
        let library: ArchiveResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let found = library
            .archives
            .iter()
            .find(|candidate| candidate.id == id)
            .ok_or_else(|| SourceError::Other("Invalid ID".to_owned()))?;
        Ok(MangasPage {
            mangas: vec![found.to_manga(self.lang())],
            has_next_page: false,
        })
    }

    fn search_manga_url(&self, page: i32, query: &str, filters: &[FilterChange]) -> String {
        let (sort_index, ascending) = sort_selection(filters);
        let sort = SORTS
            .get(sort_index)
            .map_or(SORTS[0].1, |(_, value)| *value);
        let type_index = select_state(filters, TYPE_POSITION).unwrap_or(0);
        let category = TYPES
            .get(usize::try_from(type_index).unwrap_or(0))
            .copied()
            .unwrap_or("")
            .replace("All", "");

        let (mut pages_min, mut pages_max) = (1, 9999);
        if let Some(state) = text_state(filters, PAGES_POSITION)
            && !state.trim().is_empty()
        {
            (pages_min, pages_max) = parse_page_range(&state);
        }

        let mut tags: Vec<String> = vec![self.search_lang().to_owned()];
        let mut reason = String::new();
        let mut uploader = String::new();
        for (position, filter_type) in TEXT_FILTERS {
            let Some(state) = text_state(filters, *position) else {
                continue;
            };
            if state.is_empty() {
                continue;
            }
            for tag in state.split(',') {
                let trimmed = tag.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let mut built = String::new();
                if trimmed.starts_with('-') {
                    built.push('-');
                }
                built.push_str(filter_type);
                if !filter_type.is_empty() {
                    built.push(':');
                }
                built.push_str(&trimmed.trim_start_matches('-').to_lowercase());
                tags.push(built);
            }
        }
        if let Some(state) = text_state(filters, REASON_POSITION) {
            reason = state;
        }
        if let Some(state) = text_state(filters, UPLOADER_POSITION) {
            uploader = state;
        }

        let pairs = vec![
            ("sort".to_owned(), sort.to_owned()),
            (
                "asc_desc".to_owned(),
                if ascending { "asc" } else { "desc" }.to_owned(),
            ),
            ("category".to_owned(), category),
            ("title".to_owned(), query.to_owned()),
            ("tags".to_owned(), tags.join(", ")),
            ("filecount_from".to_owned(), pages_min.to_string()),
            ("filecount_to".to_owned(), pages_max.to_string()),
            ("reason".to_owned(), reason),
            ("uploader".to_owned(), uploader),
            ("page".to_owned(), page.to_string()),
            ("apply".to_owned(), String::new()),
            ("json".to_owned(), String::new()),
        ];
        format!("{BASE_URL}/search?{}", encode_pairs(&pairs))
    }

    async fn zip_directory(&self, url: &str) -> Result<zip::ZipDirectory, SourceError> {
        let request = Request::get(url).header("Range", format!("bytes=-{MAX_EOCD_SEARCH}"));
        let response = self.net.send(request).await?;
        if response.code != 206 {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        let total = content_range_total(&response)?;
        let location = locate_central_directory(&response.body, total)?;
        if let Some(bytes) = location.bytes.clone() {
            return location.parse(&bytes);
        }
        let (start, end) = location.range;
        let range_request = Request::get(url).header("Range", format!("bytes={start}-{end}"));
        let range_response = self.net.send(range_request).await?;
        if range_response.code != 206 {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        location.parse(&range_response.body)
    }
}

fn content_range_total(response: &Response) -> Result<u64, SourceError> {
    response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-range"))
        .and_then(|(_, value)| value.rsplit('/').next())
        .and_then(|total| total.trim().parse::<u64>().ok())
        .ok_or_else(|| SourceError::Other("Missing or invalid Content-Range".to_owned()))
}

fn select_state(filters: &[FilterChange], position: i32) -> Option<i32> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
}

fn text_state(filters: &[FilterChange], position: i32) -> Option<String> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
}

fn sort_selection(filters: &[FilterChange]) -> (usize, bool) {
    let selection = filters
        .iter()
        .find(|change| change.position == SORT_POSITION)
        .and_then(|change| change.sort_state);
    let index = selection
        .and_then(|selection| usize::try_from(selection.index).ok())
        .unwrap_or(0);
    (
        index,
        selection.is_some_and(|selection| selection.ascending),
    )
}

fn parse_page_range(query: &str) -> (i32, i32) {
    let digits: String = query.chars().filter(char::is_ascii_digit).collect();
    let Ok(num) = digits.parse::<i32>() else {
        return (1, 9999);
    };
    let limited = |number: i32| number.clamp(1, 9999);
    let mut chars = query.chars();
    let first = chars.next();
    let second = chars.next();
    match first {
        Some('<') => (
            1,
            if second == Some('=') {
                limited(num)
            } else {
                limited(num + 1)
            },
        ),
        Some('>') => (
            limited(if second == Some('=') { num } else { num + 1 }),
            9999,
        ),
        Some('=') => match second {
            Some('>') => (limited(num), 9999),
            Some('<') => (1, limited(9999)),
            _ => (limited(num), limited(num)),
        },
        _ => (limited(num), limited(num)),
    }
}

fn encode_pairs(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode_query(key), encode_query(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn search_url_with(pairs: &[(&str, &str)]) -> String {
    let owned: Vec<(String, String)> = pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect();
    format!("{BASE_URL}/search?{}", encode_pairs(&owned))
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for c in value.chars() {
        if c.is_ascii_alphanumeric() || "-._~*+".contains(c) {
            out.push(c);
        } else {
            let mut buffer = [0u8; 4];
            for byte in c.encode_utf8(&mut buffer).as_bytes() {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}/archive/{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn filter_list() -> Vec<Filter> {
    let mut filters = vec![
        Filter::Sort {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::Select {
            name: "Types".to_owned(),
            values: TYPES.iter().map(|name| (*name).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
    ];
    filters.extend(HEADERS.iter().map(|header| Filter::Header {
        name: (*header).to_owned(),
    }));
    filters.extend(TEXT_NAMES.iter().map(|name| Filter::Text {
        name: (*name).to_owned(),
        default: String::new(),
    }));
    filters.push(Filter::Separator {
        name: String::new(),
    });
    filters.push(Filter::Text {
        name: "Reason".to_owned(),
        default: String::new(),
    });
    filters.push(Filter::Text {
        name: "Uploader".to_owned(),
        default: String::new(),
    });
    filters.push(Filter::Separator {
        name: String::new(),
    });
    filters.push(Filter::Header {
        name: "Filter by pages, for example: (>20)".to_owned(),
    });
    filters.push(Filter::Text {
        name: "Pages".to_owned(),
        default: String::new(),
    });
    filters
}

#[async_trait]
impl Source for PandaChaika {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        let url = format!(
            "{BASE_URL}/search/?tags={}&sort=rating&apply=&json=&page={page}",
            self.search_lang()
        );
        let response = self.get(&url).await?;
        self.parse_search(&response)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/search/?tags={}&sort=public_date&apply=&json=&page={page}",
            self.search_lang()
        );
        let response = self.get(&url).await?;
        self.parse_search(&response)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(rest) = query.strip_prefix(PREFIX_ID_SEARCH) {
            let id = rest
                .trim()
                .parse::<i32>()
                .map_err(|error| SourceError::Other(error.to_string()))?;
            return self.search_manga_by_id(id).await;
        }
        if let Some(rest) = query.strip_prefix(PREFIX_EHENTAI_ID_SEARCH) {
            let id = rest.replace("https://e-hentai.org/g/", "");
            let link = format!("https://e-hentai.org/g/{id}");
            let url = search_url_with(&[("qsearch", &link), ("json", "")]);
            return self.search_first_archive(&url).await;
        }
        if let Some(rest) = query.strip_prefix(PREFIX_FAKKU_ID_SEARCH) {
            let slug = rest.replace("https://www.fakku.net/hentai/", "");
            let link = format!("https://www.fakku.net/hentai/{slug}");
            let url = search_url_with(&[("qsearch", &link), ("json", "")]);
            return self.search_first_archive(&url).await;
        }
        if let Some(url) = query.strip_prefix(PREFIX_SOURCE_SEARCH) {
            return self
                .search_first_archive(&format!("{BASE_URL}/search/?qsearch={url}&json="))
                .await;
        }
        let url = self.search_manga_url(page, query, filters);
        let response = self.get(&url).await?;
        self.parse_search(&response)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let response = self
            .get(&format!("{BASE_URL}/api?archive={}", manga.url))
            .await?;
        let archive: Archive = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let url = archive
            .download
            .split("/download/")
            .next()
            .unwrap_or_default()
            .to_owned();
        let chapter = SChapter {
            url,
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: archive.posted.saturating_mul(1000),
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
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
        let url = format!("{BASE_URL}{}/download/", chapter.url);
        let directory = self.zip_directory(&url).await?;
        let mut entries: Vec<_> = directory.entries.into_iter().collect();
        entries.sort_by_key(|entry| entry.name.to_lowercase());
        Ok(entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let request = ImageRequest {
                    url: url.clone(),
                    name: entry.name.clone(),
                    offset: entry.local_header_offset,
                    compressed_size: entry.compressed_size,
                    method: entry.method,
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!(
                        "https://127.0.0.1/#{}",
                        request.to_json().unwrap_or_default()
                    )),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = if let Some(fragment) = url.strip_prefix("https://127.0.0.1/#") {
            self.descramble(fragment).await?
        } else {
            self.net
                .send(Request::get(url))
                .await?
                .success()?
                .into_fetched()
        };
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

impl PandaChaika {
    async fn descramble(&self, fragment: &str) -> Result<Fetched, SourceError> {
        let request: ImageRequest = serde_json::from_str(fragment)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let (start, end) = data_range(request.offset, request.compressed_size);
        let response = self
            .net
            .send(Request::get(request.url).header("Range", format!("bytes={start}-{end}")))
            .await?;
        if !(200..300).contains(&response.code) {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let image = read_entry(&response.body, request.compressed_size, request.method)?;
        let mut kind = request
            .name
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_lowercase();
        if kind == "jpg" {
            "jpeg".clone_into(&mut kind);
        }
        Ok(Fetched {
            content_type: format!("image/{kind}"),
            body: image,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(position: i32, select: Option<i32>, sort: Option<(usize, bool)>) -> FilterChange {
        FilterChange {
            position,
            select_state: select,
            sort_state: sort.map(|(index, ascending)| SortSelection {
                index: i32::try_from(index).unwrap_or(0),
                ascending,
            }),
            ..FilterChange::default()
        }
    }

    fn source() -> PandaChaika {
        PandaChaika::new("all", Net::Tape("unused".into()), Arc::new(|| 0))
    }

    #[test]
    fn popular_urls_differ_only_in_the_sort() {
        assert_eq!(
            format!(
                "{BASE_URL}/search/?tags={}&sort=rating&apply=&json=&page={}",
                source().search_lang(),
                1
            ),
            "https://panda.chaika.moe/search/?tags=&sort=rating&apply=&json=&page=1"
        );
    }

    #[test]
    fn the_search_url_lists_every_parameter_in_order() {
        let url = source().search_manga_url(1, "", &[]);
        assert_eq!(
            url,
            "https://panda.chaika.moe/search?sort=public_date&asc_desc=desc&category=&title=&tags=&filecount_from=1&filecount_to=9999&reason=&uploader=&page=1&apply=&json="
        );
    }

    #[test]
    fn tags_carry_their_type_and_exclusions() {
        let filters = vec![
            change(0, None, Some((2, false))),
            change(1, Some(2), None),
            FilterChange {
                position: 7,
                text_state: Some("Sole Male, -Big Breasts".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 17,
                text_state: Some(">20".to_owned()),
                ..FilterChange::default()
            },
        ];
        let url = source().search_manga_url(2, "love", &filters);
        assert_eq!(
            url,
            "https://panda.chaika.moe/search?sort=title&asc_desc=desc&category=Manga&title=love&tags=%2C%20male%3Asole%20male%2C%20-male%3Abig%20breasts&filecount_from=21&filecount_to=9999&reason=&uploader=&page=2&apply=&json="
        );
    }

    #[test]
    fn page_ranges_follow_the_original_comparisons() {
        assert_eq!(parse_page_range(">20"), (21, 9999));
        assert_eq!(parse_page_range(">=20"), (20, 9999));
        assert_eq!(parse_page_range("<20"), (1, 21));
        assert_eq!(parse_page_range("<=20"), (1, 20));
        assert_eq!(parse_page_range("=20"), (20, 20));
        assert_eq!(parse_page_range("=>20"), (20, 9999));
        assert_eq!(parse_page_range("=<20"), (1, 9999));
        assert_eq!(parse_page_range("= >20"), (20, 20));
        assert_eq!(parse_page_range("20"), (20, 20));
        assert_eq!(parse_page_range("nope"), (1, 9999));
    }

    #[test]
    fn manga_and_chapter_urls_prepend_the_base() {
        let manga = SManga {
            url: "47922".to_owned(),
            ..SManga::default()
        };
        assert_eq!(manga_url(&manga), "https://panda.chaika.moe/archive/47922");
        let chapter = SChapter {
            url: "/archive/47922".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter),
            "https://panda.chaika.moe/archive/47922"
        );
    }
}
