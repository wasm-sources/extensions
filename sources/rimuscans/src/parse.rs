use std::cell::RefCell;
use std::collections::BTreeMap;

use aes::Aes128;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ctr::Ctr128BE;
use ctr::cipher::{KeyIvInit, StreamCipher};
use ext_common::api::{ContentAccess, SChapter, SManga, SourceError};
use ext_common::nextjs::Flight;
use scraper::{Html, Selector};
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use crate::dto::{NextChapterDto, NoteDto, ReaderDto, SerieWrapperDto, to_absolute_url};

const GCM_IV_SIZE: usize = 12;
const CTR_KEY_SIZE: usize = 16;

pub(crate) fn parse_manga_details(body: &str, base_url: &str) -> Result<SManga, SourceError> {
    let flight = Flight::parse(body);
    let wrapper: SerieWrapperDto = flight
        .extract(|value| {
            value
                .as_object()
                .and_then(|map| map.get("serie"))
                .and_then(Value::as_object)
                .is_some_and(|serie| serie.contains_key("isAdult"))
        })
        .ok_or_else(|| SourceError::Other("Détails introuvables".to_owned()))?;
    let note: Option<NoteDto> = flight.extract(|value| {
        value
            .as_object()
            .is_some_and(|map| map.contains_key("moyenne") && map.contains_key("nombre"))
    });
    Ok(wrapper.into_smanga(base_url, note.as_ref()))
}

pub(crate) fn parse_chapters(
    body: &str,
    slug: &str,
    scanlator: &str,
    base_url: &str,
    show_premium: bool,
) -> Vec<SChapter> {
    let flight = Flight::parse(body);
    let collected = RefCell::new(Vec::<NextChapterDto>::new());
    let _: Option<Value> = flight.extract(|value| {
        if let Some(map) = value.as_object()
            && map.contains_key("numero")
            && map.contains_key("date")
            && let Ok(dto) = serde_json::from_value::<NextChapterDto>(value.clone())
        {
            collected.borrow_mut().push(dto);
        }
        false
    });
    let mut grouped: BTreeMap<u64, Vec<NextChapterDto>> = BTreeMap::new();
    for chapter in collected.into_inner() {
        grouped
            .entry(chapter.numero.to_bits())
            .or_default()
            .push(chapter);
    }
    let mut result: Vec<(f64, SChapter)> = grouped
        .into_values()
        .filter_map(|mut copies| {
            let access = if copies.iter().all(|copy| !copy.avance) {
                ContentAccess::Open
            } else if let Some(unlock_at_ms) = copies.iter().find_map(|copy| copy.gratuit_le) {
                ContentAccess::Scheduled { unlock_at_ms }
            } else {
                ContentAccess::Locked
            };
            if !show_premium && access != ContentAccess::Open {
                return None;
            }
            let first = copies.drain(..1).next()?;
            let numero = first.numero;
            Some((
                numero,
                first.into_schapter(slug, scanlator, base_url, access),
            ))
        })
        .collect();
    result.sort_by(|(left, _), (right, _)| right.total_cmp(left));
    result.into_iter().map(|(_, chapter)| chapter).collect()
}

pub(crate) fn parse_reader(body: &str) -> Option<ReaderDto> {
    let flight = Flight::parse(body);
    flight.extract(|value| {
        value
            .as_object()
            .is_some_and(|map| map.contains_key("total") && map.contains_key("depart"))
    })
}

pub(crate) fn parse_related(body: &str, base_url: &str) -> Result<Vec<SManga>, SourceError> {
    let doc = Html::parse_document(body);
    let card_sel = Selector::parse(r#".fi-suites a.se-affiche[href*="/manga/"]"#)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let title_sel =
        Selector::parse("strong").map_err(|error| SourceError::Other(error.to_string()))?;
    let img_sel = Selector::parse("img").map_err(|error| SourceError::Other(error.to_string()))?;
    let mut out = Vec::new();
    for card in doc.select(&card_sel) {
        let Some(href) = card.attr("href") else {
            continue;
        };
        let Some(heading) = card.select(&title_sel).next() else {
            continue;
        };
        let title: String = heading.text().collect();
        let title = title.trim().to_owned();
        if title.is_empty() {
            continue;
        }
        let cover = card
            .select(&img_sel)
            .next()
            .and_then(|img| img.attr("src"))
            .map(|src| to_absolute_url(src, base_url))
            .and_then(|abs| Url::parse(&abs).ok())
            .and_then(|url| {
                url.query_pairs()
                    .find(|(key, _)| key == "url")
                    .map(|(_, val)| to_absolute_url(&val, base_url))
            });
        out.push(SManga {
            url: href.to_owned(),
            title: Some(title),
            thumbnail_url: cover,
            ..Default::default()
        });
    }
    Ok(out)
}

pub(crate) fn decode_base64_url(input: &str) -> Result<Vec<u8>, SourceError> {
    let trimmed = input.trim_end_matches('=');
    URL_SAFE_NO_PAD
        .decode(trimmed)
        .map_err(|error| SourceError::Other(format!("base64url decode failed: {error}")))
}

pub(crate) type BatchPages = (Vec<(String, Option<String>)>, Option<String>);

pub(crate) fn decrypt_batch(batch: &str, billet: &str) -> Result<BatchPages, SourceError> {
    let raw = decode_base64_url(batch)?;
    let iv = raw
        .get(..GCM_IV_SIZE)
        .ok_or_else(|| SourceError::Other("encrypted batch too short".to_owned()))?;
    let ciphertext = raw
        .get(GCM_IV_SIZE..)
        .ok_or_else(|| SourceError::Other("encrypted batch too short".to_owned()))?;
    let key = Sha256::digest(billet.as_bytes());
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|error| SourceError::Other(format!("invalid AES-GCM key: {error}")))?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(iv), ciphertext)
        .map_err(|error| SourceError::Other(format!("batch decryption failed: {error}")))?;
    let parts: Vec<Value> = serde_json::from_slice(&plaintext)
        .map_err(|error| SourceError::Other(format!("batch JSON invalid: {error}")))?;
    let next = parts
        .get(1)
        .and_then(|value| serde_json::from_value::<Option<String>>(value.clone()).ok())
        .flatten();
    let raw_pages: Vec<Vec<Option<String>>> = parts
        .first()
        .cloned()
        .ok_or_else(|| SourceError::Other("missing pages array".to_owned()))
        .and_then(|value| {
            serde_json::from_value(value)
                .map_err(|error| SourceError::Other(format!("pages JSON invalid: {error}")))
        })?;
    let pages = raw_pages
        .into_iter()
        .filter_map(|entry| {
            let url = entry.first()?.clone()?;
            let key = entry.get(1).cloned().flatten();
            Some((url, key))
        })
        .collect();
    Ok((pages, next))
}

pub(crate) fn decrypt_image_bytes(key_fragment: &str, data: &mut [u8]) -> Result<(), SourceError> {
    let key_bytes = decode_base64_url(key_fragment)?;
    let key = key_bytes
        .get(..CTR_KEY_SIZE)
        .ok_or_else(|| SourceError::Other("image key too short".to_owned()))?;
    let iv = key_bytes
        .get(CTR_KEY_SIZE..)
        .ok_or_else(|| SourceError::Other("image iv missing".to_owned()))?;
    let mut cipher = Ctr128BE::<Aes128>::new_from_slices(key, iv)
        .map_err(|error| SourceError::Other(format!("invalid AES-CTR key/iv: {error}")))?;
    cipher.apply_keystream(data);
    Ok(())
}
