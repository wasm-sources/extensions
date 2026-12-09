use serde::Deserialize;

#[derive(Deserialize)]
pub struct HeaderResponse {
    #[serde(rename = "contentInfos")]
    pub content_infos: Vec<ContentInfo>,
    #[serde(default)]
    pub dk: Option<String>,
}

#[derive(Deserialize)]
pub struct ContentInfo {
    pub name: String,
    #[serde(rename = "startSceneNo")]
    pub start_scene_no: i32,
    #[serde(rename = "endSceneNo")]
    pub end_scene_no: i32,
}

#[derive(Deserialize)]
pub struct ContentResponse {
    pub scenes: Vec<Scene>,
}

#[derive(Deserialize)]
pub struct Scene {
    #[serde(rename = "sceneNo")]
    pub scene_no: i32,
    pub images: Vec<SceneImage>,
}

#[derive(Deserialize)]
pub struct SceneImage {
    pub width: u32,
    pub height: u32,
    pub key: i64,
    #[serde(rename = "imgBase64")]
    pub img_base64: String,
}
