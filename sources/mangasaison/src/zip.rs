use ext_common::api::SourceError;

const EOCD_SIG: u32 = 0x0605_4b50;
const CDH_SIG: u32 = 0x0201_4b50;
const LFH_SIG: u32 = 0x0403_4b50;
const EOCD_MIN_LEN: usize = 22;
const CDH_MIN_LEN: usize = 46;
const LFH_MIN_LEN: usize = 30;
const FLAG_ENCRYPTED: u16 = 0x0001;

pub(crate) const MAX_EOCD_SEARCH: u64 = 65_558;
const MAX_LOCAL_FILE_HEADER: u64 = 512;

pub(crate) const METHOD_DEFLATE: u16 = 8;

fn zip_error(_reason: &str) -> SourceError {
    SourceError::Io {
        host_unreachable: false,
    }
}

pub(crate) struct Entry {
    pub name: String,
    pub method: u16,
    pub compressed_size: u64,
    pub header_offset: u64,
    pub header_allowance: u64,
}

pub(crate) struct Located {
    pub in_tail: Option<Vec<u8>>,
    pub range: std::ops::Range<u64>,
    pub zip_start: u64,
}

struct Eocd {
    cd_offset: u64,
    cd_size: u64,
    record_offset: usize,
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at + 2)?;
    Some(u16::from_le_bytes([*slice.first()?, *slice.get(1)?]))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([
        *slice.first()?,
        *slice.get(1)?,
        *slice.get(2)?,
        *slice.get(3)?,
    ]))
}

fn find_eocd(tail: &[u8]) -> Result<Eocd, SourceError> {
    if tail.len() < EOCD_MIN_LEN {
        return Err(zip_error("tail too short"));
    }
    for offset in (0..=tail.len() - EOCD_MIN_LEN).rev() {
        if read_u32(tail, offset) != Some(EOCD_SIG) {
            continue;
        }
        let comment_len = usize::from(read_u16(tail, offset + 20).unwrap_or(u16::MAX));
        if offset + EOCD_MIN_LEN + comment_len != tail.len() {
            continue;
        }
        let cd_size = u64::from(read_u32(tail, offset + 12).unwrap_or(0));
        let cd_offset = u64::from(read_u32(tail, offset + 16).unwrap_or(0));
        return Ok(Eocd {
            cd_offset,
            cd_size,
            record_offset: offset,
        });
    }
    Err(zip_error("no end of central directory record"))
}

pub(crate) fn locate(tail: &[u8], total_size: u64) -> Result<Located, SourceError> {
    let eocd = find_eocd(tail)?;
    let tail_start = total_size.saturating_sub(
        u64::try_from(tail.len()).map_err(|_error| zip_error("ZIP offset exceeds u64"))?,
    );
    let record_offset = eocd
        .record_offset
        .checked_sub(usize::try_from(eocd.cd_size).unwrap_or(usize::MAX))
        .ok_or_else(|| zip_error("central directory outside the tail"))?;
    let zip_start = tail_start
        + (u64::try_from(record_offset).map_err(|_error| zip_error("ZIP offset exceeds u64"))?)
            .saturating_sub(eocd.cd_offset);
    let cd_size =
        usize::try_from(eocd.cd_size).map_err(|_error| zip_error("directory too large"))?;
    let in_tail = record_offset
        .checked_add(cd_size)
        .and_then(|end| tail.get(record_offset..end))
        .map(<[u8]>::to_vec);
    let cd_start = zip_start.saturating_add(eocd.cd_offset);
    Ok(Located {
        in_tail,
        range: cd_start..cd_start.saturating_add(eocd.cd_size),
        zip_start,
    })
}

pub(crate) fn parse_entries(cd: &[u8], zip_start: u64) -> Result<Vec<Entry>, SourceError> {
    let mut entries = Vec::new();
    let mut position = 0;
    while position + CDH_MIN_LEN <= cd.len() && read_u32(cd, position) == Some(CDH_SIG) {
        let method = read_u16(cd, position + 10).unwrap_or(0);
        let name_len = usize::from(read_u16(cd, position + 28).unwrap_or(0));
        let extra_len = usize::from(read_u16(cd, position + 30).unwrap_or(0));
        let comment_len = usize::from(read_u16(cd, position + 32).unwrap_or(0));
        let name_start = position + CDH_MIN_LEN;
        let header_end = name_start + name_len + extra_len + comment_len;
        if header_end > cd.len() {
            return Err(zip_error("truncated central directory"));
        }
        let stored = cd
            .get(name_start..name_start + name_len)
            .unwrap_or_default();
        let name = String::from_utf8_lossy(stored).into_owned();
        entries.push(Entry {
            name,
            method,
            compressed_size: u64::from(read_u32(cd, position + 20).unwrap_or(0)),
            header_offset: zip_start
                .saturating_add(u64::from(read_u32(cd, position + 42).unwrap_or(0))),
            header_allowance: u64::try_from(LFH_MIN_LEN)
                .map_err(|_error| zip_error("ZIP offset exceeds u64"))?
                + u64::try_from(name_len).map_err(|_error| zip_error("ZIP offset exceeds u64"))?
                + u64::try_from(extra_len).map_err(|_error| zip_error("ZIP offset exceeds u64"))?
                + MAX_LOCAL_FILE_HEADER,
        });
        position = header_end;
    }
    Ok(entries)
}

#[must_use]
pub(crate) fn entry_range(entry: &Entry) -> std::ops::RangeInclusive<u64> {
    entry.header_offset
        ..=entry
            .header_offset
            .saturating_add(entry.header_allowance)
            .saturating_add(entry.compressed_size)
}

pub(crate) fn entry_payload(bytes: &[u8], entry: &Entry) -> Result<Vec<u8>, SourceError> {
    let header = bytes
        .get(..LFH_MIN_LEN)
        .ok_or_else(|| zip_error("short header"))?;
    if read_u32(header, 0) != Some(LFH_SIG) {
        return Err(zip_error("not a local file header"));
    }
    if read_u16(header, 6).unwrap_or(0) & FLAG_ENCRYPTED != 0 {
        return Err(zip_error("encrypted entry"));
    }
    let name_len = usize::from(read_u16(header, 26).unwrap_or(0));
    let extra_len = usize::from(read_u16(header, 28).unwrap_or(0));
    let data_start = LFH_MIN_LEN + name_len + extra_len;
    let size =
        usize::try_from(entry.compressed_size).map_err(|_error| zip_error("entry too large"))?;
    let data = bytes
        .get(data_start..data_start + size)
        .ok_or_else(|| zip_error("truncated entry"))?;
    if entry.method == METHOD_DEFLATE {
        miniz_oxide::inflate::decompress_to_vec(data)
            .map_err(|_error| zip_error("invalid deflate data"))
    } else {
        Ok(data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_tail_without_an_end_record() {
        assert!(find_eocd(&[0u8; 64]).is_err());
    }

    #[test]
    fn reads_the_end_record_of_a_comment_free_archive() {
        let mut tail = vec![0u8; 22];
        tail.get_mut(0..4)
            .unwrap()
            .copy_from_slice(&EOCD_SIG.to_le_bytes());
        tail.get_mut(12..16)
            .unwrap()
            .copy_from_slice(&46u32.to_le_bytes());
        tail.get_mut(16..20)
            .unwrap()
            .copy_from_slice(&0u32.to_le_bytes());
        let eocd = find_eocd(&tail).expect("end record");
        assert_eq!(eocd.cd_size, 46);
        assert_eq!(eocd.cd_offset, 0);
        assert_eq!(eocd.record_offset, 0);
    }

    #[test]
    fn rejects_data_that_is_not_a_local_header() {
        let entry = Entry {
            name: "a".to_owned(),
            method: 0,
            compressed_size: 1,
            header_offset: 0,
            header_allowance: 512,
        };
        assert!(entry_payload(&[0u8; 64], &entry).is_err());
    }
}
