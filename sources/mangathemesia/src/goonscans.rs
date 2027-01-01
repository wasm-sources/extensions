use std::fmt::Write;

use ext_common::api::{MangasPage, Request, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use url::Url;

use crate::MangaThemesia;
use crate::html::{abs, error, first, select, strip_domain, text};
use crate::parse::image_attr;
use crate::sites::Site;

const BOUNDARY: &str = "----goonscansFormBoundary5Rt3Nw8Lc1Hd";
const NONCE_PATTERN: &str = r"'nonce',\s*'([^']+)'";

#[derive(Deserialize)]
struct LiveSearch {
    data: LiveSearchData,
}

#[derive(Deserialize)]
struct LiveSearchData {
    html: String,
}

pub(crate) fn title_list_url(
    base: &str,
    page: i32,
    order: Option<&str>,
) -> Result<String, SourceError> {
    let mut url = Url::parse(base).map_err(|err| error(err.to_string()))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| error("cannot extend site URL"))?;
        path.clear().push("title");
        if page > 1 {
            path.extend(["page", &page.to_string()]);
        }
        path.push("");
    }
    if let Some(order) = order {
        let value = match order {
            "popular" => "top_rated",
            "update" => "latest_chapter",
            other => other,
        };
        url.query_pairs_mut().append_pair("orderby", value);
    }
    Ok(url.into())
}

pub(crate) async fn live_search(
    source: &MangaThemesia,
    term: &str,
) -> Result<MangasPage, SourceError> {
    let term = term.trim();
    if term.chars().count() < 2 {
        return Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        });
    }
    let search_url = format!("{}/search/", source.base_url());
    let nonce = {
        let doc = source.get_doc(search_url.clone()).await?;
        nonce_from(&doc.html)?
    };
    let (content_type, body) = multipart(&[
        ("action", "glsa_live_search"),
        ("term", term),
        ("nonce", &nonce),
    ]);
    let url = format!("{}/wp-admin/admin-ajax.php", source.base_url());
    let request = Request::post(url, body)
        .header("Content-Type", content_type)
        .header("Referer", search_url)
        .header("X-Requested-With", "XMLHttpRequest");
    let response = source.send(request).await?;
    let live: LiveSearch =
        serde_json::from_str(&response.text()).map_err(|err| error(err.to_string()))?;
    let base = Url::parse(&source.base_url()).map_err(|err| error(err.to_string()))?;
    let fragment = Html::parse_fragment(&live.data.html);
    let mangas = select(fragment.root_element(), "a.result-item")?
        .into_iter()
        .map(|el| result_entry(el, &base, &source.site))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn nonce_from(doc: &Html) -> Result<String, SourceError> {
    let regex = Regex::new(NONCE_PATTERN).map_err(|err| error(err.to_string()))?;
    select(doc.root_element(), "script")?
        .into_iter()
        .map(|script| script.text().collect::<String>())
        .filter(|data| data.contains("glsa_live_search"))
        .find_map(|data| {
            regex
                .captures(&data)
                .and_then(|captures| captures.get(1))
                .map(|nonce| nonce.as_str().to_owned())
        })
        .ok_or_else(|| error("live search nonce not found"))
}

fn result_entry(el: ElementRef<'_>, base: &Url, site: &Site) -> Result<SManga, SourceError> {
    let title =
        first(el, ".result-title")?.ok_or_else(|| error("live search result without a title"))?;
    let thumbnail = first(el, "img")?.map_or_default(|img| image_attr(img, base, site));
    let href = abs(base, el.value().attr("href").unwrap_or_default());
    Ok(SManga {
        url: strip_domain(&href),
        title: Some(text(title)),
        thumbnail_url: Some(thumbnail),
        ..SManga::default()
    })
}

fn multipart(parts: &[(&str, &str)]) -> (String, Vec<u8>) {
    let mut body = String::new();
    for (name, value) in parts {
        let _formatted = write!(
            body,
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    let _formatted = write!(body, "--{BOUNDARY}--\r\n");
    (
        format!("multipart/form-data; boundary={BOUNDARY}"),
        body.into_bytes(),
    )
}
