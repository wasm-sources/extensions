use std::collections::HashSet;

use ext_common::api::{Page, SourceError};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{jsoup_text, selector};

const MODE_TIME_KEY: &str = "999";
const MODE_FACE_XML: &str = "7";
const MODE_PAGE_XML: &str = "8";
const VIEW_MODE_VERTICAL: &str = "2";
const VIEW_MODE_HYBRID: &str = "4";
const CODE_SUCCESS: &str = "1000";
const CODE_VIEW_MODE_ERROR: &str = "2005";
const PAGE_FRAGMENT: &str = "csr-page";
const HALF_LEFT: &str = "L";
const HALF_RIGHT: &str = "R";

pub(crate) struct Viewer {
    cgi: Url,
    param: String,
    trial: Option<String>,
}

pub(crate) fn viewer_params(doc: &Html, viewer: &Url) -> Result<Viewer, SourceError> {
    let meta = doc
        .select(&selector("div#meta")?)
        .next()
        .filter(|_| query(viewer, "c").is_none());
    if let Some(meta) = meta {
        let cgi = resolve(
            viewer,
            input_value(meta, "cgi")?.unwrap_or_default().as_str(),
        )?;
        return Ok(Viewer {
            cgi,
            param: input_value(meta, "param")?.unwrap_or_default(),
            trial: input_value(meta, "trial")?,
        });
    }
    if query(viewer, "c").is_some() {
        return Err(SourceError::Unsupported);
    }
    let cgi = query(viewer, "cgi")
        .map(|cgi| resolve(viewer, &cgi))
        .transpose()?
        .ok_or_else(|| SourceError::Other("viewer error: missing cgi".to_owned()))?;
    Ok(Viewer {
        cgi,
        param: query(viewer, "param").unwrap_or_default().replace(' ', "+"),
        trial: query(viewer, "trial"),
    })
}

pub(crate) async fn fetch_pages(net: &Net, viewer: Viewer) -> Result<Vec<Page>, SourceError> {
    fetch_comic(net, &viewer.cgi, &viewer.param, viewer.trial.as_deref()).await
}

async fn fetch_comic(
    net: &Net,
    cgi: &Url,
    param: &str,
    trial: Option<&str>,
) -> Result<Vec<Page>, SourceError> {
    let referer = cgi
        .join("./")
        .map_err(|error| SourceError::Other(error.to_string()))?
        .to_string();
    let mut view_mode = VIEW_MODE_HYBRID;
    let mut time_key = fetch_time_key(net, cgi, param, view_mode, &referer).await?;
    if time_key.code == CODE_VIEW_MODE_ERROR {
        view_mode = VIEW_MODE_VERTICAL;
        time_key = fetch_time_key(net, cgi, param, view_mode, &referer).await?;
    }
    if time_key.code != CODE_SUCCESS {
        return Err(SourceError::Other(format!(
            "Viewer error: {}",
            time_key.text
        )));
    }
    let key = time_key.key;
    let face_url = file_url(cgi, MODE_FACE_XML, "face.xml", view_mode, &key);
    let face = fetch_xml(net, face_url, &referer).await?;
    let total_pages = text_of(&face, "totalpage")?
        .parse::<usize>()
        .map_err(|error| SourceError::Other(format!("invalid page count: {error}")))?;
    let grid_width = text_of(&face, "scramble > width")?;
    let grid_height = text_of(&face, "scramble > height")?;

    let page_numbers: Vec<usize> = match trial.and_then(|trial| {
        let mut parts = trial.split('_');
        let first = parts.next()?.parse().ok()?;
        let last = parts.next()?.parse().ok()?;
        parts.next().is_none().then_some((first, last))
    }) {
        Some((first, last)) => (first..=last).collect(),
        None => (0..total_pages).collect(),
    };

    let spreads: HashSet<usize> = if text_of(&face, "optionid")?.contains("Omf") {
        text_of(&face, "doublepagesmap")?
            .split(',')
            .filter_map(|value| value.trim().parse().ok())
            .collect()
    } else {
        HashSet::new()
    };

    let halves = if text_of(&face, "binding")? == "1" {
        [HALF_LEFT, HALF_RIGHT]
    } else {
        [HALF_RIGHT, HALF_LEFT]
    };
    let fragment = format!("{PAGE_FRAGMENT},{grid_width},{grid_height}");

    let mut pages = Vec::new();
    for page_number in page_numbers {
        let page_url = file_url(
            cgi,
            MODE_PAGE_XML,
            &format!("{page_number:04}.xml"),
            view_mode,
            &key,
        );
        let fragments: &[&str] = if spreads.contains(&page_number) {
            &halves
        } else {
            &[]
        };
        if fragments.is_empty() {
            pages.push(page_with_fragment(&page_url, &fragment, pages.len()));
        } else {
            for half in fragments {
                let fragment = format!("{fragment},{half}");
                pages.push(page_with_fragment(&page_url, &fragment, pages.len()));
            }
        }
    }
    Ok(pages)
}

fn page_with_fragment(page_url: &Url, fragment: &str, index: usize) -> Page {
    let mut url = page_url.clone();
    url.set_fragment(Some(fragment));
    Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url: Some(url.to_string()),
        music_key: None,
    }
}

struct TimeKey {
    code: String,
    key: String,
    text: String,
}

async fn fetch_time_key(
    net: &Net,
    cgi: &Url,
    param: &str,
    view_mode: &str,
    referer: &str,
) -> Result<TimeKey, SourceError> {
    let mut url = cgi.clone();
    url.query_pairs_mut()
        .append_pair("mode", MODE_TIME_KEY)
        .append_pair("reqtype", "1")
        .append_pair("vm", view_mode)
        .append_pair("param", param);
    let doc = fetch_xml(net, url, referer).await?;
    Ok(TimeKey {
        code: text_of(&doc, "code")?,
        key: text_of(&doc, "content")?,
        text: jsoup_text_doc(&doc),
    })
}

fn file_url(cgi: &Url, mode: &str, file: &str, view_mode: &str, key: &str) -> Url {
    let mut url = cgi.clone();
    url.query_pairs_mut()
        .append_pair("mode", mode)
        .append_pair("reqtype", "0")
        .append_pair("vm", view_mode)
        .append_pair("file", file)
        .append_pair("param", key);
    url
}

async fn fetch_xml(net: &Net, url: Url, referer: &str) -> Result<Html, SourceError> {
    let request = Request::get(url.to_string())
        .header("Referer", referer)
        .header("X-Requested-With", "XMLHttpRequest");
    let body = net.send(request).await?.success()?.text();
    Ok(Html::parse_document(&body))
}

fn text_of(doc: &Html, css: &str) -> Result<String, SourceError> {
    Ok(doc
        .select(&selector(css)?)
        .next()
        .map_or_else(String::new, jsoup_text))
}

fn jsoup_text_doc(doc: &Html) -> String {
    let raw: String = doc.root_element().text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn input_value(scope: ElementRef<'_>, name: &str) -> Result<Option<String>, SourceError> {
    let css = format!("input[name={name}]");
    Ok(scope
        .select(&selector(&css)?)
        .next()
        .and_then(|input| input.attr("value"))
        .map(str::to_owned))
}

fn query(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

fn resolve(base: &Url, value: &str) -> Result<Url, SourceError> {
    base.join(value)
        .map_err(|error| SourceError::Other(format!("invalid viewer url {value}: {error}")))
}
