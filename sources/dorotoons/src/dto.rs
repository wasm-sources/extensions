use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    pub pages: Vec<ReaderPageDto>,
}

#[derive(Deserialize)]
pub(crate) struct ReaderPageDto {
    pub full: String,
    pub lite: String,
}
