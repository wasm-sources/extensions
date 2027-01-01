use std::fmt;
use std::marker::PhantomData;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComicsResponse {
    pub page_props: PageProps,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageProps {
    pub comic_archive_data: OrderedMap<OrderedMap<Vec<ComicDto>>>,
}

#[derive(Deserialize)]
pub(crate) struct ComicDto {
    pub slug: String,
    pub file: Option<String>,
    #[serde(rename = "file_static")]
    pub file_static: Option<String>,
    #[serde(rename = "publish_at")]
    pub publish_at: String,
    #[serde(rename = "author_name")]
    pub author_name: Option<String>,
}

impl ComicDto {
    pub(crate) fn image_url(&self) -> String {
        if let Some(url) = &self.file_static {
            return url.clone();
        }
        match &self.file {
            Some(file) if file.starts_with("http") => file.clone(),
            Some(file) => format!("https://files.explosm.net/comics/{file}"),
            None => "https://files.explosm.net/comics/null".to_owned(),
        }
    }
}

#[derive(Default)]
pub(crate) struct OrderedMap<T>(Vec<(String, T)>);

impl<T> OrderedMap<T> {
    pub(crate) fn iter(&self) -> std::slice::Iter<'_, (String, T)> {
        self.0.iter()
    }

    pub(crate) fn get(&self, key: &str) -> Option<&T> {
        self.0
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for OrderedMap<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for MapVisitor<T> {
            type Value = OrderedMap<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, T>()? {
                    entries.push((key, value));
                }
                Ok(OrderedMap(entries))
            }
        }

        deserializer.deserialize_map(MapVisitor(PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_map_keeps_the_document_order() {
        let response: ComicsResponse = serde_json::from_str(
            r#"{"pageProps":{"comicArchiveData":{"2026":{"10":[{"slug":"a","file":null,"file_static":"https://x/a.png","publish_at":"2026-12-04 00:12:16","author_name":"Rob"}],"2":[]},"2005":{}}}}"#,
        )
        .unwrap();
        let years: Vec<&str> = response
            .page_props
            .comic_archive_data
            .iter()
            .map(|(year, _)| year.as_str())
            .collect();
        assert_eq!(years, ["2026", "2005"]);
        let months: Vec<&str> = response
            .page_props
            .comic_archive_data
            .0
            .first()
            .unwrap()
            .1
            .iter()
            .map(|(month, _)| month.as_str())
            .collect();
        assert_eq!(months, ["10", "2"]);
    }

    #[test]
    fn image_url_prefers_the_static_file_then_absolute_files() {
        let comic = ComicDto {
            slug: "a".to_owned(),
            file: Some("b.png".to_owned()),
            file_static: Some("https://static.explosm.net/a.png".to_owned()),
            publish_at: String::new(),
            author_name: None,
        };
        assert_eq!(comic.image_url(), "https://static.explosm.net/a.png");
        let comic = ComicDto {
            slug: "a".to_owned(),
            file: Some("https://files.explosm.net/b.png".to_owned()),
            file_static: None,
            publish_at: String::new(),
            author_name: None,
        };
        assert_eq!(comic.image_url(), "https://files.explosm.net/b.png");
        let comic = ComicDto {
            slug: "a".to_owned(),
            file: Some("c.png".to_owned()),
            file_static: None,
            publish_at: String::new(),
            author_name: None,
        };
        assert_eq!(comic.image_url(), "https://files.explosm.net/comics/c.png");
    }
}
