use ext_common::api::{Filter, SChapter, SManga, SourceError};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Selector};
use url::{Position, Url};

pub(crate) const BASE_URL: &str = "https://mundohentaioficial.com";

pub(crate) const TAGS: [(&str, &str); 28] = [
    ("-- Selecione --", ""),
    ("Ahegao", "ahegao"),
    ("Anal", "anal"),
    ("Biquíni", "biquini"),
    ("Chubby", "chubby"),
    ("Colegial", "colegial"),
    ("Creampie", "creampie"),
    ("Dark Skin", "dark-skin"),
    ("Dupla Penetração", "dupla-penetracao"),
    ("Espanhola", "espanhola"),
    ("Exibicionismo", "exibicionismo"),
    ("Footjob", "footjob"),
    ("Furry", "furry"),
    ("Futanari", "futanari"),
    ("Grupal", "grupal"),
    ("Incesto", "incesto"),
    ("Lingerie", "lingerie"),
    ("MILF", "milf"),
    ("Maiô", "maio"),
    ("Masturbação", "masturbacao"),
    ("Netorare", "netorare"),
    ("Oral", "oral"),
    ("Peitinhos", "peitinhos"),
    ("Preservativo", "preservativo"),
    ("Professora", "professora"),
    ("Sex Toys", "sex-toys"),
    ("Tentáculos", "tentaculos"),
    ("Yaoi", "yaoi"),
];

pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Os filtros são ignorados na busca!".to_owned(),
        },
        Filter::Select {
            name: "Tag".to_owned(),
            values: TAGS.iter().map(|(name, _)| (*name).to_owned()).collect(),
            default: 0,
        },
    ]
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn document_base(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let url = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid URL: {error}")))?;
    let base = doc
        .select(&selector("base[href]")?)
        .filter_map(|element| element.attr("href"))
        .find_map(|href| url.join(href).ok());
    Ok(base.unwrap_or(url))
}

pub(crate) fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn contains_text(element: ElementRef<'_>, needle: &str) -> bool {
    text(element)
        .to_lowercase()
        .contains(&needle.to_lowercase())
}

pub(crate) fn without_domain(url: &str) -> String {
    Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |url| {
            percent_decode_str(&url[Position::BeforePath..])
                .decode_utf8_lossy()
                .into_owned()
        },
    )
}

pub(crate) fn generic_manga(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title = element
        .select(&selector("span.thumb-titulo")?)
        .next()
        .map_or_default(text);
    let thumbnail = element
        .select(&selector("img.attachment-post-thumbnail")?)
        .next()
        .and_then(|image| image.attr("src"))
        .unwrap_or_default();
    let link = element
        .select(&selector("a:has(span.thumb-imagem)")?)
        .next()
        .and_then(|link| link.attr("href"));
    let url = link.map(|href| base.join(href).map_or_else(|_| href.to_owned(), Into::into));
    Ok(SManga {
        url: url.map_or_else(String::new, |url| without_domain(&url)),
        title: Some(title),
        thumbnail_url: Some(thumbnail.to_owned()),
        ..SManga::default()
    })
}

pub(crate) fn parse_list(
    doc: &Html,
    base: &Url,
    search: bool,
) -> Result<(Vec<SManga>, bool), SourceError> {
    let items = selector("div.lista > ul > li div.thumb-conteudo")?;
    let site_link = selector(&format!("a[href^=\"{BASE_URL}\"]"))?;
    let dubbed = selector("span.selo-tipo")?;
    let mut mangas = Vec::new();
    for element in doc.select(&items) {
        let has_site_link = element.select(&site_link).next().is_some_and(|link| {
            link.attr("href")
                .is_some_and(|href| href.starts_with(BASE_URL))
        });
        if !has_site_link || contains_text(element, "Tufos") {
            continue;
        }
        if search
            && element
                .select(&dubbed)
                .next()
                .is_some_and(|label| contains_text(label, "Legendado"))
        {
            continue;
        }
        mangas.push(generic_manga(element, base)?);
    }
    let has_next_page = doc
        .select(&selector("ul.paginacao li.next")?)
        .next()
        .is_some();
    Ok((mangas, has_next_page))
}

fn post_item<'a>(doc: &'a Html, needle: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let items = selector("div.post-box ul.post-itens li")?;
    Ok(doc
        .select(&items)
        .filter(|item| contains_text(*item, needle))
        .collect())
}

fn item_text(doc: &Html, needle: &str) -> Result<String, SourceError> {
    Ok(post_item(doc, needle)?
        .iter()
        .map(|item| text(*item))
        .collect::<Vec<_>>()
        .join(" "))
}

fn item_links(doc: &Html, needle: &str) -> Result<Vec<String>, SourceError> {
    let links = selector("a")?;
    Ok(post_item(doc, needle)?
        .iter()
        .flat_map(|item| item.select(&links).map(text).collect::<Vec<_>>())
        .collect())
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    manga: &SManga,
) -> Result<(SManga, Vec<SChapter>), SourceError> {
    let multiple = doc
        .select(&selector("div.listaImagens div.galeriaTab")?)
        .next()
        .is_some();
    let author = item_links(doc, "Artista:")?.join(" ");
    let genre = item_links(doc, "Tags:")?.join(", ");
    let description = item_text(doc, "Cor:")?;
    let thumbnail = doc
        .select(&selector("div.post-capa img")?)
        .next()
        .and_then(|image| image.attr("src"))
        .unwrap_or_default();
    let update_strategy = if multiple {
        ext_common::api::UpdateStrategy::AlwaysUpdate
    } else {
        ext_common::api::UpdateStrategy::OnlyFetchOnce
    };
    let details = SManga {
        url: manga.url.clone(),
        title: manga.title.clone(),
        author: Some(author),
        genre: Some(genre),
        description: Some(description),
        status: 2,
        thumbnail_url: Some(thumbnail.to_owned()),
        update_strategy,
        ..SManga::default()
    };
    let chapters = if multiple {
        let mut chapters: Vec<SChapter> = doc
            .select(&selector("div.listaImagens div.galeriaTab")?)
            .map(|element| chapter_from_element(element, base))
            .collect::<Result<Vec<_>, _>>()?;
        chapters.reverse();
        chapters
    } else {
        vec![SChapter {
            url: without_domain(
                &base
                    .join(&manga.url)
                    .map_or_else(|_| manga.url.clone(), Into::into),
            ),
            name: "Capítulo".to_owned(),
            chapter_number: 1.0,
            ..SChapter::default()
        }]
    };
    Ok((details, chapters))
}

fn chapter_from_element(element: ElementRef<'_>, base: &Url) -> Result<SChapter, SourceError> {
    let chapter_id = element.attr("data-id").unwrap_or_default();
    let title = element
        .select(&selector("div.galeriaTabTitulo")?)
        .next()
        .map_or_default(text);
    let name = if title.is_empty() {
        format!("Capítulo {chapter_id}")
    } else {
        format!("Capítulo {chapter_id} - {title}")
    };
    let number = chapter_id.parse::<f32>().unwrap_or(-1.0);
    let url = format!("{base}#{chapter_id}");
    Ok(SChapter {
        url: without_domain(&url),
        name,
        chapter_number: number,
        ..SChapter::default()
    })
}

pub(crate) fn chapter_url(document_url: &str) -> Option<&str> {
    document_url.rsplit_once('#').map(|(_, id)| id)
}

pub(crate) fn parse_pages(
    doc: &Html,
    response_url: &str,
) -> Result<Vec<ext_common::api::Page>, SourceError> {
    let chapter_id = chapter_url(response_url).unwrap_or_default();
    let css = if chapter_id.is_empty() {
        "div.listaImagens ul.post-fotos img".to_owned()
    } else {
        format!("div.listaImagens #galeria-{chapter_id} img")
    };
    Ok(doc
        .select(&selector(&css)?)
        .enumerate()
        .map(|(index, image)| ext_common::api::Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: response_url.to_owned(),
            image_url: Some(image.attr("src").unwrap_or_default().to_owned()),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse(BASE_URL).unwrap()
    }

    #[test]
    fn urls_keep_the_query_and_fragment_of_the_original_link() {
        assert_eq!(
            without_domain("https://mundohentaioficial.com/delivery/click?wg=ODs7OA__#new_tab"),
            "/delivery/click?wg=ODs7OA__#new_tab"
        );
        assert_eq!(
            without_domain("https://mundohentaioficial.com/rotina-de-sexo/"),
            "/rotina-de-sexo/"
        );
    }

    #[test]
    fn list_items_need_a_site_link_and_skip_tufos() {
        let doc = Html::parse_fragment(&format!(
            r#"<div class="lista"><ul><li>
                 <div class="thumb-conteudo">
                   <a href="{BASE_URL}/one/"><span class="thumb-imagem"></span></a>
                   <span class="thumb-titulo">One</span>
                 </div>
                 <div class="thumb-conteudo">
                   <a href="{BASE_URL}/two/"><span class="thumb-imagem"></span></a>
                   <span class="thumb-titulo">Two Tufos</span>
                 </div>
                 <div class="thumb-conteudo">
                   <a href="/outside/"><span class="thumb-imagem"></span></a>
                   <span class="thumb-titulo">Outside</span>
                 </div>
               </li></ul></div>"#
        ));
        let (mangas, has_next) = parse_list(&doc, &base(), false).unwrap();
        assert_eq!(mangas.len(), 1);
        assert_eq!(mangas.first().unwrap().title.as_deref(), Some("One"));
        assert_eq!(mangas.first().unwrap().url, "/one/");
        assert!(!has_next);
    }

    #[test]
    fn chapters_count_from_the_data_id() {
        let doc = Html::parse_fragment(
            r#"<div class="listaImagens">
                 <div class="galeriaTab" data-id="2"><div class="galeriaTabTitulo">Extra</div></div>
                 <div class="galeriaTab" data-id="x"></div>
               </div>"#,
        );
        let manga = SManga {
            url: "/m/".to_owned(),
            title: Some("M".to_owned()),
            ..SManga::default()
        };
        let base = Url::parse("https://mundohentaioficial.com/m/").unwrap();
        let (details, chapters) = parse_details(&doc, &base, &manga).unwrap();
        assert_eq!(
            details.update_strategy,
            ext_common::api::UpdateStrategy::AlwaysUpdate
        );
        assert_eq!(chapters.first().unwrap().name, "Capítulo x");
        assert_eq!(chapters.first().unwrap().chapter_number, -1.0);
        assert_eq!(chapters.get(1).unwrap().url, "/m/#2");
    }
}
