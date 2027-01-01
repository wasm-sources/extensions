use ext_common::api::SManga;
use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
pub(crate) struct ApiTitlesResponse {
    pub data: Vec<ApiTitle>,
}

#[derive(Deserialize)]
pub(crate) struct ApiTitle {
    name: String,
    url: String,
    thumbnail: String,
}

impl ApiTitle {
    pub(crate) fn to_s_manga(&self) -> SManga {
        let path =
            Url::parse(&self.url).map_or_else(|_| self.url.clone(), |url| url.path().to_owned());
        SManga {
            url: path,
            title: Some(self.name.clone()),
            thumbnail_url: Some(self.thumbnail.clone()),
            ..SManga::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_titles_keep_only_the_path() {
        let title = ApiTitle {
            name: "Name".to_owned(),
            url: "https://kirapo.jp/ambre/titles/500nengo".to_owned(),
            thumbnail: "https://kirapo.jp/storage/images/title/2000447/thumb.avif".to_owned(),
        };
        let manga = title.to_s_manga();
        assert_eq!(manga.url, "/ambre/titles/500nengo");
        assert_eq!(manga.title.as_deref(), Some("Name"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://kirapo.jp/storage/images/title/2000447/thumb.avif")
        );
    }
}
