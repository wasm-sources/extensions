#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nnhanman.xyz";
const SOURCE_ID: i64 = 6_412_117_657_297_236_190;

const GENRES: &[(&str, &str)] = &[
    ("全部", "all"),
    ("正妹", "正妹"),
    ("恋爱", "恋爱"),
    ("出版漫画", "出版漫画"),
    ("肉慾", "肉慾"),
    ("浪漫", "浪漫"),
    ("大尺度", "大尺度"),
    ("巨乳", "巨乳"),
    ("有夫之婦", "有夫之婦"),
    ("女大生", "女大生"),
    ("狗血劇", "狗血劇"),
    ("同居", "同居"),
    ("好友", "好友"),
    ("調教", "調教"),
    ("动作", "动作"),
    ("後宮", "後宮"),
    ("不倫", "不倫"),
    ("3D", "3D"),
    ("校園", "校園"),
    ("耽美", "耽美"),
    ("日漫", "日漫"),
];

const ORDERS: &[(&str, &str)] = &[("按时间", "time"), ("按热度", "hits")];
const STATUSES: &[(&str, &str)] = &[
    ("全部", "all"),
    ("已完结", "completed"),
    ("连载中", "serialized"),
];

pub struct NNHanman {
    info: SourceInfo,
    net: Net,
}

impl NNHanman {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "鸟鸟韩漫".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("鸟鸟韩漫 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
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

#[async_trait]
impl Source for NNHanman {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "分类浏览（搜索时无效）".to_owned(),
            },
            Filter::Select {
                name: "分类".to_owned(),
                values: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "排序".to_owned(),
                values: ORDERS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "状态".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, _) = self.get_doc(&format!("{BASE_URL}/ranking")).await?;
        Ok(MangasPage {
            mangas: parse_item_boxes(&doc)?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, _) = self.get_doc(&format!("{BASE_URL}/update")).await?;
        Ok(MangasPage {
            mangas: parse_item_boxes(&doc)?,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        let url = if trimmed.is_empty() {
            let genre = select_part(filters, 1, GENRES);
            let order = select_part(filters, 2, ORDERS);
            let status = select_part(filters, 3, STATUSES);
            path_url(&["comics", genre, "ob", order, "st", status], page)?
        } else {
            path_url(&["search", trimmed], page)?
        };
        let (doc, _) = self.get_doc(&url).await?;
        Ok(MangasPage {
            mangas: parse_col3_cards(&doc)?,
            has_next_page: has_next_page(&doc)?,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: manga_details(&doc, &base)?,
            chapters: chapter_list(&doc)?,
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let sel = selector("#m_r_imgbox_0 img[data-src]")?;
        let mut images: Vec<ElementRef<'_>> = doc.select(&sel).collect();
        images.sort_by_key(|img| {
            img.attr("data-index")
                .and_then(|index| index.trim().parse::<i64>().ok())
                .unwrap_or(0)
        });
        Ok(images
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

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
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

fn path_url(segments: &[&str], page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot have a path".to_owned()))?;
        path.clear();
        for segment in segments {
            path.push(segment);
        }
        if page > 1 {
            path.push("page");
            path.push(&page.to_string());
        }
    }
    Ok(url.into())
}

fn select_part<'a>(
    filters: &[FilterChange],
    position: i32,
    options: &'a [(&str, &'a str)],
) -> &'a str {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .or_else(|| options.first())
        .map_or("", |(_, value)| *value)
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(t) => Some(t.text.as_ref()),
            Node::Element(e) if e.name() == "br" => Some(" "),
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

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn parse_item_boxes(doc: &Html) -> Result<Vec<SManga>, SourceError> {
    let box_sel = selector("div.itemBox")?;
    let link_sel = selector("a.title")?;
    let img_sel = selector("img[src]")?;
    let mut mangas = Vec::new();
    for item in doc.select(&box_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing itemBox title link".to_owned()))?;
        let title = link
            .attr("title")
            .filter(|title| !title.is_empty())
            .map_or_else(|| text(link), str::to_owned);
        mangas.push(SManga {
            url: link.attr("href").unwrap_or_default().to_owned(),
            title: Some(title),
            thumbnail_url: item
                .select(&img_sel)
                .next()
                .and_then(|img| img.attr("src"))
                .map(str::to_owned),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_col3_cards(doc: &Html) -> Result<Vec<SManga>, SourceError> {
    let item_sel = selector("ul.col_3_1 > li")?;
    let link_sel = selector(r#"a.ImgA, a[href^="/comic/"]"#)?;
    let mut seen = HashSet::new();
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        if item.select(&link_sel).next().is_none() {
            continue;
        }
        let manga = card_to_manga(item)?;
        if seen.insert(manga.url.clone()) {
            mangas.push(manga);
        }
    }
    Ok(mangas)
}

fn card_to_manga(item: ElementRef<'_>) -> Result<SManga, SourceError> {
    let img_a_sel = selector("a.ImgA")?;
    let comic_a_sel = selector(r#"a[href^="/comic/"]"#)?;
    let txt_a_sel = selector("a.txtA")?;
    let source_sel = selector("source[srcset]")?;
    let img_sel = selector("img[src]")?;
    let link = item
        .select(&img_a_sel)
        .next()
        .or_else(|| item.select(&comic_a_sel).next())
        .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
    let mut title = link.attr("title").unwrap_or_default().to_owned();
    if title.is_empty() {
        title = item.select(&txt_a_sel).next().map_or_default(text);
    }
    if title.is_empty() {
        title = text(item);
    }
    let thumbnail_url = item
        .select(&source_sel)
        .next()
        .and_then(|element| element.attr("srcset"))
        .map(str::to_owned)
        .or_else(|| {
            item.select(&img_sel)
                .next()
                .and_then(|element| element.attr("src"))
                .map(str::to_owned)
        });
    Ok(SManga {
        url: link.attr("href").unwrap_or_default().to_owned(),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let sel = selector("div.pagination-wrap li:last-child a")?;
    Ok(doc
        .select(&sel)
        .next()
        .map(text)
        .is_some_and(|last| last.starts_with("...")))
}

fn strip_book_marks(title: &str) -> String {
    let inner = title.strip_prefix('《').unwrap_or(title);
    inner.strip_suffix('》').unwrap_or(inner).to_owned()
}

fn status_from(text: &str) -> i32 {
    if text.contains("连载中") {
        1
    } else if text.contains("已完结") {
        2
    } else {
        0
    }
}

fn manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let h1_sel = selector("h1")?;
    let h1 = doc
        .select(&h1_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing detail title".to_owned()))?;
    let cover_sel = selector("div.pic img")?;
    let author_sel = selector("div.sub_r > p.txtItme")?;
    let comics_link_sel = selector(r#"a[href^="/comics/"]"#)?;
    let date_sel = selector("span.date")?;
    let genre_sel = selector(r#"p.txtItme a[href^="/comics/"]"#)?;
    let desc_sel = selector("p.txtDesc")?;
    let author = doc
        .select(&author_sel)
        .find(|item| {
            item.select(&comics_link_sel).next().is_none()
                && item.select(&date_sel).next().is_none()
        })
        .map(own_text)
        .filter(|author| !author.is_empty());
    let genre = doc
        .select(&genre_sel)
        .map(text)
        .collect::<Vec<_>>()
        .join(", ");
    let status = status_from(doc.select(&date_sel).next().map_or_default(text).as_str());
    let description = doc.select(&desc_sel).next().map(text).map(|value| {
        value
            .strip_prefix("介绍:")
            .unwrap_or(&value)
            .trim()
            .to_owned()
    });
    Ok(SManga {
        url: base.path().to_owned(),
        title: Some(strip_book_marks(&text(h1))),
        author,
        genre: Some(genre),
        status,
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .and_then(|img| img.attr("src"))
            .map(str::to_owned),
        description,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn chapter_list(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("#mh-chapter-list-ol-0 li a")?;
    let span_sel = selector("span")?;
    let links: Vec<ElementRef<'_>> = doc.select(&link_sel).collect();
    Ok(links
        .into_iter()
        .rev()
        .enumerate()
        .map(|(index, link)| SChapter {
            url: link.attr("href").unwrap_or_default().to_owned(),
            name: link
                .select(&span_sel)
                .next()
                .map_or_else(|| text(link), text),
            chapter_number: u16::try_from(index.saturating_add(1)).map_or(1.0, f32::from),
            scanlator: None,
            date_upload: 0,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_url_uses_encoded_segments_and_page_suffix() {
        assert_eq!(
            path_url(&["search", "love"], 1).unwrap(),
            "https://nnhanman.xyz/search/love"
        );
        assert_eq!(
            path_url(&["search", "love"], 2).unwrap(),
            "https://nnhanman.xyz/search/love/page/2"
        );
        assert_eq!(
            path_url(&["comics", "3D", "ob", "time", "st", "all"], 1).unwrap(),
            "https://nnhanman.xyz/comics/3D/ob/time/st/all"
        );
        assert_eq!(
            path_url(&["comics", "正妹", "ob", "hits", "st", "completed"], 3).unwrap(),
            "https://nnhanman.xyz/comics/%E6%AD%A3%E5%A6%B9/ob/hits/st/completed/page/3"
        );
    }

    #[test]
    fn select_parts_fall_back_to_the_first_option() {
        let filters = [
            FilterChange {
                position: 1,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 3,
                select_state: Some(9),
                ..FilterChange::default()
            },
        ];
        assert_eq!(select_part(&filters, 1, GENRES), "恋爱");
        assert_eq!(select_part(&filters, 2, ORDERS), "time");
        assert_eq!(select_part(&filters, 3, STATUSES), "all");
    }

    #[test]
    fn status_text_maps_to_tachiyomi_codes() {
        assert_eq!(status_from("连载中"), 1);
        assert_eq!(status_from("已完结"), 2);
        assert_eq!(status_from(""), 0);
    }

    #[test]
    fn book_marks_are_stripped_from_titles() {
        assert_eq!(strip_book_marks("《我的漫画》"), "我的漫画");
        assert_eq!(strip_book_marks("我的漫画"), "我的漫画");
        assert_eq!(strip_book_marks("《我的漫画"), "我的漫画");
    }
}
