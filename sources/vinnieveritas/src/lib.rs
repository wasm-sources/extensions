#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://ccc.vinnieveritas.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct VinnieVeritas {
    info: SourceInfo,
    net: Net,
}
fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}
impl VinnieVeritas {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            info: SourceInfo {
                id: if lang == "en" {
                    9_005_452_006_043_030_878
                } else {
                    2_264_075_849_201_286_666
                },
                name: "Vinnie Veritas - CCC".into(),
                lang: lang.into(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Vinnie Veritas - CCC ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    fn manga(&self) -> SManga {
        let en = self.info.lang == "en";
        SManga {
            url: "/archiveIndex.php".into(),
            title: Some(
                if en {
                    "CCC: The city of opportunities"
                } else {
                    "CCC: La ciudad de las oportunidades"
                }
                .into(),
            ),
            artist: Some("Vinnie Veritas".into()),
            author: Some("Vinnie Veritas".into()),
            status: 1,
            description: Some(if en { DESCRIPTION_EN } else { DESCRIPTION_ES }.into()),
            thumbnail_url: Some(format!(
                "{BASE}/comics/CCCr000{}.jpg",
                if en { "E" } else { "" }
            )),
            genre: Some("webcomic".into()),
            ..SManga::default()
        }
    }
    async fn doc(&self, path: &str) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE}{path}")))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }
}

const DESCRIPTION_EN: &str = "Almost 7 years ago I started working on a project where I would put everything I had drawn, characters, concepts and nonsense that came up while I was growing up .. it was so much I chose a city to put it all in. Like all people who draw, I abandoned many comics and concepts that I thought, sucked.. but I promised myself when I was around 19 years old that I would not abandon this one; because my ability to draw was less than today's, the first two volumes of CCC: The city of the opportunities are… umm, ugly. When I was around 21-22 years old I began to animate in flash, so I decided to animate the world embodied in the comic and continue with the comic this time drawn in flash, therefore Volume 3 has color.\n\nIn this period I had a lot of animation and illustration work would not let me continue the story of CCC: The city of opportunities, the hiatus lasted about 5 years, while I still did animations I did not carried on with the story in the comic .. Now new comics every Thursday.\n\nCCC is the name of the second largest city there is, is not an acronym or an abbreviation for something, CCC: The city of opportunies tells the story of Lucio Vasalle and his misadventures as a newcomer to CCC, comics, drawings and animations are related, they all have bits of story about the characters and their past, you are welcome to explore all this and draw your own conclusions, if you look closely you may find something that someone hasn't noticed yet (:\t\t\t";
const DESCRIPTION_ES: &str = "Hace casi 7 años empecé un proyecto donde iba a meter todas las cosas que había dibujado: personajes, conceptos y tonterias que se me habían ocurrido mientras crecía.. era tanto que pensé que en lo único donde cabría era en una ciudad. Como todos los que dibujamos, abandoné muchos comics y conceptos que no me convencieron al final.. pero me prometí a mi mismo a los 19 años que este comic no lo iba a abandonar; ya que mi habilidad para dibujar era menor a la de hoy en día los primeros dos volumenes de CCC: La ciudad de las oportunidades se ven tan… umm, culeros. Cuando tenía alrededor de 21-22 años comencé a animar en flash y me gustó, decidí animar el mundo que plasmaba en el comic y continuar con la historia dibujada en flash, por eso en el volumen 3 tiene color.\n\nEn este lapso de tiempo tuve mucho trabajo de animación e ilustración que no me dejó continuar con la historieta de CCC: La ciudad de las oportunidades, el hiatus duró mas o menos 5 años, al mismo tiempo animaba pero ya no continuaba con la historia del comic.. Ahora ya la actualizo cada jueves.\n\nCCC es el nombre de la segunda ciudad mas grande que hay, no son siglas ni la abreviación de algo, CCC: La ciudad de las oportunidades narra la historia de Lucio Vasalle y sus desventuras en CCC como recién llegado, el comic, los dibujos sueltos y las animaciones están relacionados, todos cuentan pequeños pedazos de  los personajes y de sus pasados, eres bienvenido a explorar todo esto y sacar tus propias conclusiones, si te fijas bien puede que encuentres algo que alguien no haya notado (:\t\t\t";

#[async_trait]
impl Source for VinnieVeritas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![])
    }
    async fn popular(&self, _: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![self.manga()],
            has_next_page: false,
        })
    }
    async fn latest(&self, _: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }
    async fn search(&self, _: i32, _: &str, _: &[FilterChange]) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![],
            has_next_page: false,
        })
    }
    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let chapters = if fetch_chapters {
            let (doc, _) = self.doc(&manga.url).await?;
            doc.select(&css(".cccLeftInd .cccArchiveEntry[onclick]")?)
                .map(|el| {
                    let name = el
                        .attr("onclick")
                        .unwrap_or_default()
                        .split("changeToComic(\"")
                        .nth(1)
                        .and_then(|s| s.split('"').next())
                        .unwrap_or_default();
                    SChapter {
                        url: format!("/{name}.php"),
                        name: el
                            .text()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" "),
                        chapter_number: -1.,
                        ..SChapter::default()
                    }
                })
                .collect()
        } else {
            chapters
        };
        let mut manga = if fetch_details { self.manga() } else { manga };
        if fetch_details {
            manga.initialized = true;
        }
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.doc(&chapter.url).await?;
        let selector = css(&format!("img.cccComic.crazylan-{}", self.info.lang))?;
        Ok((0..)
            .zip(doc.select(&selector))
            .map(|(index, el)| Page {
                index,
                url: String::new(),
                image_url: Some(
                    el.attr("src")
                        .and_then(|s| base.join(s).ok())
                        .map_or_default(Into::into),
                ),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}
