use url::Url;

pub(crate) const KNOWN_LOCALES: &[&str] = &["en", "ja", "zh", "zh-tw", "ko"];
const BASE_URL: &str = "https://www.pixiv.net";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    User(String),
    Series {
        series_id: String,
        author_user_id: Option<String>,
    },
    Illustration(String),
}

fn digits(raw: &str) -> bool {
    !raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit())
}

impl Target {
    fn from_search_prefix(prefix: &str, query: &str) -> Option<String> {
        let id = query.strip_prefix(prefix)?;
        digits(id).then(|| id.to_owned())
    }

    #[must_use]
    pub(crate) fn from_search_query(query: &str) -> Option<Self> {
        if let Some(id) = Self::from_search_prefix("user:", query) {
            return Some(Self::User(id));
        }
        if let Some(id) = Self::from_search_prefix("sid:", query) {
            return Some(Self::Series {
                series_id: id,
                author_user_id: None,
            });
        }
        Self::from_search_prefix("aid:", query).map(Self::Illustration)
    }

    #[must_use]
    pub(crate) fn from_uri(raw: &str) -> Option<Self> {
        let url = Url::parse(raw).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let host = url.host_str()?;
        if host.strip_prefix("www.").unwrap_or(host) != "pixiv.net" {
            return None;
        }
        let mut segments: Vec<String> = url
            .path_segments()?
            .map(str::to_owned)
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.is_empty() {
            return None;
        }
        if KNOWN_LOCALES.contains(&segments.first()?.as_str()) {
            segments.remove(0);
        }
        if segments.len() < 2 {
            return None;
        }
        match segments.first()?.as_str() {
            "artworks" => Some(Self::Illustration(segments.get(1)?.clone())),
            "users" => Some(Self::User(segments.get(1)?.clone())),
            "user" if segments.len() >= 4 && *segments.get(2)? == "series" => Some(Self::Series {
                series_id: segments.get(3)?.clone(),
                author_user_id: Some(segments.get(1)?.clone()),
            }),
            _ => None,
        }
    }

    #[must_use]
    pub(crate) fn to_url(&self) -> Option<String> {
        match self {
            Self::User(user_id) => Some(format!("{BASE_URL}/users/{user_id}")),
            Self::Illustration(illust_id) => Some(format!("{BASE_URL}/artworks/{illust_id}")),
            Self::Series {
                series_id,
                author_user_id,
            } => Some(format!(
                "{BASE_URL}/user/{}/series/{series_id}",
                author_user_id.as_deref()?
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_queries() {
        assert_eq!(
            Target::from_search_query("aid:123"),
            Some(Target::Illustration("123".to_owned()))
        );
        assert_eq!(
            Target::from_search_query("user:123"),
            Some(Target::User("123".to_owned()))
        );
        assert_eq!(
            Target::from_search_query("sid:123"),
            Some(Target::Series {
                series_id: "123".to_owned(),
                author_user_id: None
            })
        );
        assert_eq!(Target::from_search_query("aid:x"), None);
        assert_eq!(Target::from_search_query("love"), None);
    }

    #[test]
    fn parses_urls_with_and_without_locales() {
        assert_eq!(
            Target::from_uri("https://www.pixiv.net/artworks/152943843"),
            Some(Target::Illustration("152943843".to_owned()))
        );
        assert_eq!(
            Target::from_uri("https://www.pixiv.net/en/artworks/152943843?x=1"),
            Some(Target::Illustration("152943843".to_owned()))
        );
        assert_eq!(
            Target::from_uri("https://www.pixiv.net/user/21865959/series/342927"),
            Some(Target::Series {
                series_id: "342927".to_owned(),
                author_user_id: Some("21865959".to_owned())
            })
        );
        assert_eq!(
            Target::from_uri("https://www.pixiv.net/users/21865959"),
            Some(Target::User("21865959".to_owned()))
        );
        assert_eq!(Target::from_uri("https://example.com/artworks/1"), None);
        assert_eq!(Target::from_uri("https://www.pixiv.net/artworks"), None);
        assert_eq!(
            Target::from_uri("https://www.pixiv.net/user/1/series"),
            None
        );
    }
}
