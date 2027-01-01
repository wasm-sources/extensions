#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://api.hana-book.fr/api-ebook/v14";
const IMG_COVER_URL: &str = "https://www.boys-loves.fr/yaoi/images/visuels/manga/mobile_600";
const BL_IMG_URL: &str = "https://www.boys-loves.fr/api-ebook/bl-img";
const BASE_URL: &str = "https://www.hana-book.fr";
const SOURCE_ID: i64 = 4_125_236_041_054_867_131;
const PREF_EMAIL: &str = "hb_email";
const PREF_PASSWORD: &str = "hb_password";

static VOLUME_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\s*[-–]\s*Tome\s+0*[0-9]+.*$").ok());
static VOLUME_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)Tome\s+0*([0-9]+)").ok());
static BREAK_TAG: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"<br\s*/?>").ok());
static PARAGRAPH_END: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"</p>").ok());
static LIST_ITEM: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"<li>").ok());
static LIST_END: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"</li>").ok());
static ANY_TAG: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"<[^>]+>").ok());
static MANY_NEWLINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());
static IDENTITY_KEY: LazyLock<String> = LazyLock::new(|| {
    let mut raw = String::new();
    for row in 1..=10 {
        for column in 1..=10 {
            if !raw.is_empty() {
                raw.push('|');
            }
            let _formatted = write!(raw, "{row};{column}");
        }
    }
    STANDARD.encode(raw)
});

#[derive(Default)]
struct Prefs {
    email: String,
    password: String,
}

pub struct Hanabook {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
}

#[derive(Deserialize)]
struct CatalogueResponse {
    #[serde(default = "one")]
    page: i32,
    #[serde(default = "one", rename = "nb_pages")]
    nb_pages: i32,
    #[serde(default)]
    licences: Vec<Licence>,
}

fn one() -> i32 {
    1
}

#[derive(Deserialize)]
struct Licence {
    #[serde(rename = "id_serie")]
    id_serie: i32,
    #[serde(rename = "titre_serie")]
    titre_serie: String,
    seo: String,
    #[serde(default, rename = "cover_ref")]
    cover_ref: Option<i32>,
    #[serde(default)]
    genres: Vec<Named>,
}

#[derive(Deserialize)]
struct Named {
    nom: String,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    ebooks: Vec<SearchEbook>,
}

#[derive(Deserialize)]
struct SearchEbook {
    #[serde(rename = "ref")]
    reference: i32,
    titre: String,
    #[serde(rename = "id_serie")]
    id_serie: i32,
    #[serde(rename = "titre_serie")]
    titre_serie: String,
    seo: String,
    #[serde(default)]
    auteur: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default, rename = "nb_pages")]
    nb_pages: i32,
    #[serde(default, rename = "num_volume")]
    num_volume: Option<i32>,
}

#[derive(Deserialize)]
struct DossierResponse {
    #[serde(default)]
    dossier: Option<Dossier>,
}

#[derive(Deserialize)]
struct Dossier {
    #[serde(default, rename = "category_label")]
    category_label: Option<String>,
    #[serde(default)]
    cover: Option<DossierCover>,
    #[serde(default)]
    characters: Vec<Character>,
    #[serde(default, rename = "dossier")]
    content: Option<DossierContent>,
}

#[derive(Deserialize)]
struct DossierCover {
    #[serde(default)]
    jpg: Option<String>,
    #[serde(default)]
    webp: Option<String>,
}

#[derive(Deserialize)]
struct Character {
    name: String,
    #[serde(default)]
    role: Option<String>,
}

#[derive(Deserialize)]
struct DossierContent {
    #[serde(default)]
    auteurs: Option<String>,
    #[serde(default)]
    publication: Option<String>,
    #[serde(default)]
    reception: Option<String>,
    #[serde(default)]
    adaptations: Option<String>,
}

#[derive(Deserialize)]
struct ProduitResponse {
    #[serde(default)]
    ebook: Option<Ebook>,
}

#[derive(Deserialize)]
struct Ebook {
    #[serde(rename = "ref")]
    reference: i32,
    titre: String,
    #[serde(default, rename = "id_serie")]
    id_serie: i32,
    #[serde(default, rename = "titre_serie")]
    titre_serie: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    auteur: Option<String>,
    #[serde(default, rename = "num_volume")]
    num_volume: Option<i32>,
    #[serde(default, rename = "nb_volume_total")]
    nb_volume_total: Option<i32>,
    #[serde(default, rename = "nb_pages")]
    nb_pages: i32,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default, rename = "type_public")]
    type_public: Option<String>,
    #[serde(default)]
    collection: Option<String>,
    #[serde(default, rename = "editeur_vo")]
    editeur_vo: Option<String>,
    #[serde(default, rename = "date_parution_ebook")]
    parution: Option<String>,
    #[serde(default, rename = "nb_produits_serie")]
    nb_produits_serie: i32,
}

#[derive(Deserialize)]
struct LatestResponse {
    #[serde(default)]
    ebooks: Option<LatestEbooks>,
}

#[derive(Deserialize)]
struct LatestEbooks {
    #[serde(default)]
    ebooks: Vec<LatestEbook>,
}

#[derive(Deserialize)]
struct LatestEbook {
    #[serde(rename = "ref")]
    reference: String,
    titre: String,
    #[serde(default)]
    auteur: Option<String>,
    seo: String,
    #[serde(default)]
    genres: Vec<String>,
}

#[derive(Deserialize)]
struct ImagesResponse {
    #[serde(default)]
    images: Vec<ImageEntry>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct ImageEntry {
    #[serde(default)]
    param: String,
}

impl Hanabook {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hana Book".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Hana Book ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn request(url: &str) -> Request {
        Request::get(url)
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Authorization", "Bearer null")
    }

    async fn fetch_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Self::request(url)).await?.success()?;
        serde_json::from_str(&strip_xssi(&response.text()))
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn produits_info(&self, id: i32) -> Result<MangasPage, SourceError> {
        let data: LatestResponse = self
            .fetch_json(&format!(
                "{API_URL}/produits/info/?id={id}&option=0&filterAbo=false&filterPasDejaLu=false"
            ))
            .await?;
        let mut seen = std::collections::HashSet::new();
        let mangas = data
            .ebooks
            .map_or_else(Vec::new, |ebooks| ebooks.ebooks)
            .into_iter()
            .filter_map(|ebook| {
                let reference = ebook.reference.parse::<i32>().ok()?;
                let base = strip_volume_suffix(&ebook.titre);
                if !seen.insert(base.clone()) {
                    return None;
                }
                Some(SManga {
                    url: manga_url(0, &ebook.seo, reference),
                    title: Some(base),
                    thumbnail_url: cover_url(Some(reference)),
                    author: ebook.auteur,
                    genre: join(&ebook.genres),
                    ..empty_manga()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search_key(&self, key: &str) -> Result<SearchResponse, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/search/"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("key", key)
            .append_pair("filterAbo", "false");
        self.fetch_json(url.as_str()).await
    }

    async fn catalogue(
        &self,
        page: i32,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut state = CatalogueState::default();
        for change in filters {
            state.apply(change);
        }
        let data: CatalogueResponse = self.fetch_json(&catalogue_url(page, &state)).await?;
        let mangas = data
            .licences
            .into_iter()
            .filter_map(|licence| {
                let reference = licence.cover_ref?;
                Some(SManga {
                    url: manga_url(licence.id_serie, &licence.seo, reference),
                    title: Some(licence.titre_serie),
                    thumbnail_url: cover_url(Some(reference)),
                    genre: join(
                        &licence
                            .genres
                            .iter()
                            .map(|genre| genre.nom.clone())
                            .collect::<Vec<_>>(),
                    ),
                    ..empty_manga()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: data.page < data.nb_pages,
        })
    }

    async fn fetch_dossier(&self, id_serie: i32) -> Option<Dossier> {
        let data: DossierResponse = self
            .fetch_json(&format!("{API_URL}/licence-dossier/?id_licence={id_serie}"))
            .await
            .ok()?;
        data.dossier
    }

    fn build_details(manga: &SManga, ebook: &Ebook, dossier: Option<&Dossier>) -> SManga {
        let mut details = manga.clone();
        details.title = Some(if ebook.titre_serie.is_empty() {
            strip_volume_suffix(&ebook.titre)
        } else {
            ebook.titre_serie.clone()
        });
        details.thumbnail_url = dossier
            .and_then(|dossier| dossier.cover.as_ref())
            .and_then(|cover| cover.jpg.clone().or_else(|| cover.webp.clone()))
            .or_else(|| cover_url(Some(ebook.reference)));
        details.author.clone_from(&ebook.auteur);
        details.description = Some(build_description(ebook, dossier));
        let mut genres: Vec<String> = dossier
            .and_then(|dossier| dossier.category_label.clone())
            .into_iter()
            .collect();
        genres.extend(ebook.genres.iter().cloned());
        details.genre = Some(distinct(genres).join(", "));
        details.status = 0;
        details
    }

    async fn chapter_list(&self, ebook: &Ebook) -> Result<Vec<SChapter>, SourceError> {
        if ebook.nb_produits_serie <= 1 {
            return Ok(vec![build_chapter(
                ebook.reference,
                &ebook.titre,
                ebook.num_volume.unwrap_or(1),
                ebook.nb_pages,
            )]);
        }
        let data = self.search_key(&ebook.titre_serie).await?;
        let mut volumes: Vec<SearchEbook> = data
            .ebooks
            .into_iter()
            .filter(|volume| volume.id_serie == ebook.id_serie)
            .collect();
        volumes.sort_by(|left, right| {
            let left = left
                .num_volume
                .or_else(|| extract_volume_num(&left.titre))
                .unwrap_or(left.reference);
            let right = right
                .num_volume
                .or_else(|| extract_volume_num(&right.titre))
                .unwrap_or(right.reference);
            right.cmp(&left)
        });
        Ok(volumes
            .into_iter()
            .map(|volume| {
                let number = volume
                    .num_volume
                    .or_else(|| extract_volume_num(&volume.titre))
                    .unwrap_or(1);
                build_chapter(volume.reference, &volume.titre, number, volume.nb_pages)
            })
            .collect())
    }

    fn manga_url(manga: &SManga) -> String {
        let parts: Vec<&str> = manga.url.trim_matches('/').split('/').collect();
        let (Some(seo), Some(reference)) = (parts.get(1), parts.last()) else {
            return BASE_URL.to_owned();
        };
        format!(
            "{BASE_URL}/ebook/{}/{}",
            seo.trim_end_matches('-'),
            reference
        )
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let reference = chapter
            .url
            .trim_matches('/')
            .split_once('/')
            .map_or(chapter.url.as_str(), |(_, rest)| rest)
            .split('?')
            .next()
            .unwrap_or_default();
        format!("{BASE_URL}/hana-book/lecteur/{reference}")
    }
}

fn empty_manga() -> SManga {
    SManga {
        url: String::new(),
        title: None,
        thumbnail_url: None,
        author: None,
        artist: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn join(items: &[String]) -> Option<String> {
    if items.is_empty() {
        None
    } else {
        Some(items.join(", "))
    }
}

fn distinct(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect()
}

fn cover_url(reference: Option<i32>) -> Option<String> {
    reference.map(|reference| format!("{IMG_COVER_URL}/{reference}.jpg"))
}

fn manga_url(id_serie: i32, seo: &str, reference: i32) -> String {
    format!("/manga/{seo}/{id_serie}/{reference}")
}

fn ref_from_url(url: &str) -> Result<i32, SourceError> {
    let last = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    last.parse::<i32>().map_err(|_error| {
        SourceError::Other(format!(
            "java.lang.NumberFormatException: For input string: \"{last}\""
        ))
    })
}

fn strip_volume_suffix(titre: &str) -> String {
    VOLUME_SUFFIX
        .as_ref()
        .map_or_else(
            || titre.to_owned(),
            |regex| regex.replace_all(titre, "").into_owned(),
        )
        .trim()
        .to_owned()
}

fn extract_volume_num(titre: &str) -> Option<i32> {
    VOLUME_NUMBER
        .as_ref()
        .and_then(|regex| regex.captures(titre))
        .and_then(|captures| captures.get(1))
        .and_then(|found| found.as_str().parse::<i32>().ok())
}

fn build_chapter(reference: i32, titre: &str, number: i32, nb_pages: i32) -> SChapter {
    SChapter {
        url: format!("/lecteur/{reference}?n={nb_pages}"),
        name: titre.to_owned(),
        chapter_number: f32::from(i16::try_from(number).unwrap_or(i16::MAX)),
        scanlator: None,
        date_upload: 0,
        memo: Map::new(),
        ..Default::default()
    }
}

fn strip_html(html: &str) -> String {
    let mut text = html.to_owned();
    for (regex, replacement) in [
        (&BREAK_TAG, "\n"),
        (&PARAGRAPH_END, "\n\n"),
        (&LIST_ITEM, "• "),
        (&LIST_END, "\n"),
        (&ANY_TAG, ""),
    ] {
        if let Some(regex) = regex.as_ref() {
            text = regex.replace_all(&text, replacement).into_owned();
        }
    }
    text = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    if let Some(regex) = MANY_NEWLINES.as_ref() {
        text = regex.replace_all(&text, "\n\n").into_owned();
    }
    text.trim().to_owned()
}

fn build_description(ebook: &Ebook, dossier: Option<&Dossier>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(description) = ebook.description.as_deref().filter(|text| !text.is_empty()) {
        parts.push(strip_html(description));
    }
    if let Some(number) = ebook.num_volume
        && ebook.nb_volume_total.unwrap_or(0) > 0
    {
        parts.push(format!(
            "Tome {number}/{}",
            ebook.nb_volume_total.unwrap_or(0)
        ));
    }
    let facts: Vec<String> = [
        ebook
            .collection
            .as_ref()
            .map(|value| format!("Collection: {value}")),
        ebook
            .editeur_vo
            .as_ref()
            .map(|value| format!("Éditeur VO: {value}")),
        ebook
            .parution
            .as_ref()
            .map(|value| format!("Parution: {value}")),
        ebook
            .type_public
            .as_ref()
            .map(|value| format!("Public: {value}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !facts.is_empty() {
        parts.push(facts.join("\n"));
    }
    if let Some(content) = dossier.and_then(|dossier| dossier.content.as_ref()) {
        if let Some(publication) = content.publication.as_deref() {
            parts.push(strip_html(publication));
        }
        if let Some(auteurs) = content.auteurs.as_deref() {
            parts.push(format!("Auteur(s):\n{}", strip_html(auteurs)));
        }
        if let Some(adaptations) = content.adaptations.as_deref() {
            parts.push(format!("Adaptations:\n{}", strip_html(adaptations)));
        }
        if let Some(reception) = content.reception.as_deref() {
            parts.push(format!("Réception:\n{}", strip_html(reception)));
        }
    }
    if let Some(characters) = dossier.map(|dossier| &dossier.characters)
        && !characters.is_empty()
    {
        parts.push(format!(
            "Personnages: {}",
            characters
                .iter()
                .map(|character| match &character.role {
                    Some(role) => format!("{} ({role})", character.name),
                    None => character.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    parts.join("\n\n")
}

fn strip_xssi(raw: &str) -> String {
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix(")]}'") {
        rest.split_once('\n')
            .map_or_else(|| rest.to_owned(), |(_, tail)| tail.to_owned())
    } else {
        trimmed.to_owned()
    }
}

#[derive(Default)]
struct CatalogueState {
    filter_abo: bool,
    genres: Vec<i32>,
    collections: Vec<i32>,
    ages: Vec<i32>,
    types: Vec<i32>,
}

impl CatalogueState {
    fn apply(&mut self, change: &FilterChange) {
        let Ok(position) = usize::try_from(change.position) else {
            return;
        };
        if position == 0 {
            if let Some(state) = change.check_box_state {
                self.filter_abo = state;
            }
            return;
        }
        if !(1..=4).contains(&position) {
            return;
        }
        let Some(child) = change.group_change.as_deref() else {
            return;
        };
        if child.check_box_state != Some(true) {
            return;
        }
        let id = child.position;
        let target = match position {
            1 => &mut self.genres,
            2 => &mut self.collections,
            3 => &mut self.ages,
            _ => &mut self.types,
        };
        target.push(id);
    }
}

fn catalogue_url(page: i32, state: &CatalogueState) -> String {
    let mut url = format!(
        "{API_URL}/catalogue/?page={page}&limit=20&filterAbo={}",
        if state.filter_abo { "true" } else { "false" }
    );
    for (name, values) in [
        ("genres", &state.genres),
        ("collections", &state.collections),
        ("ages", &state.ages),
        ("types", &state.types),
    ] {
        if !values.is_empty() {
            url.push('&');
            url.push_str(name);
            url.push('=');
            url.push_str(
                &values
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
    }
    url
}

#[async_trait]
impl Source for Hanabook {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::CheckBox {
                name: "Abonnement uniquement".to_owned(),
                default: false,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self
            .prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
        Ok(vec![
            Preference::EditTextPreference {
                key: Some(PREF_EMAIL.to_owned()),
                title: Some("Email".to_owned()),
                summary: Some(
                    "Email du compte Hana Book (pour accès aux pages premium)".to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.email.clone()),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PREF_PASSWORD.to_owned()),
                title: Some("Mot de passe".to_owned()),
                summary: Some("Mot de passe du compte".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.password.clone()),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        {
            let mut prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            if let PrefValue::Text(text) = value {
                match position {
                    0 => prefs.email = text,
                    1 => prefs.password = text,
                    _ => {}
                }
            }
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.produits_info(7).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.produits_info(6).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.catalogue(page, filters).await;
        }
        let data = self.search_key(query).await?;
        let mut seen = std::collections::HashSet::new();
        let mangas = data
            .ebooks
            .into_iter()
            .filter(|ebook| seen.insert(ebook.id_serie))
            .map(|ebook| SManga {
                url: manga_url(ebook.id_serie, &ebook.seo, ebook.reference),
                title: Some(ebook.titre_serie),
                thumbnail_url: cover_url(Some(ebook.reference)),
                author: ebook.auteur,
                genre: join(&ebook.genres),
                ..empty_manga()
            })
            .collect();
        Ok(MangasPage {
            mangas,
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
        let reference = ref_from_url(&manga.url)?;
        let data: ProduitResponse = self
            .fetch_json(&format!("{API_URL}/produit/?id={reference}"))
            .await?;
        let Some(ebook) = data.ebook else {
            if fetch_details {
                return Err(SourceError::Other("Ebook introuvable".to_owned()));
            }
            return Ok(MangaUpdate {
                manga,
                chapters: Vec::new(),
                related: None,
            });
        };
        let details = if fetch_details {
            let dossier = match (ebook.id_serie != 0).then_some(ebook.id_serie) {
                Some(id) => self.fetch_dossier(id).await,
                None => None,
            };
            let mut details = Self::build_details(&manga, &ebook, dossier.as_ref());
            details.initialized = true;
            details
        } else {
            manga.clone()
        };
        let chapter_list = if fetch_chapters {
            self.chapter_list(&ebook).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let parsed = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let reference = parsed
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .and_then(|last| last.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("missing chapter reference".to_owned()))?;
        let nb_pages = parsed
            .query_pairs()
            .find(|(name, _)| name == "n")
            .and_then(|(_, value)| value.parse::<i32>().ok())
            .unwrap_or(20);

        let mut url = Url::parse(&format!("{API_URL}/images/"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("ref", &reference.to_string())
            .append_pair("p", "1")
            .append_pair("w", "1486")
            .append_pair("h", "842")
            .append_pair("q", "0")
            .append_pair("webp", "true")
            .append_pair("nb_pages", &nb_pages.to_string())
            .append_pair("devicePixelRatio", "1.25");
        let data: ImagesResponse = self.fetch_json(url.as_str()).await?;
        if data.images.is_empty() {
            return Err(SourceError::Other(data.message.unwrap_or_else(|| {
                "Aucune image (connexion ou abonnement requis)".to_owned()
            })));
        }
        Ok(data
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{BL_IMG_URL}?p={}&k={}",
                    image.param,
                    IDENTITY_KEY.as_str()
                )),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_xssi_prefix() {
        assert_eq!(strip_xssi(")]}',\n{\"a\":1}"), "{\"a\":1}");
        assert_eq!(strip_xssi(" {\"a\":1}"), "{\"a\":1}");
    }

    #[test]
    fn strips_volume_suffixes() {
        assert_eq!(strip_volume_suffix("Title - Tome 02 (2026)"), "Title");
        assert_eq!(strip_volume_suffix("Title – Tome 1"), "Title");
        assert_eq!(strip_volume_suffix("Title"), "Title");
    }

    #[test]
    fn strips_html_into_plain_text() {
        assert_eq!(strip_html("<p>Hello<br />world</p>"), "Hello\nworld");
        assert_eq!(strip_html("a &amp; b"), "a & b");
        assert_eq!(strip_html("one<br />\r<br />two"), "one\n\r\ntwo");
    }

    #[test]
    fn identity_key_is_the_ten_by_ten_permutation() {
        let decoded = STANDARD.decode(IDENTITY_KEY.as_str()).unwrap_or_default();
        let decoded = String::from_utf8_lossy(&decoded);
        assert!(decoded.starts_with("1;1|1;2|"));
        assert!(decoded.ends_with("|10;10"));
        assert_eq!(decoded.split('|').count(), 100);
    }
}
