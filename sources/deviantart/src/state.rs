use std::collections::HashMap;

use ext_common::api::SourceError;
use scraper::Html;
use serde::Deserialize;
use serde_json::Value;

use crate::html::parse_selector;

pub(crate) fn unescape_json_string(literal: &str) -> Option<String> {
    let inner = literal.strip_prefix('"')?.strip_suffix('"')?;
    let mut chars = inner.chars();
    let mut out = String::with_capacity(inner.len());
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next()? {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            other => out.push(other),
        }
    }
    Some(out)
}

pub(crate) fn script_json(doc: &Html, regex: &regex::Regex) -> Option<Value> {
    let selector = parse_selector("script").ok()?;
    for script in doc.select(&selector) {
        let data: String = script.text().collect();
        let Some(caps) = regex.captures(&data) else {
            continue;
        };
        let inner = unescape_json_string(&caps.get(1)?.as_str().replace("\\'", "'"))?;
        return serde_json::from_str(&inner).ok();
    }
    None
}

#[derive(Deserialize)]
pub(crate) struct StateContent {
    #[serde(rename = "@@entities")]
    pub entities: StateEntities,
}

#[derive(Deserialize)]
pub(crate) struct StateEntities {
    #[serde(default)]
    pub user: HashMap<String, Value>,
    #[serde(default)]
    pub deviation: HashMap<String, Value>,
}

#[derive(Deserialize)]
pub(crate) struct DeviationState {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub is_video: bool,
    #[serde(default)]
    pub is_mature: bool,
    pub author: i64,
    pub media: DeviationMedia,
}

#[derive(Deserialize)]
pub(crate) struct Author {
    pub username: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviationMedia {
    base_uri: Option<String>,
    pretty_name: Option<String>,
    token: Option<Vec<String>>,
    types: Option<Vec<DeviationMediaType>>,
}

#[derive(Deserialize)]
pub(crate) struct DeviationMediaType {
    t: String,
    c: Option<String>,
    #[serde(default)]
    r: usize,
    #[serde(default)]
    h: i64,
    #[serde(default)]
    w: i64,
    b: Option<String>,
}

impl DeviationMedia {
    fn types(&self) -> &[DeviationMediaType] {
        self.types.as_deref().unwrap_or_default()
    }

    fn find(&self, kind: &str) -> Option<&DeviationMediaType> {
        self.types().iter().find(|media| media.t == kind)
    }

    fn biggest(&self) -> Option<&DeviationMediaType> {
        self.types().iter().fold(
            None,
            |best: Option<&DeviationMediaType>, media| match best {
                Some(current) if current.area() >= media.area() => Some(current),
                _ => Some(media),
            },
        )
    }

    fn smallest(&self) -> Option<&DeviationMediaType> {
        self.types()
            .iter()
            .filter(|media| media.w > 0 && media.h > 0)
            .fold(
                None,
                |best: Option<&DeviationMediaType>, media| match best {
                    Some(current) if current.area() <= media.area() => Some(current),
                    _ => Some(media),
                },
            )
    }

    fn full_view_or_biggest(&self) -> Option<&DeviationMediaType> {
        self.find("fullview").or_else(|| self.biggest())
    }

    fn cover_type(&self) -> Option<&DeviationMediaType> {
        self.find("400T")
            .or_else(|| self.find("preview"))
            .or_else(|| self.smallest())
    }

    fn path(&self, media: &DeviationMediaType) -> String {
        media.c.as_deref().unwrap_or_default().replace(
            "<prettyName>",
            self.pretty_name.as_deref().unwrap_or_default(),
        )
    }

    fn token_at(&self, index: usize) -> Option<&str> {
        self.token
            .as_ref()
            .and_then(|tokens| tokens.get(index))
            .map(String::as_str)
    }

    #[must_use]
    pub(crate) fn cover_url(&self) -> Option<String> {
        let uri = self.base_uri.as_deref()?;
        let Some(cover) = self.cover_type() else {
            return Some(uri.to_owned());
        };
        let Some(jwt) = self.token_at(cover.r) else {
            return Some(uri.to_owned());
        };
        Some(format!("{uri}{}?token={jwt}", self.path(cover)))
    }

    #[must_use]
    pub(crate) fn full_view_url(&self) -> Option<String> {
        let uri = self.base_uri.as_deref()?;
        let Some(full_view) = self.full_view_or_biggest() else {
            return Some(uri.to_owned());
        };
        let Some(jwt) = self.token_at(full_view.r) else {
            return Some(uri.to_owned());
        };
        Some(format!("{uri}{}?token={jwt}", self.path(full_view)))
    }

    #[must_use]
    pub(crate) fn original_url(&self) -> Option<String> {
        let Some(uri) = self.base_uri.as_deref() else {
            return self.full_view_url();
        };
        if self.token.as_ref().is_none_or(Vec::is_empty) {
            return Some(uri.to_owned());
        }
        let jwt = self
            .types()
            .iter()
            .find_map(|media| self.token_at(media.r).filter(|_| media.c.is_none()))?;
        Some(format!("{uri}?token={jwt}"))
    }

    #[must_use]
    pub(crate) fn video_url(&self) -> Option<String> {
        self.types()
            .iter()
            .filter(|media| media.t == "video" && media.b.is_some())
            .fold(
                None,
                |best: Option<&DeviationMediaType>, media| match best {
                    Some(current) if current.area() >= media.area() => Some(current),
                    _ => Some(media),
                },
            )
            .and_then(|media| media.b.clone())
    }
}

impl DeviationMediaType {
    fn area(&self) -> i64 {
        self.w * self.h
    }
}

#[derive(Deserialize)]
pub(crate) struct InitialState {
    #[serde(rename = "@@entities")]
    pub entities: InitialEntities,
}

#[derive(Deserialize)]
pub(crate) struct InitialEntities {
    #[serde(default, rename = "deviationExtended")]
    pub deviation_extended: HashMap<String, ExtendedDeviation>,
}

#[derive(Deserialize)]
pub(crate) struct ExtendedDeviation {
    #[serde(default, rename = "additionalMedia")]
    pub additional_media: Vec<AdditionalMedia>,
}

#[derive(Deserialize)]
pub(crate) struct AdditionalMedia {
    pub media: AdditionalMediaLink,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AdditionalMediaLink {
    base_uri: String,
    pretty_name: String,
    types: Vec<AdditionalMediaType>,
    #[serde(default)]
    token: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct AdditionalMediaType {
    t: String,
    c: Option<String>,
    #[serde(default)]
    r: usize,
}

impl AdditionalMediaLink {
    pub(crate) fn image_url(&self) -> Result<String, SourceError> {
        let fullview = self
            .types
            .iter()
            .find(|media| media.t == "fullview")
            .ok_or_else(|| SourceError::Other("no fullview media".to_owned()))?;
        let path = fullview
            .c
            .as_deref()
            .unwrap_or_default()
            .replace("<prettyName>", &self.pretty_name);
        let mut url = url::Url::parse(&format!("{}{path}", self.base_uri))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if let Some(token) = self.token.get(fullview.r) {
            url.query_pairs_mut().append_pair("token", token);
        }
        Ok(url.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    #[test]
    fn unescapes_the_way_the_original_does() {
        assert_eq!(unescape_json_string(r#""a\"b""#), Some("a\"b".to_owned()));
        assert_eq!(unescape_json_string(r#""a\'b""#), Some("a'b".to_owned()));
        assert_eq!(
            unescape_json_string(&r#""a\\'b""#.replace("\\'", "'")),
            Some("a'b".to_owned())
        );
        assert_eq!(
            unescape_json_string(r#""a\u002Fb""#),
            Some("a/b".to_owned())
        );
        assert_eq!(unescape_json_string("\"a\\q\""), Some("aq".to_owned()));
    }

    fn media(json: &str) -> DeviationMedia {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn builds_cover_and_original_urls_from_the_tokens() {
        let media = media(
            r#"{
                "baseUri": "https://img/x.png",
                "prettyName": "pretty",
                "token": ["first", "second"],
                "types": [
                    {"t": "400T", "c": "/v1/fill/<prettyName>-400t.png", "r": 0, "h": 400, "w": 711},
                    {"t": "fullview", "r": 1, "h": 1440, "w": 2560}
                ]
            }"#,
        );
        assert_eq!(
            media.cover_url().unwrap(),
            "https://img/x.png/v1/fill/pretty-400t.png?token=first"
        );
        assert_eq!(
            media.original_url().unwrap(),
            "https://img/x.png?token=second"
        );
        assert_eq!(media.video_url(), None);
    }

    #[test]
    fn falls_back_to_the_bare_uri_without_tokens() {
        let media = media(r#"{"baseUri": "https://img/x.png", "types": []}"#);
        assert_eq!(media.cover_url().unwrap(), "https://img/x.png");
        assert_eq!(media.original_url().unwrap(), "https://img/x.png");
    }

    #[test]
    fn reads_the_state_out_of_a_script() {
        let doc = Html::parse_document(
            r#"<html><body><script>window.__INITIAL_STATE__ = JSON.parse("{\"a\":\"b\"}");</script></body></html>"#,
        );
        let regex = regex::Regex::new(r#"window\.__INITIAL_STATE__ = JSON\.parse\(("\{.+?\}")\);"#)
            .unwrap();
        let value = script_json(&doc, &regex).unwrap();
        assert_eq!(*value.get("a").unwrap(), "b");
    }
}
