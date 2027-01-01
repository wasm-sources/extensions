use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct HeaderResponse {
    #[serde(rename = "contentInfos")]
    pub content_infos: Vec<ContentInfo>,
    #[serde(default)]
    pub dk: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ContentInfo {
    pub name: String,
    #[serde(rename = "startSceneNo")]
    pub start_scene_no: i32,
    #[serde(rename = "endSceneNo")]
    pub end_scene_no: i32,
}

#[derive(Deserialize)]
pub(crate) struct ContentResponse {
    pub scenes: Vec<Scene>,
}

#[derive(Deserialize)]
pub(crate) struct Scene {
    #[serde(rename = "sceneNo")]
    pub scene_no: i32,
    pub images: Vec<SceneImage>,
}

#[derive(Deserialize)]
pub(crate) struct SceneImage {
    pub width: u32,
    pub height: u32,
    pub key: i64,
    #[serde(rename = "imgBase64")]
    pub img_base64: String,
}
