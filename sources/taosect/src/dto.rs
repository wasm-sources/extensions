use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct TaoSectProjectDto {
    #[serde(default)]
    pub content: Option<TaoSectContentDto>,
    #[serde(default)]
    pub informacoes: Option<TaoSectProjectInfoDto>,
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub title: Option<TaoSectContentDto>,
    #[serde(default)]
    pub thumbnail: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct TaoSectContentDto {
    #[serde(default)]
    pub rendered: String,
}

#[derive(Deserialize)]
pub(crate) struct TaoSectProjectInfoDto {
    #[serde(rename = "arte", default)]
    pub art: String,
    #[serde(rename = "generos", default)]
    pub genres: Vec<TaoSectTagDto>,
    #[serde(rename = "titulo_pais_origem", default)]
    pub original_title: String,
    #[serde(rename = "roteiro", default)]
    pub script: String,
    #[serde(rename = "serializacao", default)]
    pub serialization: String,
    #[serde(rename = "status_scan", default)]
    pub status: Option<TaoSectTagDto>,
}

#[derive(Deserialize)]
pub(crate) struct TaoSectTagDto {
    #[serde(rename = "nome", default)]
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct TaoSectChapterDto {
    #[serde(rename = "data_insercao", default)]
    pub date: String,
    #[serde(rename = "id_capitulo", default)]
    pub id: String,
    #[serde(rename = "nome_capitulo", default)]
    pub name: String,
    #[serde(rename = "paginas", default)]
    pub pages: Vec<String>,
    #[serde(rename = "post_id", default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub slug: String,
}
