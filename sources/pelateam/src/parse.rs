use std::sync::LazyLock;

use chrono::{LocalResult, NaiveDate, TimeZone};
use chrono_tz::Europe::Rome;
use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use url::Url;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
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
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

static NUMBER_RE: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"\d+(?:\.\d+)?").ok());
static IMAGE_RE: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"imageArray\[\d+]\s*=\s*'([^']+)'").ok());

pub(crate) fn parse_series_list(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = parse_selector("div.listed")?;
    doc.select(&card_sel)
        .map(|card| parse_series(card, base))
        .collect()
}

pub(crate) fn find_series_card(doc: &Html) -> Result<ElementRef<'_>, SourceError> {
    let card_sel = parse_selector("div.listed2")?;
    doc.select(&card_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing series card".to_owned()))
}

pub(crate) fn parse_series(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let name_sel = parse_selector(".nomeserie a")?;
    let link = card
        .select(&name_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing series link".to_owned()))?;
    let href = abs_url(base, link, "href");
    let parsed = Url::parse(&href)
        .map_err(|error| SourceError::Other(format!("invalid series url {href}: {error}")))?;
    let manga_name = parsed
        .query_pairs()
        .find(|(key, _)| key == "manga")
        .map(|(_, value)| value.into_owned());
    let thumb_sel = parse_selector("a.thumb img")?;
    let thumbnail_url = card
        .select(&thumb_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let info = info_block(card, true)?;
    let author = info.and_then(|info| value(info, "Storia"));
    let artist = info.and_then(|info| value(info, "Disegni"));
    let status = match info.and_then(|info| value(info, "Stato")).as_deref() {
        Some("In corso") => 1,
        Some("Concluso") => 2,
        _ => 0,
    };
    let description = info_block(card, false)?.map(jsoup_text);
    Ok(SManga {
        url: manga_name.ok_or_else(|| SourceError::Other("missing manga parameter".to_owned()))?,
        title: Some(jsoup_text(link)),
        artist,
        author,
        description,
        genre: None,
        status,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn info_block(
    card: ElementRef<'_>,
    with_bold: bool,
) -> Result<Option<ElementRef<'_>>, SourceError> {
    let info_sel = parse_selector(".riqtesto")?;
    let bold_sel = parse_selector("b")?;
    Ok(card
        .select(&info_sel)
        .find(|info| info.select(&bold_sel).next().is_some() == with_bold))
}

fn value(info: ElementRef<'_>, label: &str) -> Option<String> {
    let bold_sel = Selector::parse("b").ok()?;
    let wanted = label.to_lowercase();
    for bold in info.select(&bold_sel) {
        if !own_text(bold).to_lowercase().contains(&wanted) {
            continue;
        }
        let node = bold.next_sibling()?;
        let Node::Text(text) = node.value() else {
            return None;
        };
        let value = text.text.trim();
        return (!value.is_empty()).then(|| value.to_owned());
    }
    None
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let card = find_series_card(doc)?;
    let latest_sel = parse_selector(".riqcap12")?;
    let latest = card.select(&latest_sel).next();
    let latest_anchor_sel = parse_selector("a")?;
    let latest_date_sel = parse_selector("c1")?;
    let latest_name = latest
        .and_then(|card| card.select(&latest_anchor_sel).next())
        .map(jsoup_text)
        .map(|text| {
            text.split_once(':')
                .map_or(text.as_str(), |(_, rest)| rest)
                .trim()
                .to_owned()
        });
    let latest_date = latest
        .and_then(|card| card.select(&latest_date_sel).next())
        .map_or(0, |date| parse_rome_date(&jsoup_text(date)));
    let link_sel = parse_selector("a[title='Capitolo Italiano']")?;
    let bold_sel = parse_selector("b")?;
    let mut chapters = Vec::new();
    for (index, link) in doc.select(&link_sel).enumerate() {
        let name = link
            .select(&bold_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let number = NUMBER_RE
            .as_ref()
            .and_then(|re| re.find(&name))
            .and_then(|found| found.as_str().parse::<f32>().ok())
            .unwrap_or(-1.0);
        let date_upload = if index == 0 && latest_name.as_deref() == Some(name.as_str()) {
            latest_date
        } else {
            0
        };
        chapters.push(SChapter {
            url: crate::strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: number,
            date_upload,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_rome_date(text: &str) -> i64 {
    let parsed = NaiveDate::parse_from_str(text, "%d/%m/%Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0));
    match parsed.map(|naive| Rome.from_local_datetime(&naive)) {
        Some(LocalResult::Single(date)) => date.timestamp_millis(),
        _ => 0,
    }
}

pub(crate) fn parse_page_images(doc: &Html, chapter_url: &Url) -> Vec<Page> {
    let Ok(script_sel) = Selector::parse("script") else {
        return Vec::new();
    };
    let Some(script) = doc.select(&script_sel).find(|script| {
        script
            .text()
            .collect::<String>()
            .to_lowercase()
            .contains("imagearray")
    }) else {
        return Vec::new();
    };
    let data: String = script.text().collect();
    let Some(re) = IMAGE_RE.as_ref() else {
        return Vec::new();
    };
    re.captures_iter(&data)
        .enumerate()
        .map(|(index, capture)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: capture
                .get(1)
                .and_then(|path| chapter_url.join(path.as_str()).ok())
                .map(Into::into),
            music_key: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://pelateam.org/Computer/").unwrap()
    }

    #[test]
    fn series_cards_keep_the_manga_query_parameter() {
        let html = r#"
            <div class="listed">
              <div class="nomeserie"><a href="?manga=Some+Series&volume=x">Some Series</a></div>
              <a href='?manga=Some+Series&volume=x' class='thumb'><img src='content/Some%20Series/thumb.jpg'/></a>
              <div class='riqcap12'><a href='?manga=Some+Series&chapter=1'>Ultimo capitolo: Chapter 1</a><c1>09/10/2025</c1></div>
              <div class='riqtesto'>
                <b>Storia:</b> One
                <br>
                <b>Disegni:</b> Two
                <br>
                <b>Stato:</b> Concluso
              </div>
            </div>
            <div class="listed">
              <div class="nomeserie"><a href="?manga=Other&volume=y">Other</a></div>
              <div class='riqtesto'><b>Stato:</b> In corso</div>
            </div>
        "#;
        let doc = Html::parse_document(html);
        let series = parse_series_list(&doc, &base()).unwrap();
        assert_eq!(series.first().unwrap().url, "Some Series");
        assert_eq!(series.first().unwrap().author.as_deref(), Some("One"));
        assert_eq!(series.first().unwrap().artist.as_deref(), Some("Two"));
        assert_eq!(series.first().unwrap().status, 2);
        assert_eq!(series.get(1).unwrap().status, 1);
        assert_eq!(series.get(1).unwrap().title.as_deref(), Some("Other"));
    }

    #[test]
    fn chapter_numbers_come_from_their_names() {
        let html = r#"
            <div class="listed2">
              <div class="nomeserie"><a href="?manga=S">S</a></div>
              <div class='riqcap12'><a href='?manga=S&chapter=x'>Ultimo capitolo: Chapter 12.5</a><c1>09/10/2025</c1></div>
              <div class='riqtesto'><b>Stato:</b> In corso</div>
            </div>
            <a href="?manga=S&chapter=12" title="Capitolo Italiano"><b>Chapter 12.5</b></a>
            <a href="?manga=S&chapter=11" title="Capitolo Italiano"><b>Chapter 11</b></a>
        "#;
        let doc = Html::parse_document(html);
        let chapters = parse_chapters(&doc, &base()).unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().chapter_number, 12.5);
        assert_ne!(chapters.first().unwrap().date_upload, 0);
        assert_eq!(chapters.get(1).unwrap().chapter_number, 11.0);
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);
    }

    #[test]
    fn rome_dates_use_summer_time() {
        let summer = parse_rome_date("09/10/2025");
        let winter = parse_rome_date("09/01/2025");
        assert_eq!((summer / 3_600_000) % 24, 22);
        assert_eq!((winter / 3_600_000) % 24, 23);
    }

    #[test]
    fn image_arrays_resolve_against_the_chapter_url() {
        let html = r"
            <script>
            imageArray = new Array();
            imageArray[0]='content/Some Series/ch 1/00.jpg';
            imageArray[1]='content/Some Series/ch 1/01.jpg';
            </script>
        ";
        let doc = Html::parse_document(html);
        let url = Url::parse("https://pelateam.org/Computer/?manga=Some+Series").unwrap();
        let pages = parse_page_images(&doc, &url);
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://pelateam.org/Computer/content/Some%20Series/ch%201/00.jpg")
        );
    }
}
