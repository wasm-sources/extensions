use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PostDto {
    pub slug: String,
    link: String,
    title: RenderedDto,
    #[serde(rename = "date_gmt")]
    pub date_gmt: Option<String>,
    #[serde(rename = "class_list")]
    class_list_json: Option<Value>,
    #[serde(rename = "_embedded")]
    embedded: Option<EmbeddedDto>,
    content: Option<RenderedDto>,
}

impl PostDto {
    pub(crate) fn plain_title(&self) -> String {
        unescape_entities(&self.title.rendered)
    }

    pub(crate) fn content_text(&self) -> String {
        let Some(rendered) = self
            .content
            .as_ref()
            .map(|content| content.rendered.as_str())
        else {
            return String::new();
        };
        let Ok(selector) = Selector::parse("body") else {
            return String::new();
        };
        let doc = Html::parse_document(&format!("<html><body>{rendered}</body></html>"));
        doc.select(&selector)
            .next()
            .map_or_else(String::new, |body| body.text().collect())
    }

    pub(crate) fn path(&self) -> String {
        url::Url::parse(&self.link)
            .map_or_else(|_| format!("/{}/", self.slug), |url| url.path().to_owned())
    }

    pub(crate) fn class_list(&self) -> Vec<String> {
        match &self.class_list_json {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Some(Value::Object(map)) => map
                .values()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn terms(&self) -> Vec<&TermDto> {
        self.embedded.as_ref().map_or_else(Vec::new, |embedded| {
            embedded.terms.iter().flatten().collect()
        })
    }

    pub(crate) fn thumbnail(&self) -> Option<String> {
        let media = self.embedded.as_ref()?.media.first()?;
        let sizes = media
            .details
            .as_ref()
            .and_then(|details| details.get("sizes"));
        for size in ["medium_large", "large", "medium"] {
            if let Some(url) = sizes
                .and_then(|sizes| sizes.get(size))
                .and_then(|size| size.get("source_url"))
                .and_then(Value::as_str)
            {
                return Some(url.to_owned());
            }
        }
        media.source_url.clone()
    }
}

#[derive(Deserialize)]
pub(crate) struct RenderedDto {
    pub rendered: String,
}

#[derive(Deserialize)]
pub(crate) struct EmbeddedDto {
    #[serde(rename = "wp:featuredmedia", default)]
    media: Vec<MediaDto>,
    #[serde(rename = "wp:term", default)]
    terms: Vec<Vec<TermDto>>,
}

#[derive(Deserialize)]
pub(crate) struct MediaDto {
    #[serde(rename = "source_url")]
    source_url: Option<String>,
    #[serde(rename = "media_details")]
    details: Option<Value>,
}

#[derive(Deserialize)]
pub(crate) struct TermDto {
    pub slug: String,
    name: String,
}

impl TermDto {
    pub(crate) fn plain_name(&self) -> String {
        unescape_entities(&self.name)
    }
}

#[derive(Deserialize)]
pub(crate) struct GalleryDto {
    #[serde(default)]
    pub images: Vec<GalleryImageDto>,
}

#[derive(Deserialize)]
pub(crate) struct GalleryImageDto {
    pub url: String,
}

pub(crate) fn unescape_entities(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        rest = &rest[index..];
        let Some(end) = rest.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        if let Some(decoded) = decode_entity(entity) {
            out.push_str(&decoded);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<String> {
    if let Some(hex) = entity
        .strip_prefix("#x")
        .or_else(|| entity.strip_prefix("#X"))
    {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(String::from);
    }
    if let Some(dec) = entity.strip_prefix('#') {
        return dec
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map(String::from);
    }
    let decoded = match entity {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "hellip" => "…",
        "ndash" => "–",
        "mdash" => "—",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        _ => return None,
    };
    Some(decoded.to_owned())
}
