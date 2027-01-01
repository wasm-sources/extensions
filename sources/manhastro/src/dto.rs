use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ApiResponse<T> {
    pub data: T,
    #[serde(default)]
    meta: Option<Meta>,
}

impl<T> ApiResponse<T> {
    #[must_use]
    pub(crate) fn has_more(&self) -> bool {
        self.meta.as_ref().is_some_and(|meta| meta.has_more)
    }
}

#[derive(Deserialize)]
struct Meta {
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
pub(crate) struct Manga {
    #[serde(rename = "manga_id")]
    id: i32,
    #[serde(default)]
    titulo: String,
    #[serde(default)]
    titulo_brasil: Option<String>,
    #[serde(default)]
    descricao: Option<String>,
    #[serde(default)]
    descricao_brasil: Option<String>,
    #[serde(default)]
    imagem: Option<String>,
    #[serde(default)]
    generos: Vec<String>,
    #[serde(default)]
    status: Option<String>,
}

impl Manga {
    #[must_use]
    pub(crate) fn manga_id(&self) -> i32 {
        self.id
    }

    #[must_use]
    pub(crate) fn title(&self, english: bool) -> String {
        if english {
            let english = self.titulo.trim();
            if !english.is_empty() {
                return self.titulo.clone();
            }
        }
        self.display_title()
    }

    fn display_title(&self) -> String {
        match filled(self.titulo_brasil.as_deref()) {
            Some(title) => title.to_owned(),
            None => self.titulo.clone(),
        }
    }

    #[must_use]
    pub(crate) fn description(&self) -> Option<String> {
        match filled(self.descricao_brasil.as_deref()) {
            Some(text) => Some(text.to_owned()),
            None => self.descricao.clone(),
        }
    }

    #[must_use]
    pub(crate) fn thumbnail(&self) -> Option<String> {
        self.imagem.as_deref().map(|image| {
            if image.starts_with("http") {
                image.to_owned()
            } else {
                format!("https://{image}")
            }
        })
    }

    #[must_use]
    pub(crate) fn genres(&self) -> String {
        self.generos.join(", ")
    }

    #[must_use]
    pub(crate) fn status_code(&self) -> i32 {
        match self.status.as_deref() {
            Some("on-going") => 1,
            Some("end") => 2,
            _ => 0,
        }
    }
}

fn filled(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.trim().is_empty())
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    #[serde(rename = "capitulo_id")]
    id: i32,
    #[serde(rename = "capitulo_nome")]
    name: String,
    #[serde(rename = "capitulo_data")]
    date: String,
}

impl Chapter {
    #[must_use]
    pub(crate) fn id(&self) -> i32 {
        self.id
    }

    #[must_use]
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub(crate) fn date(&self) -> &str {
        &self.date
    }
}

#[derive(Deserialize)]
pub(crate) struct PagesResponse {
    pub data: PageData,
}

#[derive(Deserialize)]
pub(crate) struct PageData {
    #[serde(default)]
    pub chapter: Option<ChapterData>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterData {
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    pub hash: String,
    pub data: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manga(json: &str) -> Manga {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn display_fields_prefer_the_brazilian_text_when_not_blank() {
        let dto = manga(
            r#"{"manga_id":1,"titulo":"English","titulo_brasil":"Português","descricao":"en","descricao_brasil":"pt"}"#,
        );
        assert_eq!(dto.display_title(), "Português");
        assert_eq!(dto.description().as_deref(), Some("pt"));
        assert_eq!(dto.title(true), "English");
        let blank =
            manga(r#"{"manga_id":1,"titulo":"English","titulo_brasil":" ","descricao":"en"}"#);
        assert_eq!(blank.display_title(), "English");
        assert_eq!(blank.title(false), "English");
    }

    #[test]
    fn thumbnails_get_the_scheme_when_missing() {
        let bare = manga(r#"{"manga_id":1,"imagem":"cdn.example/a.jpg"}"#);
        assert_eq!(
            bare.thumbnail().as_deref(),
            Some("https://cdn.example/a.jpg")
        );
        let full = manga(r#"{"manga_id":1,"imagem":"http://cdn.example/a.jpg"}"#);
        assert_eq!(
            full.thumbnail().as_deref(),
            Some("http://cdn.example/a.jpg")
        );
        let none = manga(r#"{"manga_id":1}"#);
        assert_eq!(none.thumbnail(), None);
    }

    #[test]
    fn status_maps_the_two_known_values() {
        assert_eq!(
            manga(r#"{"manga_id":1,"status":"on-going"}"#).status_code(),
            1
        );
        assert_eq!(manga(r#"{"manga_id":1,"status":"end"}"#).status_code(), 2);
        assert_eq!(
            manga(r#"{"manga_id":1,"status":"hiatus"}"#).status_code(),
            0
        );
        assert_eq!(manga(r#"{"manga_id":1}"#).status_code(), 0);
    }

    #[test]
    fn genres_join_with_a_comma_and_stay_empty() {
        let dto = manga(r#"{"manga_id":1,"generos":["Ação","Drama"]}"#);
        assert_eq!(dto.genres(), "Ação, Drama");
        assert_eq!(manga(r#"{"manga_id":1}"#).genres(), "");
    }

    #[test]
    fn meta_reports_has_more_only_when_present_and_true() {
        let yes: ApiResponse<Vec<Manga>> =
            serde_json::from_str(r#"{"data":[],"meta":{"has_more":true}}"#).unwrap();
        assert!(yes.has_more());
        let no: ApiResponse<Vec<Manga>> =
            serde_json::from_str(r#"{"data":[],"meta":{"has_more":false}}"#).unwrap();
        assert!(!no.has_more());
        let absent: ApiResponse<Vec<Manga>> = serde_json::from_str(r#"{"data":[]}"#).unwrap();
        assert!(!absent.has_more());
        assert_eq!(absent.data.len(), 0);
    }
}
