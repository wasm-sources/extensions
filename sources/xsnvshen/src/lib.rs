#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Shanghai;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://m.xsnvshen.com";
const BASE_HOST: &str = "xsnvshen.com";
const SOURCE_ID: i64 = 3_689_013_993_965_722_994;

static PHOTO_COUNT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"共\s*(\d+)\s*张").ok());
static UPDATE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"更新：\s*(\d{4}-\d{2}-\d{2})").ok());

const TAGS: [(&str, &str); 97] = [
    ("全部", "album/"),
    ("丁字裤", "album/t167/"),
    ("比基尼", "album/t138/"),
    ("黑丝", "album/t183/"),
    ("内衣", "album/t175/"),
    ("湿身", "album/t189/"),
    ("旗袍", "album/t140/"),
    ("肚兜", "album/t146/"),
    ("空姐", "album/t151/"),
    ("护士", "album/t168/"),
    ("和服", "album/t173/"),
    ("制服", "album/t93/"),
    ("校服", "album/t97/"),
    ("女仆", "album/t115/"),
    ("瑜伽服", "album/t195/"),
    ("婚纱", "album/t196/"),
    ("拳击宝贝", "album/t184/"),
    ("角色扮演", "album/t187/"),
    ("足球宝贝", "album/t112/"),
    ("篮球宝贝", "album/t186/"),
    ("性感", "album/t2/"),
    ("诱惑", "album/t96/"),
    ("气质", "album/t104/"),
    ("清纯", "album/t107/"),
    ("冷艳", "album/t123/"),
    ("野性", "album/t141/"),
    ("萌系", "album/t114/"),
    ("极品", "album/t128/"),
    ("萝莉", "album/t171/"),
    ("童颜巨乳", "album/t100/"),
    ("大尺度", "album/t178/"),
    ("骨感", "album/t88/"),
    ("美臀", "album/t95/"),
    ("肉感", "album/t185/"),
    ("美腿", "album/t166/"),
    ("清新", "album/t137/"),
    ("白嫩", "album/t130/"),
    ("尤物", "album/t149/"),
    ("小麦色", "album/t101/"),
    ("波涛胸涌", "album/t131/"),
    ("人间胸器", "album/t143/"),
    ("街拍", "album/t160/"),
    ("浴室", "album/t116/"),
    ("户外", "album/t126/"),
    ("沙滩", "album/t169/"),
    ("泳池", "album/t190/"),
    ("家居", "album/t161/"),
    ("私房照", "album/t176/"),
    ("中国内地", "album/t92/"),
    ("香港", "album/t155/"),
    ("澳门", "album/t152/"),
    ("台湾", "album/t165/"),
    ("日本", "album/t108/"),
    ("韩国", "album/t180/"),
    ("马来西亚", "album/t90/"),
    ("泰国", "album/t156/"),
    ("欧美", "album/t150/"),
    ("混血", "album/t191/"),
    ("爱蜜社", "album/t1/"),
    ("尤蜜荟", "album/t133/"),
    ("蜜桃社", "album/t110/"),
    ("尤物馆", "album/t91/"),
    ("美媛馆", "album/t102/"),
    ("波萝社", "album/t119/"),
    ("推女郎", "album/t120/"),
    ("兔几盟", "album/t121/"),
    ("爱尤物", "album/t127/"),
    ("尤果网", "album/t162/"),
    ("青豆客", "album/t163/"),
    ("推女神", "album/t192/"),
    ("魅妍社", "album/t122/"),
    ("头条女神", "album/t89/"),
    ("克拉女神", "album/t94/"),
    ("御女郎", "album/t105/"),
    ("嗲囡囡", "album/t113/"),
    ("优星馆", "album/t135/"),
    ("星乐园", "album/t134/"),
    ("语画界", "album/t193/"),
    ("秀人网", "album/t147/"),
    ("影私荟", "album/t164/"),
    ("治愈系", "album/t170/"),
    ("糖果画报", "album/t144/"),
    ("顽味生活", "album/t182/"),
    ("飞图网", "album/t109/"),
    ("激萌文化", "album/t125/"),
    ("模范学院", "album/t154/"),
    ("花の颜", "album/t136/"),
    ("YS-Web套图", "album/t172/"),
    ("DGC套图", "album/t111/"),
    ("Young Champion", "album/t117/"),
    ("Bomb.tv", "album/t132/"),
    ("Sabra.net", "album/t142/"),
    ("Weekly Young Jump", "album/t174/"),
    ("Weekly Big Comic Spirits", "album/t177/"),
    ("@misty", "album/t181/"),
    ("Weekly Playboy", "album/t188/"),
    ("Young Magazine", "album/t145/"),
];

pub struct Xsnvshen {
    info: SourceInfo,
    net: Net,
}

impl Xsnvshen {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "秀色女神".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("秀色女神 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn list_url(path: &str, page: i32) -> String {
        let base = format!("{BASE_URL}/{path}");
        if page > 1 {
            format!("{base}?p={page}")
        } else {
            base
        }
    }

    fn parse_album_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let item_sel = selector("ul.list > li:not([aria-hidden]) > a")?;
        let title_sel = selector(".txtbts3")?;
        let image_sel = selector("img")?;
        let mut mangas = Vec::new();
        for link in doc.select(&item_sel).filter(|link| is_album_href(link)) {
            let title = link
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing .txtbts3".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(title),
                thumbnail_url: thumbnail(base, link, &image_sel),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(doc)?,
        })
    }

    fn parse_model_albums(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let item_sel = selector(".star-mod-ul li > a")?;
        let image_sel = selector("img")?;
        let mut mangas = Vec::new();
        for link in doc.select(&item_sel).filter(|link| is_album_href(link)) {
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(link.attr("title").unwrap_or_default().to_owned()),
                thumbnail_url: thumbnail(base, link, &image_sel),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(doc)?,
        })
    }

    fn parse_search(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let item_sel = selector("ul.list_3c li")?;
        let link_sel = selector(".titlebox a")?;
        let image_sel = selector(".picbox img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            if !item.select(&link_sel).any(|link| is_album_href(&link)) {
                continue;
            }
            let link = item
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing .titlebox a".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: thumbnail(base, item, &image_sel),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn parse_details(doc: &Html, base: &Url) -> Result<(SManga, SChapter), SourceError> {
        let info_sel = selector("em")?;
        let title_sel = selector(".titlebox h1")?;
        let author_sel = selector(".position a[href^='/girl/']")?;
        let genre_sel = selector(".poster-nav a[href^='/album/t'] span")?;
        let image_sel = selector("#arcbox img[datafull]")?;
        let synopsis_sel = selector("#arcbox > p")?;
        let image_descendant_sel = selector("img")?;
        let info = doc
            .select(&info_sel)
            .map(jsoup_text)
            .find(|text| text.contains("更新"))
            .unwrap_or_default();
        let photos = PHOTO_COUNT_RE
            .as_ref()
            .and_then(|regex| regex.captures(&info))
            .and_then(|captures| captures.get(1))
            .map(|group| group.as_str().to_owned());
        let title = doc
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing .titlebox h1".to_owned()))?;
        let author = doc
            .select(&author_sel)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty());
        let mut genres: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
        genres.retain(|genre| !genre.is_empty());
        let genre = Some(genres.join(", ")).filter(|genre| !genre.is_empty());
        let thumbnail_url = doc
            .select(&image_sel)
            .next()
            .map(|image| photo_thumbnail(base, image))
            .filter(|url| !url.is_empty());
        let synopsis = doc
            .select(&synopsis_sel)
            .find(|paragraph| paragraph.select(&image_descendant_sel).next().is_none())
            .map(jsoup_text)
            .filter(|text| !text.is_empty());
        let description = description(
            synopsis.as_deref(),
            photos.as_deref().map(|photos| format!("{photos} 张")),
        );
        let date = UPDATE_DATE_RE
            .as_ref()
            .and_then(|regex| regex.captures(&info))
            .and_then(|captures| captures.get(1))
            .map(|group| parse_date(group.as_str()));
        let pages = doc.select(&selector("#touch_page option")?).count().max(1);
        let mut memo = Map::new();
        memo.insert(
            "pages".to_owned(),
            Value::from(i64::try_from(pages).unwrap_or(i64::MAX)),
        );
        let manga = SManga {
            title: Some(title),
            thumbnail_url,
            author,
            genres,
            extra_info: [("照片", photos.as_ref().map(|v| format!("{v} 张")))]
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
            description,
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        };
        let chapter = SChapter {
            url: String::new(),
            name: photos.map_or_else(|| "图集".to_owned(), |photos| format!("共 {photos} 张")),
            number: Some("1".into()),
            chapter_number: 1.0,
            date_upload: date.unwrap_or(0),
            scanlator: None,
            memo,
            ..Default::default()
        };
        Ok((manga, chapter))
    }

    fn is_site_url(url: &Url) -> bool {
        url.host_str()
            .map(|host| host.trim_start_matches("www.").trim_start_matches("m."))
            == Some(BASE_HOST)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if !Self::is_site_url(url) {
            return Ok(None);
        }
        let segments = path_segments(url);
        if segments.first() != Some(&"album") {
            return Ok(None);
        }
        let Some(id) = segments.get(1).filter(|id| is_digits(id)) else {
            return Ok(None);
        };
        let path = format!("/album/{id}");
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{path}")).await?;
        let (mut manga, _) = Self::parse_details(&doc, &base)?;
        manga.url = path;
        Ok(Some(manga))
    }

    async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let segments = path_segments(url);
        let section = segments.first().copied().unwrap_or_default();
        let id = segments.get(1).copied().unwrap_or_default();
        if !Self::is_site_url(url) {
            return Ok(MangasPage::default());
        }
        if section == "girl" && is_digits(id) {
            let (doc, base) = self
                .get_doc(&Self::list_url(&format!("girl/{id}"), page))
                .await?;
            return Self::parse_model_albums(&doc, &base);
        }
        if section == "album" && is_tag_id(id) {
            let (doc, base) = self
                .get_doc(&Self::list_url(&format!("album/{id}/"), page))
                .await?;
            return Self::parse_album_list(&doc, &base);
        }
        Ok(match self.manga_by_url(url).await? {
            Some(manga) => MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            },
            None => MangasPage::default(),
        })
    }

    async fn fetch_update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let (mut details, mut chapter) = Self::parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        chapter.url.clone_from(&manga.url);
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "td"
            | "th"
            | "tr"
            | "ul"
    )
}

fn append_text(element: ElementRef<'_>, output: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(text) => output.push_str(&text.text),
            Node::Element(inner) if inner.name() == "br" => output.push(' '),
            Node::Element(inner) if !matches!(inner.name(), "script" | "style") => {
                let separated = block(inner.name());
                if separated {
                    output.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, output);
                }
                if separated {
                    output.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn path_segments(url: &Url) -> Vec<&str> {
    url.path_segments()
        .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect())
}

fn is_album_href(link: &ElementRef<'_>) -> bool {
    link.attr("href").is_some_and(|href| {
        href.strip_prefix("/album/")
            .is_some_and(|rest| !rest.is_empty() && is_digits(rest))
    })
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_tag_id(text: &str) -> bool {
    text.strip_prefix('t')
        .is_some_and(|rest| !rest.is_empty() && is_digits(rest))
}

fn thumbnail(base: &Url, element: ElementRef<'_>, image_sel: &Selector) -> Option<String> {
    element
        .select(image_sel)
        .next()
        .map(|image| abs_url(base, image, "src"))
        .filter(|url| !url.is_empty())
}

fn photo_thumbnail(base: &Url, image: ElementRef<'_>) -> String {
    let full = abs_url(base, image, "datafull");
    let Ok(url) = Url::parse(&full) else {
        return String::new();
    };
    let path = url.path();
    let directory = path
        .rsplit_once('/')
        .map_or(path, |(directory, _)| directory);
    url.join(&format!("/thumb_205x308{directory}/cover.jpg"))
        .map_or_else(|_| String::new(), Into::into)
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let option_sel = selector("#touch_page option")?;
    let options: Vec<ElementRef> = doc.select(&option_sel).collect();
    let selected = options
        .iter()
        .position(|option| option.attr("selected").is_some());
    let last = options.len().saturating_sub(1);
    Ok(selected.is_some_and(|index| index < last))
}

fn parse_date(date: &str) -> i64 {
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .and_then(|date| {
            date.and_hms_opt(0, 0, 0)
                .and_then(|date| Shanghai.from_local_datetime(&date).earliest())
        })
        .map_or(0, |date| date.timestamp_millis())
}

fn escape_markdown(text: &str) -> String {
    let indented = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<&str>>()
        .join("\n");
    let inline: String = indented
        .chars()
        .flat_map(|character| {
            if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
                vec!['\\', character]
            } else {
                vec![character]
            }
        })
        .collect();
    let blocks = inline
        .split('\n')
        .map(escape_block_start)
        .collect::<Vec<String>>()
        .join("\n");
    escape_backticks(&blocks)
}

fn escape_block_start(line: &str) -> String {
    let escaped = || format!("\\{line}");
    if line.starts_with('>') {
        return escaped();
    }
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if (1..=6).contains(&hashes) && line.chars().nth(hashes).is_none_or(char::is_whitespace) {
        return escaped();
    }
    if (line.starts_with('-') || line.starts_with('+'))
        && line.chars().nth(1).is_none_or(char::is_whitespace)
    {
        return escaped();
    }
    if line.starts_with("~~~") {
        return escaped();
    }
    if line
        .chars()
        .next()
        .is_some_and(|first| matches!(first, '-' | '=' | ':' | '|' | '~'))
        && line
            .chars()
            .all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return escaped();
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits)
        && let Some((index, marker)) = line.char_indices().nth(digits)
        && matches!(marker, '.' | ')')
        && line[index + marker.len_utf8()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        let mut out = String::with_capacity(line.len() + 1);
        out.push_str(&line[..index]);
        out.push('\\');
        out.push_str(&line[index..]);
        return out;
    }
    line.to_owned()
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let characters: Vec<char> = text.chars().collect();
    for (index, character) in characters.iter().enumerate() {
        if *character == '`'
            && characters
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&'`'))
        {
            out.push('\\');
        }
        out.push(*character);
    }
    out
}

fn description(text: Option<&str>, photos: Option<String>) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape_markdown(text));
    }
    if let Some(photos) = photos
        .map(|photos| photos.trim().to_owned())
        .filter(|photos| !photos.is_empty())
    {
        sections.push(format!(
            "**{}:** {}",
            escape_markdown("照片"),
            escape_markdown(&photos)
        ));
    }
    Some(sections.join("\n\n")).filter(|description| !description.is_empty())
}

#[async_trait]
impl Source for Xsnvshen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "标签".to_owned(),
            values: TAGS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        }])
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
        let (doc, base) = self.get_doc(&Self::list_url("album/", page)).await?;
        Self::parse_album_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&Self::list_url("album/new/", page)).await?;
        Self::parse_album_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return self.mangas_by_url(&url, page).await;
        }
        if query.trim().is_empty() {
            let path = tag_value(filters);
            let (doc, base) = self.get_doc(&Self::list_url(path, page)).await?;
            return Self::parse_album_list(&doc, &base);
        }
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.set_path("/search");
        url.query_pairs_mut().append_pair("w", query.trim());
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Self::parse_search(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(&manga).await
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
        let pages = chapter
            .memo
            .get("pages")
            .and_then(Value::as_i64)
            .unwrap_or(1);
        let image_sel = selector("#arcbox img[datafull]")?;
        let path = chapter.url.trim_start_matches('/');
        let mut images: Vec<(String, String)> = Vec::new();
        for page in 1..=pages {
            let page_url = Self::list_url(path, i32::try_from(page).unwrap_or(1));
            let (doc, base) = self.get_doc(&page_url).await?;
            for image in doc.select(&image_sel) {
                images.push((page_url.clone(), abs_url(&base, image, "datafull")));
            }
        }
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, (page_url, image_url))| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: page_url,
                image_url: Some(image_url),
                music_key: None,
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
        let request = Request::get(url).header("Referer", page.url.as_str());
        let fetched = self.net.send(request).await?.success()?.into_fetched();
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

fn tag_value(filters: &[FilterChange]) -> &'static str {
    let state = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    TAGS.get(state).map_or(TAGS[0].1, |(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_add_the_page_only_after_the_first() {
        assert_eq!(
            Xsnvshen::list_url("album/", 1),
            "https://m.xsnvshen.com/album/"
        );
        assert_eq!(
            Xsnvshen::list_url("album/t97/", 2),
            "https://m.xsnvshen.com/album/t97/?p=2"
        );
        assert_eq!(
            Xsnvshen::list_url("album/23860", 7),
            "https://m.xsnvshen.com/album/23860?p=7"
        );
    }

    #[test]
    fn album_hrefs_need_a_numeric_id() {
        let html = r#"<ul class="list">
            <li><a href="/album/12"><img src="//img.example/12.jpg"/><div class="txtbts3">a</div></a></li>
            <li aria-hidden="true"><a href="/album/13"><div class="txtbts3">b</div></a></li>
            <li><a href="/album/t12/"><div class="txtbts3">c</div></a></li></ul>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse(BASE_URL).expect("base url");
        let page = Xsnvshen::parse_album_list(&doc, &base).unwrap_or_default();
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/album/12");
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://img.example/12.jpg")
        );
    }

    #[test]
    fn dates_use_the_beijing_zone() {
        assert_eq!(parse_date("2017-09-02"), 1_504_281_600_000);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn details_keep_the_photo_count_and_the_pages() {
        let html = r#"<div class="titlebox"><h1><a href="/album/1">t</a></h1></div>
            <div class="position"><a href="/girl/9">who</a></div>
            <div id="arcbox"><p>story</p><p><img datafull="https://img.x.com/album/2/3/000.jpg"/></p></div>
            <div class="poster-nav"><a href="/album/t95/"><span>g</span></a></div>
            <div><em>更新：2017-09-02&nbsp;&nbsp; 共 <span>65</span> 张照片</em></div>
            <select id="touch_page"><option selected="selected">1</option><option>2</option><option>3</option></select>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse(BASE_URL).expect("base url");
        let (manga, chapter) = Xsnvshen::parse_details(&doc, &base).unwrap_or_default();
        assert_eq!(manga.title.as_deref(), Some("t"));
        assert_eq!(manga.author.as_deref(), Some("who"));
        assert_eq!(manga.genre.as_deref(), Some("g"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://img.x.com/thumb_205x308/album/2/3/cover.jpg")
        );
        assert_eq!(
            manga.description.as_deref(),
            Some("story\n\n**照片:** 65 张")
        );
        assert_eq!(chapter.name, "共 65 张");
        assert_eq!(chapter.date_upload, 1_504_281_600_000);
        assert_eq!(chapter.memo.get("pages").and_then(Value::as_i64), Some(3));
    }

    #[test]
    fn next_page_is_any_selected_option_before_the_last() {
        let last = r#"<select id="touch_page"><option>1</option><option selected="selected">2</option></select>"#;
        let first = r#"<select id="touch_page"><option selected="selected">1</option><option>2</option></select>"#;
        assert!(!has_next_page(&Html::parse_document(last)).unwrap_or(true));
        assert!(has_next_page(&Html::parse_document(first)).unwrap_or(false));
    }

    #[test]
    fn markdown_escapes_inline_markers() {
        assert_eq!(escape_markdown("a*b"), "a\\*b");
        assert_eq!(escape_markdown("1. x"), "1\\. x");
    }
}
