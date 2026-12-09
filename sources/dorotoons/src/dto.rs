use serde::Deserialize;

#[derive(Deserialize)]
pub struct ReaderDto {
    pub pages: Vec<ReaderPageDto>,
}

#[derive(Deserialize)]
pub struct ReaderPageDto {
    pub full: String,
    pub lite: String,
}
