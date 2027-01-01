use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE;
use chrono::DateTime;
use ext_common::api::{Page, SChapter, SourceError};
use serde::Deserialize;

const STD_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const CUSTOM_ALPHABET: &[u8; 64] =
    b"_-9876543210abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const PREFIX: &str = "J7r";
const MARKER1: &str = "kD";
const MARKER2: &str = "W4s";
const SUFFIX: &str = "nQ";
const GROUP: usize = 7;
const IMAGE_CDN: &str = "https://c-nd2-1.6wm.top";

const FORMAT_ERROR: &str = "未知的章节数据格式";
const CHAR_ERROR: &str = "无效的章节数据字符";

#[derive(Deserialize)]
struct ResponseDto<T> {
    data: T,
}

#[derive(Deserialize)]
struct ChapterListDto {
    id: i64,
    slug: String,
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: i64,
    attributes: AttributesDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttributesDto {
    title: String,
    slug: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct PageListDto {
    info: PageListInfoDto,
}

#[derive(Deserialize)]
struct PageListInfoDto {
    images: PageListInfoImagesDto,
}

#[derive(Deserialize)]
struct PageListInfoImagesDto {
    images: String,
}

#[derive(Deserialize)]
struct ImageDto {
    url: String,
    order: i32,
}

pub(crate) fn parse_chapters_api(body: &str) -> Result<Vec<SChapter>, SourceError> {
    let response: ResponseDto<ChapterListDto> = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid chapter list json: {error}")))?;
    let manga_id = response.data.id;
    let manga_slug = response.data.slug;
    Ok(response
        .data
        .chapters
        .into_iter()
        .rev()
        .map(|chapter| SChapter {
            url: format!(
                "{manga_slug}/{}#{manga_id}/{}",
                chapter.attributes.slug, chapter.id
            ),
            name: chapter.attributes.title,
            date_upload: parse_iso_instant(&chapter.attributes.updated_at),
            ..SChapter::default()
        })
        .collect())
}

pub(crate) fn parse_pages_api(body: &str) -> Result<Vec<Page>, SourceError> {
    let response: ResponseDto<PageListDto> = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("invalid page list json: {error}")))?;
    let decoded = decode_chapter_images(&response.data.info.images.images)?;
    let images: Vec<ImageDto> = serde_json::from_str(&decoded)
        .map_err(|error| SourceError::Other(format!("invalid decoded images json: {error}")))?;
    Ok(images
        .into_iter()
        .map(|img| Page {
            index: img.order,
            url: String::new(),
            image_url: Some(format!("{IMAGE_CDN}{}", img.url)),
            music_key: None,
        })
        .collect())
}

pub(crate) fn parse_iso_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |dt| dt.timestamp_millis())
}

pub(crate) fn decode_chapter_images(input: &str) -> Result<String, SourceError> {
    let body = input
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(SUFFIX))
        .ok_or_else(|| SourceError::Other(FORMAT_ERROR.to_owned()))?;
    let chars: Vec<char> = body.chars().collect();
    let payload_len = chars
        .len()
        .checked_sub(MARKER1.len() + MARKER2.len())
        .filter(|&len| len > 0)
        .ok_or_else(|| SourceError::Other(FORMAT_ERROR.to_owned()))?;

    let a_len = payload_len / 3;
    let b_len = (payload_len - a_len) / 2;
    let c_len = payload_len - a_len - b_len;

    let m1_start = b_len;
    let part2_start = m1_start + MARKER1.len();
    let m2_start = part2_start + c_len;
    let part3_start = m2_start + MARKER2.len();

    let part1 = chars
        .get(..m1_start)
        .ok_or_else(|| SourceError::Other("invalid chars index".to_owned()))?;
    let marker1: String = chars
        .get(m1_start..part2_start)
        .ok_or_else(|| SourceError::Other("invalid chars index".to_owned()))?
        .iter()
        .collect();
    let part2 = chars
        .get(part2_start..m2_start)
        .ok_or_else(|| SourceError::Other("invalid chars index".to_owned()))?;
    let marker2: String = chars
        .get(m2_start..part3_start)
        .ok_or_else(|| SourceError::Other("invalid chars index".to_owned()))?
        .iter()
        .collect();
    let part3 = chars
        .get(part3_start..)
        .ok_or_else(|| SourceError::Other("invalid chars index".to_owned()))?;

    if marker1 != MARKER1 || marker2 != MARKER2 || part3.len() != a_len {
        return Err(SourceError::Other(FORMAT_ERROR.to_owned()));
    }

    let mut reordered = Vec::with_capacity(payload_len);
    reordered.extend_from_slice(part3);
    reordered.extend_from_slice(part1);
    reordered.extend_from_slice(part2);

    let unzigzagged = unzigzag(&reordered);
    let mut standard = map_alphabet(&unzigzagged)?;
    let pad = (4 - standard.len() % 4) % 4;
    standard.extend(std::iter::repeat_n(b'=', pad));
    let decoded = URL_SAFE
        .decode(&standard)
        .map_err(|error| SourceError::Other(format!("base64url decode failed: {error}")))?;
    String::from_utf8(decoded)
        .map_err(|error| SourceError::Other(format!("utf-8 decode failed: {error}")))
}

fn unzigzag(input: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(input.len());
    for (block, chunk) in input.chunks(GROUP).enumerate() {
        if block % 2 == 1 {
            out.extend(chunk.iter().rev().copied());
        } else {
            out.extend_from_slice(chunk);
        }
    }
    out
}

fn map_alphabet(input: &[char]) -> Result<Vec<u8>, SourceError> {
    let mut table = [0u8; 128];
    for (&custom, &std_ch) in CUSTOM_ALPHABET.iter().zip(STD_ALPHABET.iter()) {
        *table
            .get_mut(usize::from(custom))
            .ok_or(SourceError::NotFound)? = std_ch;
    }
    let mut out = Vec::with_capacity(input.len());
    for &ch in input {
        let code = u32::from(ch);
        let mapped = usize::try_from(code)
            .ok()
            .and_then(|idx| table.get(idx).copied())
            .filter(|&byte| byte != 0)
            .ok_or_else(|| SourceError::Other(CHAR_ERROR.to_owned()))?;
        out.push(mapped);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use super::*;

    fn encode_for_test(json: &str) -> String {
        let std_b64 = URL_SAFE_NO_PAD.encode(json.as_bytes());
        let mut encode_table = [0u8; 128];
        for (&std_ch, &custom) in STD_ALPHABET.iter().zip(CUSTOM_ALPHABET.iter()) {
            *encode_table.get_mut(usize::from(std_ch)).unwrap() = custom;
        }
        let mapped: Vec<char> = std_b64
            .bytes()
            .map(|b| char::from(*encode_table.get(usize::from(b)).unwrap()))
            .collect();
        let zigzagged = unzigzag(&mapped);
        let payload_len = zigzagged.len();
        let a_len = payload_len / 3;
        let b_len = (payload_len - a_len) / 2;
        let part3: String = zigzagged.get(..a_len).unwrap().iter().collect();
        let part1: String = zigzagged
            .get(a_len..a_len + b_len)
            .unwrap()
            .iter()
            .collect();
        let part2: String = zigzagged.get(a_len + b_len..).unwrap().iter().collect();
        format!("{PREFIX}{part1}{MARKER1}{part2}{MARKER2}{part3}{SUFFIX}")
    }

    #[test]
    fn chapter_image_decoder_reverses_obfuscation() -> Result<(), SourceError> {
        let json = r#"[{"url":"/img/1.webp","order":0},{"url":"/img/2.webp","order":1}]"#;
        let encoded = encode_for_test(json);
        assert_eq!(decode_chapter_images(&encoded)?, json);
        Ok(())
    }

    #[test]
    fn chapter_image_decoder_rejects_bad_framing() {
        assert_eq!(
            decode_chapter_images("bad").unwrap_err().to_string(),
            FORMAT_ERROR
        );
    }

    #[test]
    fn api_chapters_and_pages_parse_correctly() -> Result<(), SourceError> {
        let chapters_json = r#"{
            "data": {
                "id": 7,
                "slug": "demo",
                "chapters": [
                    {"id": 10, "attributes": {"title": "Ch 1", "slug": "c1", "updatedAt": "2024-01-02T03:04:05.000Z"}},
                    {"id": 11, "attributes": {"title": "Ch 2", "slug": "c2", "updatedAt": "invalid"}}
                ]
            }
        }"#;
        let chapters = parse_chapters_api(chapters_json)?;
        assert_eq!(chapters.len(), 2);
        assert_eq!(
            chapters.first().expect("expected test fixture entry").url,
            "demo/c2#7/11"
        );
        assert_eq!(
            chapters.first().expect("expected test fixture entry").name,
            "Ch 2"
        );
        assert_eq!(
            chapters
                .first()
                .expect("expected test fixture entry")
                .date_upload,
            0
        );
        assert_eq!(
            chapters.get(1).expect("expected test fixture entry").url,
            "demo/c1#7/10"
        );
        assert_eq!(
            chapters
                .get(1)
                .expect("expected test fixture entry")
                .date_upload,
            1_704_164_645_000
        );

        let inner = r#"[{"url":"/p/1.jpg","order":0},{"url":"/p/2.jpg","order":1}]"#;
        let pages_json = format!(
            r#"{{"data":{{"info":{{"images":{{"images":"{}"}}}}}}}}"#,
            encode_for_test(inner)
        );
        let pages = parse_pages_api(&pages_json)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://c-nd2-1.6wm.top/p/1.jpg")
        );
        assert_eq!(pages.get(1).expect("expected test fixture entry").index, 1);
        Ok(())
    }
}
