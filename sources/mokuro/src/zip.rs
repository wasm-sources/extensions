use ext_common::api::SourceError;

const EOCD_SIG: u32 = 0x0605_4b50;
const EOCD64_SIG: u32 = 0x0606_4b50;
const CDH_SIG: u32 = 0x0201_4b50;
const LFH_SIG: u32 = 0x0403_4b50;

const EOCD_MIN_LEN: usize = 22;
const EOCD64_MIN_LEN: usize = 56;
const EOCD64_LOCATOR_LEN: usize = 20;
const CDH_MIN_LEN: usize = 46;
const LFH_MIN_LEN: usize = 30;

const EOCD_CD_SIZE_OFFSET: usize = 12;
const EOCD_CD_START_OFFSET: usize = 16;
const EOCD_COMMENT_LEN_OFFSET: usize = 20;
const EOCD64_RECORD_SIZE_OFFSET: usize = 4;
const EOCD64_CD_SIZE_OFFSET: usize = 40;
const EOCD64_CD_START_OFFSET: usize = 48;

const CDH_FLAGS_OFFSET: usize = 8;
const CDH_METHOD_OFFSET: usize = 10;
const CDH_COMPRESSED_SIZE_OFFSET: usize = 20;
const CDH_UNCOMPRESSED_SIZE_OFFSET: usize = 24;
const CDH_NAME_LEN_OFFSET: usize = 28;
const CDH_EXTRA_LEN_OFFSET: usize = 30;
const CDH_COMMENT_LEN_OFFSET: usize = 32;
const CDH_LOCAL_HEADER_START_OFFSET: usize = 42;

const LFH_FLAGS_OFFSET: usize = 6;
const LFH_NAME_LEN_OFFSET: usize = 26;
const LFH_EXTRA_LEN_OFFSET: usize = 28;

const ZIP64_SENTINEL: u32 = 0xFFFF_FFFF;
const ZIP64_EXTRA_ID: u16 = 0x0001;
const UNICODE_PATH_EXTRA_ID: u16 = 0x7075;
const UNICODE_PATH_VERSION: u8 = 1;
const UNICODE_PATH_NAME_OFFSET: usize = 5;

const FLAG_ENCRYPTED: u16 = 0x0001;
const FLAG_UTF8: u16 = 0x0800;

const METHOD_STORED: i32 = 0;
const METHOD_DEFLATE: i32 = 8;

pub(crate) const MAX_EOCD_SEARCH: i64 = 22 + 0xFFFF + 1;

#[derive(Debug)]
pub(crate) struct Entry {
    pub name: String,
    pub method: i32,
    pub compressed_size: i64,
    pub local_header_offset: i64,
}

pub(crate) struct Location {
    pub bytes: Option<Vec<u8>>,
    pub range_start: i64,
    pub range_end: i64,
    pub zip_start: i64,
    pub cd_offset: i64,
}

struct Eocd {
    cd_offset: i64,
    cd_size: i64,
    record_offset: i64,
}

fn error(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn read_u16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at + 2)?;
    Some(u16::from_le_bytes([*bytes.first()?, *bytes.get(1)?]))
}

fn read_u32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_le_bytes([
        *bytes.first()?,
        *bytes.get(1)?,
        *bytes.get(2)?,
        *bytes.get(3)?,
    ]))
}

fn read_u64(data: &[u8], at: usize) -> Option<u64> {
    let bytes = data.get(at..at + 8)?;
    Some(u64::from_le_bytes([
        *bytes.first()?,
        *bytes.get(1)?,
        *bytes.get(2)?,
        *bytes.get(3)?,
        *bytes.get(4)?,
        *bytes.get(5)?,
        *bytes.get(6)?,
        *bytes.get(7)?,
    ]))
}

fn find_eocd(tail: &[u8]) -> Result<Eocd, SourceError> {
    if tail.len() < EOCD_MIN_LEN {
        return Err(error("End of central directory record not found"));
    }
    for index in (0..=tail.len() - EOCD_MIN_LEN).rev() {
        if read_u32(tail, index) != Some(EOCD_SIG) {
            continue;
        }
        let comment_len = usize::from(read_u16(tail, index + EOCD_COMMENT_LEN_OFFSET).unwrap_or(0));
        if index + EOCD_MIN_LEN + comment_len != tail.len() {
            continue;
        }
        let mut cd_size = i64::from(read_u32(tail, index + EOCD_CD_SIZE_OFFSET).unwrap_or(0));
        let mut cd_offset = i64::from(read_u32(tail, index + EOCD_CD_START_OFFSET).unwrap_or(0));
        let mut record_offset = i64::try_from(index).unwrap_or(0);
        let size_sentinel = read_u32(tail, index + EOCD_CD_SIZE_OFFSET) == Some(ZIP64_SENTINEL);
        let offset_sentinel = read_u32(tail, index + EOCD_CD_START_OFFSET) == Some(ZIP64_SENTINEL);
        if size_sentinel || offset_sentinel {
            let end = index
                .checked_sub(EOCD64_LOCATOR_LEN)
                .ok_or_else(|| error("ZIP64 end of central directory record not found"))?;
            let at = find_zip64_record(tail, end)
                .ok_or_else(|| error("ZIP64 end of central directory record not found"))?;
            cd_size = read_u64(tail, at + EOCD64_CD_SIZE_OFFSET)
                .and_then(|value| i64::try_from(value).ok())
                .ok_or_else(|| error("Invalid ZIP64 end of central directory record"))?;
            cd_offset = read_u64(tail, at + EOCD64_CD_START_OFFSET)
                .and_then(|value| i64::try_from(value).ok())
                .ok_or_else(|| error("Invalid ZIP64 end of central directory record"))?;
            record_offset = i64::try_from(at).unwrap_or(0);
        }
        return Ok(Eocd {
            cd_offset,
            cd_size,
            record_offset,
        });
    }
    Err(error("End of central directory record not found"))
}

fn find_zip64_record(tail: &[u8], end: usize) -> Option<usize> {
    if end < EOCD64_MIN_LEN {
        return None;
    }
    (0..=end - EOCD64_MIN_LEN).rev().find(|&index| {
        read_u32(tail, index) == Some(EOCD64_SIG)
            && read_u64(tail, index + EOCD64_RECORD_SIZE_OFFSET)
                .and_then(|size| usize::try_from(size).ok())
                .is_some_and(|size| index + size + 4 + 8 == end)
    })
}

pub(crate) fn locate(tail: &[u8], total: i64) -> Result<Location, SourceError> {
    let tail_start = total - i64::try_from(tail.len()).unwrap_or(0);
    let eocd = find_eocd(tail)?;
    let zip_start = tail_start + eocd.record_offset - eocd.cd_size - eocd.cd_offset;
    let cd_within_tail = eocd.record_offset - eocd.cd_size;
    let bytes = if cd_within_tail >= 0 {
        let from = usize::try_from(cd_within_tail).unwrap_or(0);
        let size = usize::try_from(eocd.cd_size).unwrap_or(0);
        let end = from
            .checked_add(size)
            .ok_or_else(|| error("Truncated central directory"))?;
        Some(
            tail.get(from..end)
                .ok_or_else(|| error("Truncated central directory"))?
                .to_vec(),
        )
    } else {
        None
    };
    let cd_start = zip_start + eocd.cd_offset;
    Ok(Location {
        bytes,
        range_start: cd_start,
        range_end: cd_start + eocd.cd_size,
        zip_start,
        cd_offset: eocd.cd_offset,
    })
}

pub(crate) fn parse_directory(cd: &[u8], zip_start: i64) -> Result<Vec<Entry>, SourceError> {
    let mut entries = Vec::new();
    let mut position = 0;
    while position + CDH_MIN_LEN <= cd.len() && read_u32(cd, position) == Some(CDH_SIG) {
        let flags = read_u16(cd, position + CDH_FLAGS_OFFSET).unwrap_or(0);
        let name_len = usize::from(read_u16(cd, position + CDH_NAME_LEN_OFFSET).unwrap_or(0));
        let extra_len = usize::from(read_u16(cd, position + CDH_EXTRA_LEN_OFFSET).unwrap_or(0));
        let comment_len = usize::from(read_u16(cd, position + CDH_COMMENT_LEN_OFFSET).unwrap_or(0));
        let name_start = position + CDH_MIN_LEN;
        let header_end = name_start + name_len + extra_len + comment_len;
        if header_end > cd.len() {
            return Err(error("Truncated central directory"));
        }
        let stored_name = cd
            .get(name_start..name_start + name_len)
            .ok_or_else(|| SourceError::Other("invalid cd index".to_owned()))?;
        let extra = cd
            .get(name_start + name_len..name_start + name_len + extra_len)
            .ok_or_else(|| SourceError::Other("invalid cd index".to_owned()))?;

        let mut compressed = i64::from(
            read_u32(cd, position + CDH_COMPRESSED_SIZE_OFFSET).unwrap_or(ZIP64_SENTINEL),
        );
        let uncompressed =
            read_u32(cd, position + CDH_UNCOMPRESSED_SIZE_OFFSET).unwrap_or(ZIP64_SENTINEL);
        let mut local_offset = i64::from(
            read_u32(cd, position + CDH_LOCAL_HEADER_START_OFFSET).unwrap_or(ZIP64_SENTINEL),
        );
        if (compressed == i64::from(ZIP64_SENTINEL)
            || local_offset == i64::from(ZIP64_SENTINEL)
            || uncompressed == ZIP64_SENTINEL)
            && let Some(zip64) = extra_field(extra, ZIP64_EXTRA_ID)
        {
            let mut cursor = 0;
            if uncompressed == ZIP64_SENTINEL {
                cursor += 8;
            }
            if compressed == i64::from(ZIP64_SENTINEL) {
                compressed = read_u64(zip64, cursor)
                    .map_or(0, |value| i64::try_from(value).unwrap_or(i64::MAX));
                cursor += 8;
            }
            if local_offset == i64::from(ZIP64_SENTINEL) {
                local_offset = read_u64(zip64, cursor)
                    .map_or(0, |value| i64::try_from(value).unwrap_or(i64::MAX));
            }
        }

        let name = if flags & FLAG_UTF8 != 0 {
            String::from_utf8_lossy(stored_name).into_owned()
        } else if let Some(path) = extra_field(extra, UNICODE_PATH_EXTRA_ID)
            .and_then(|field| unicode_path(field, stored_name))
        {
            path
        } else {
            String::from_utf8_lossy(stored_name).into_owned()
        };

        entries.push(Entry {
            name,
            method: i32::from(read_u16(cd, position + CDH_METHOD_OFFSET).unwrap_or(0)),
            compressed_size: compressed,
            local_header_offset: zip_start + local_offset,
        });
        position = header_end;
    }
    Ok(entries)
}

fn extra_field(extra: &[u8], id: u16) -> Option<&[u8]> {
    let mut position = 0;
    while position + 4 <= extra.len() {
        let size = usize::from(read_u16(extra, position + 2)?);
        let start = position + 4;
        let end = start + size;
        if end > extra.len() {
            return None;
        }
        if read_u16(extra, position)? == id {
            return extra.get(start..end);
        }
        position = end;
    }
    None
}

fn unicode_path(field: &[u8], stored_name: &[u8]) -> Option<String> {
    if field.len() < UNICODE_PATH_NAME_OFFSET || *field.first()? != UNICODE_PATH_VERSION {
        return None;
    }
    let crc = read_u32(field, 1)?;
    if crc != crc32(stored_name) {
        return None;
    }
    Some(String::from_utf8_lossy(field.get(UNICODE_PATH_NAME_OFFSET..)?).into_owned())
}

#[expect(
    clippy::indexing_slicing,
    reason = "The low byte selects one of 256 entries in the CRC table"
)]
fn crc32(data: &[u8]) -> u32 {
    let mut table = [0_u32; 256];
    for (index, slot) in table.iter_mut().enumerate() {
        let mut value = u32::try_from(index).unwrap_or(0);
        for _ in 0..8 {
            value = if value & 1 == 1 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
        }
        *slot = value;
    }
    let mut crc = 0xFFFF_FFFF_u32;
    for byte in data {
        crc = table[usize::from((crc ^ u32::from(*byte)).to_le_bytes()[0])] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

pub(crate) fn read_entry(
    data: &[u8],
    compressed_size: i64,
    method: i32,
) -> Result<Vec<u8>, SourceError> {
    if method != METHOD_STORED && method != METHOD_DEFLATE {
        return Err(error("Unsupported ZIP method"));
    }
    if data.len() < LFH_MIN_LEN || read_u32(data, 0) != Some(LFH_SIG) {
        return Err(error("Not a local file header"));
    }
    let flags = read_u16(data, LFH_FLAGS_OFFSET).unwrap_or(0);
    if flags & FLAG_ENCRYPTED != 0 {
        return Err(error("Encrypted ZIP entries aren't supported"));
    }
    let name_len = usize::from(read_u16(data, LFH_NAME_LEN_OFFSET).unwrap_or(0));
    let extra_len = usize::from(read_u16(data, LFH_EXTRA_LEN_OFFSET).unwrap_or(0));
    let start = LFH_MIN_LEN + name_len + extra_len;
    let size = usize::try_from(compressed_size).map_err(|_error| error("Invalid entry size"))?;
    let payload = data
        .get(start..start + size)
        .ok_or_else(|| error("Entry data is truncated"))?;
    if method == METHOD_DEFLATE {
        return miniz_oxide::inflate::decompress_to_vec(payload)
            .map_err(|_error| error("Failed to inflate the entry"));
    }
    Ok(payload.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn eocd_missing_is_an_error() {
        assert!(find_eocd(b"not a zip").is_err());
    }

    #[test]
    fn stored_entries_pass_through() {
        let mut header = vec![0_u8; 30];
        header
            .get_mut(0..4)
            .unwrap()
            .copy_from_slice(&LFH_SIG.to_le_bytes());
        *header.get_mut(26).unwrap() = 3;
        *header.get_mut(28).unwrap() = 0;
        let mut data = header;
        data.extend_from_slice(b"abc");
        data.extend_from_slice(b"hello");
        assert_eq!(read_entry(&data, 5, METHOD_STORED).unwrap(), b"hello");
    }
}
