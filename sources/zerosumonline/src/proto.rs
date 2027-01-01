use ext_common::api::SourceError;

#[derive(Default)]
pub(crate) struct ApiTitle {
    pub slug: String,
    pub name: String,
    pub alt_title: Option<String>,
    pub authors: Option<String>,
    pub description: Option<String>,
    pub thumbnail: Option<String>,
}

pub(crate) struct ApiChapter {
    pub id: i32,
    pub name: String,
    pub published_at: i64,
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn done(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn varint(&mut self) -> Result<u64, SourceError> {
        let mut result: u64 = 0;
        let mut shift: u32 = 0;
        loop {
            let Some(&byte) = self.buf.get(self.pos) else {
                return Err(invalid("truncated varint"));
            };
            self.pos += 1;
            if shift >= 64 {
                return Err(invalid("varint overflow"));
            }
            result |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
    }

    fn bytes(&mut self) -> Result<&'a [u8], SourceError> {
        let len = usize::try_from(self.varint()?).map_err(|_error| invalid("length too large"))?;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| invalid("length overflow"))?;
        if end > self.buf.len() {
            return Err(invalid("truncated field"));
        }
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or_else(|| SourceError::Other("invalid buf index".to_owned()))?;
        self.pos = end;
        Ok(slice)
    }

    fn string(&mut self) -> Result<String, SourceError> {
        let raw = self.bytes()?;
        String::from_utf8(raw.to_vec()).map_err(|_error| invalid("invalid utf-8"))
    }

    fn skip(&mut self, wire: u64) -> Result<(), SourceError> {
        match wire {
            0 => {
                self.varint()?;
            }
            1 => self.advance(8)?,
            2 => {
                self.bytes()?;
            }
            5 => self.advance(4)?,
            _ => return Err(invalid("unsupported wire type")),
        }
        Ok(())
    }

    fn advance(&mut self, count: usize) -> Result<(), SourceError> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| invalid("overflow"))?;
        if end > self.buf.len() {
            return Err(invalid("truncated field"));
        }
        self.pos = end;
        Ok(())
    }

    fn tag(&mut self) -> Result<(u64, u64), SourceError> {
        let key = self.varint()?;
        Ok((key >> 3, key & 0x07))
    }
}

pub(crate) fn invalid(message: &str) -> SourceError {
    SourceError::Other(format!("invalid protobuf: {message}"))
}

pub(crate) fn parse_titles(buf: &[u8]) -> Result<Vec<ApiTitle>, SourceError> {
    let mut reader = Reader::new(buf);
    let mut titles = Vec::new();
    while !reader.done() {
        let (field, wire) = reader.tag()?;
        if field == 3 && wire == 2 {
            titles.push(parse_title(reader.bytes()?)?);
        } else {
            reader.skip(wire)?;
        }
    }
    Ok(titles)
}

pub(crate) fn parse_detail(buf: &[u8]) -> Result<(ApiTitle, Vec<ApiChapter>), SourceError> {
    let mut reader = Reader::new(buf);
    let mut title: Option<ApiTitle> = None;
    let mut chapters = Vec::new();
    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (2, 2) => title = Some(parse_title(reader.bytes()?)?),
            (3, 2) => chapters.push(parse_chapter(reader.bytes()?)?),
            _ => reader.skip(wire)?,
        }
    }
    let title = title.ok_or_else(|| invalid("missing title"))?;
    Ok((title, chapters))
}

fn parse_title(buf: &[u8]) -> Result<ApiTitle, SourceError> {
    let mut reader = Reader::new(buf);
    let mut title = ApiTitle::default();
    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (2, 2) => title.slug = reader.string()?,
            (3, 2) => title.name = reader.string()?,
            (4, 2) => title.alt_title = Some(reader.string()?),
            (5, 2) => title.authors = Some(reader.string()?),
            (7, 2) => title.description = Some(reader.string()?),
            (8, 2) => title.thumbnail = Some(reader.string()?),
            _ => reader.skip(wire)?,
        }
    }
    Ok(title)
}

fn parse_chapter(buf: &[u8]) -> Result<ApiChapter, SourceError> {
    let mut reader = Reader::new(buf);
    let mut id: i32 = 0;
    let mut name = String::new();
    let mut published_at: i64 = 0;
    while !reader.done() {
        let (field, wire) = reader.tag()?;
        match (field, wire) {
            (1, 0) => {
                id = i32::try_from(reader.varint()?).map_err(|_error| invalid("chapter id"))?;
            }
            (2, 2) => name = reader.string()?,
            (4, 0) => {
                published_at = i64::try_from(reader.varint()?).map_err(|_error| invalid("date"))?;
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok(ApiChapter {
        id,
        name,
        published_at,
    })
}

pub(crate) fn parse_pages(buf: &[u8]) -> Result<Vec<String>, SourceError> {
    let mut reader = Reader::new(buf);
    let mut pages = Vec::new();
    while !reader.done() {
        let (field, wire) = reader.tag()?;
        if field == 5 && wire == 2 {
            pages.push(parse_image(reader.bytes()?)?);
        } else {
            reader.skip(wire)?;
        }
    }
    Ok(pages)
}

fn parse_image(buf: &[u8]) -> Result<String, SourceError> {
    let mut reader = Reader::new(buf);
    let mut url = String::new();
    while !reader.done() {
        let (field, wire) = reader.tag()?;
        if field == 1 && wire == 2 {
            url = reader.string()?;
        } else {
            reader.skip(wire)?;
        }
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = u8::try_from(value & 0x7f).unwrap();
            value >>= 7;
            if value == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
        out
    }

    fn string_field(field: u64, value: &str) -> Vec<u8> {
        let mut out = varint((field << 3) | 2);
        out.extend(varint(u64::try_from(value.len()).unwrap()));
        out.extend(value.as_bytes());
        out
    }

    fn message(field: u64, body: &[u8]) -> Vec<u8> {
        let mut out = varint((field << 3) | 2);
        out.extend(varint(u64::try_from(body.len()).unwrap()));
        out.extend(body);
        out
    }

    #[test]
    fn a_title_reads_its_numbered_fields() {
        let mut body = string_field(2, "slug");
        body.extend(string_field(3, "Name"));
        body.extend(string_field(5, "Author"));
        let mut list = message(3, &body);
        list.extend(message(3, &string_field(2, "second")));
        let titles = parse_titles(&list).unwrap();
        assert_eq!(titles.len(), 2);
        assert_eq!(titles.first().unwrap().slug, "slug");
        assert_eq!(titles.first().unwrap().name, "Name");
        assert_eq!(titles.first().unwrap().authors.as_deref(), Some("Author"));
        assert!(titles.first().unwrap().alt_title.is_none());
        assert_eq!(titles.get(1).unwrap().slug, "second");
    }

    #[test]
    fn a_chapter_carries_its_id_and_seconds() {
        let mut body = varint(1 << 3);
        body.extend(varint(3673));
        body.extend(string_field(2, "第24章"));
        body.extend(varint(4 << 3));
        body.extend(varint(1_796_353_236));
        let chapter = parse_chapter(&body).unwrap();
        assert_eq!(chapter.id, 3673);
        assert_eq!(chapter.name, "第24章");
        assert_eq!(chapter.published_at, 1_796_353_236);
    }

    #[test]
    fn pages_skip_empty_urls() {
        let mut viewer = message(5, &string_field(1, "https://a/1.webp"));
        viewer.extend(message(5, &string_field(2, "ignored")));
        viewer.extend(message(5, &string_field(1, "")));
        viewer.extend(varint(7 << 3));
        viewer.extend(varint(1));
        let pages = parse_pages(&viewer).unwrap();
        assert_eq!(
            pages,
            vec!["https://a/1.webp".to_owned(), String::new(), String::new()]
        );
    }
}
