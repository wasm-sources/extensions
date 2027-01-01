use ext_common::api::SourceError;

pub(crate) const MAX_EOCD_SEARCH: u64 = 65_558;
const MAX_LOCAL_FILE_HEADER: u64 = 512;

const EOCD_SIG: u32 = 0x0605_4b50;
const EOCD64_SIG: u32 = 0x0606_4b50;
const CDH_SIG: u32 = 0x0201_4b50;
const LFH_SIG: u32 = 0x0403_4b50;
const EOCD_MIN_LEN: usize = 22;
const EOCD64_MIN_LEN: usize = 56;
const EOCD64_LOCATOR_LEN: usize = 20;
const CDH_MIN_LEN: usize = 46;
const LFH_MIN_LEN: usize = 30;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

const ZIP64_SENTINEL: u64 = 0xFFFF_FFFF;
const ZIP64_EXTRA_ID: u16 = 0x0001;

const FLAG_ENCRYPTED: u16 = 0x0001;
const FLAG_UTF8: u16 = 0x0800;

const UNICODE_PATH_EXTRA_ID: u16 = 0x7075;
const UNICODE_PATH_VERSION: u8 = 1;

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

const EXTRA_ID_OFFSET: usize = 0;
const EXTRA_SIZE_OFFSET: usize = 2;
const EXTRA_HEADER_LEN: usize = 4;

const UNICODE_PATH_VERSION_OFFSET: usize = 0;
const UNICODE_PATH_NAME_CRC_OFFSET: usize = 1;
const UNICODE_PATH_NAME_OFFSET: usize = 5;

pub(crate) struct Entry {
    pub name: String,
    pub method: u16,
    pub compressed_size: u64,
    pub local_header_offset: u64,
}

pub(crate) struct ZipDirectory {
    pub entries: Vec<Entry>,
}

struct Eocd {
    cd_offset: u64,
    cd_size: u64,
    record_offset: usize,
}

pub(crate) struct Location {
    pub bytes: Option<Vec<u8>>,
    pub range: (u64, u64),
    zip_start: u64,
}

fn invalid(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn u16_le(bytes: &[u8], at: usize) -> Option<u16> {
    let slice: [u8; 2] = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_le_bytes(slice))
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(slice))
}

fn u64_le(bytes: &[u8], at: usize) -> Option<u64> {
    let slice: [u8; 8] = bytes.get(at..at.checked_add(8)?)?.try_into().ok()?;
    Some(u64::from_le_bytes(slice))
}

fn find_eocd(tail: &[u8]) -> Result<Eocd, SourceError> {
    let Some(last) = tail.len().checked_sub(EOCD_MIN_LEN) else {
        return Err(invalid("End of central directory record not found"));
    };
    for i in (0..=last).rev() {
        if u32_le(tail, i) != Some(EOCD_SIG) {
            continue;
        }
        let comment_len = usize::from(u16_le(tail, i + EOCD_COMMENT_LEN_OFFSET).unwrap_or(0));
        if i + EOCD_MIN_LEN + comment_len != tail.len() {
            continue;
        }
        let mut cd_size = u64::from(u32_le(tail, i + EOCD_CD_SIZE_OFFSET).unwrap_or(0));
        let mut cd_offset = u64::from(u32_le(tail, i + EOCD_CD_START_OFFSET).unwrap_or(0));
        let mut record_offset = i;
        if cd_offset == ZIP64_SENTINEL || cd_size == ZIP64_SENTINEL {
            let end = i
                .checked_sub(EOCD64_LOCATOR_LEN)
                .ok_or_else(|| invalid("ZIP64 end of central directory record not found"))?;
            let j = find_zip64_record(tail, end)
                .ok_or_else(|| invalid("ZIP64 end of central directory record not found"))?;
            cd_size = u64_le(tail, j + EOCD64_CD_SIZE_OFFSET).unwrap_or(0);
            cd_offset = u64_le(tail, j + EOCD64_CD_START_OFFSET).unwrap_or(0);
            record_offset = j;
        }
        return Ok(Eocd {
            cd_offset,
            cd_size,
            record_offset,
        });
    }
    Err(invalid("End of central directory record not found"))
}

fn find_zip64_record(tail: &[u8], end: usize) -> Option<usize> {
    let last = end.checked_sub(EOCD64_MIN_LEN)?;
    (0..=last).rev().find(|j| zip64_ends_at(tail, *j, end))
}

fn zip64_ends_at(tail: &[u8], j: usize, end: usize) -> bool {
    if u32_le(tail, j) != Some(EOCD64_SIG) {
        return false;
    }
    let Some(size) = u64_le(tail, j + EOCD64_RECORD_SIZE_OFFSET) else {
        return false;
    };
    let start = u64::try_from(j + EOCD64_RECORD_SIZE_OFFSET).unwrap_or(u64::MAX);
    start.saturating_add(8).saturating_add(size) == u64::try_from(end).unwrap_or(u64::MAX)
}

fn usize_of(value: u64) -> Option<usize> {
    usize::try_from(value).ok()
}

pub(crate) fn locate_central_directory(
    tail: &[u8],
    total_size: u64,
) -> Result<Location, SourceError> {
    let tail_start = total_size.saturating_sub(u64::try_from(tail.len()).unwrap_or(0));
    let eocd = find_eocd(tail)?;

    let tail_start_i = i128::from(tail_start);
    let cd_size_i = i128::from(eocd.cd_size);
    let cd_offset_i = i128::from(eocd.cd_offset);
    let zip_start =
        tail_start_i + i128::try_from(eocd.record_offset).unwrap_or(0) - cd_size_i - cd_offset_i;
    let cd_within_tail = i128::try_from(eocd.record_offset).unwrap_or(0) - cd_size_i;

    let bytes = if cd_within_tail >= 0 {
        let from = usize::try_from(cd_within_tail).unwrap_or(0);
        let size = usize_of(eocd.cd_size).unwrap_or(0);
        tail.get(from..from.saturating_add(size))
            .map(<[u8]>::to_vec)
    } else {
        None
    };

    let zip_start = u64::try_from(zip_start).unwrap_or(0);
    let cd_start = zip_start + eocd.cd_offset;
    Ok(Location {
        bytes,
        range: (cd_start, cd_start.saturating_add(eocd.cd_size)),
        zip_start,
    })
}

impl Location {
    pub(crate) fn parse(self, cd: &[u8]) -> Result<ZipDirectory, SourceError> {
        let mut entries = parse_central_directory(cd)?;
        if self.zip_start != 0 {
            for entry in &mut entries {
                entry.local_header_offset += self.zip_start;
            }
        }
        Ok(ZipDirectory { entries })
    }
}

pub(crate) fn parse_central_directory(cd: &[u8]) -> Result<Vec<Entry>, SourceError> {
    let mut entries = Vec::new();
    let mut p = 0;
    while p + CDH_MIN_LEN <= cd.len() && u32_le(cd, p) == Some(CDH_SIG) {
        let flags = u16_le(cd, p + CDH_FLAGS_OFFSET).unwrap_or(0);
        let name_len = usize::from(u16_le(cd, p + CDH_NAME_LEN_OFFSET).unwrap_or(0));
        let extra_len = usize::from(u16_le(cd, p + CDH_EXTRA_LEN_OFFSET).unwrap_or(0));
        let comment_len = usize::from(u16_le(cd, p + CDH_COMMENT_LEN_OFFSET).unwrap_or(0));
        let name_start = p + CDH_MIN_LEN;
        let header_end = name_start + name_len + extra_len + comment_len;
        if header_end > cd.len() {
            return Err(invalid("Truncated central directory"));
        }
        let stored_name = cd
            .get(name_start..name_start + name_len)
            .ok_or_else(|| SourceError::Other("invalid cd index".to_owned()))?;
        let extra = cd
            .get(name_start + name_len..name_start + name_len + extra_len)
            .ok_or_else(|| SourceError::Other("invalid cd index".to_owned()))?;

        let mut compressed_size =
            u64::from(u32_le(cd, p + CDH_COMPRESSED_SIZE_OFFSET).unwrap_or(0));
        let uncompressed_size =
            u64::from(u32_le(cd, p + CDH_UNCOMPRESSED_SIZE_OFFSET).unwrap_or(0));
        let mut local_header_offset =
            u64::from(u32_le(cd, p + CDH_LOCAL_HEADER_START_OFFSET).unwrap_or(0));

        if (compressed_size == ZIP64_SENTINEL
            || local_header_offset == ZIP64_SENTINEL
            || uncompressed_size == ZIP64_SENTINEL)
            && let Some(zip64) = extra_field(extra, ZIP64_EXTRA_ID)
        {
            let mut z = 0;
            if uncompressed_size == ZIP64_SENTINEL {
                z += 8;
            }
            if compressed_size == ZIP64_SENTINEL {
                compressed_size = u64_le(zip64, z).unwrap_or(0);
                z += 8;
            }
            if local_header_offset == ZIP64_SENTINEL {
                local_header_offset = u64_le(zip64, z).unwrap_or(0);
            }
        }

        let name = if flags & FLAG_UTF8 != 0 {
            String::from_utf8_lossy(stored_name).into_owned()
        } else {
            extra_field(extra, UNICODE_PATH_EXTRA_ID)
                .and_then(|field| unicode_path(field, stored_name))
                .unwrap_or_else(|| String::from_utf8_lossy(stored_name).into_owned())
        };

        entries.push(Entry {
            name,
            method: u16_le(cd, p + CDH_METHOD_OFFSET).unwrap_or(0),
            compressed_size,
            local_header_offset,
        });
        p = header_end;
    }
    Ok(entries)
}

fn extra_field(extra: &[u8], id: u16) -> Option<&[u8]> {
    let mut p = 0;
    while p + EXTRA_HEADER_LEN <= extra.len() {
        let data_start = p + EXTRA_HEADER_LEN;
        let data_end = data_start + usize::from(u16_le(extra, p + EXTRA_SIZE_OFFSET)?);
        if data_end > extra.len() {
            return None;
        }
        if u16_le(extra, p + EXTRA_ID_OFFSET) == Some(id) {
            return extra.get(data_start..data_end);
        }
        p = data_end;
    }
    None
}

fn unicode_path(field: &[u8], stored_name: &[u8]) -> Option<String> {
    if field.len() < UNICODE_PATH_NAME_OFFSET
        || *field.get(UNICODE_PATH_VERSION_OFFSET)? != UNICODE_PATH_VERSION
    {
        return None;
    }
    if u64::from(u32_le(field, UNICODE_PATH_NAME_CRC_OFFSET)?) != u64::from(crc32(stored_name)) {
        return None;
    }
    Some(String::from_utf8_lossy(field.get(UNICODE_PATH_NAME_OFFSET..)?).into_owned())
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                0xEDB8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

pub(crate) fn data_range(local_header_offset: u64, compressed_size: u64) -> (u64, u64) {
    (
        local_header_offset,
        local_header_offset + MAX_LOCAL_FILE_HEADER + compressed_size,
    )
}

pub(crate) fn read_entry(
    body: &[u8],
    compressed_size: u64,
    method: u16,
) -> Result<Vec<u8>, SourceError> {
    if method != METHOD_STORED && method != METHOD_DEFLATE {
        return Err(invalid("Unsupported ZIP method"));
    }
    if body.len() < LFH_MIN_LEN || u32_le(body, 0) != Some(LFH_SIG) {
        return Err(invalid("Not a local file header"));
    }
    if u16_le(body, LFH_FLAGS_OFFSET).unwrap_or(0) & FLAG_ENCRYPTED != 0 {
        return Err(invalid("Encrypted ZIP entries aren't supported"));
    }
    let name_len = usize::from(u16_le(body, LFH_NAME_LEN_OFFSET).unwrap_or(0));
    let extra_len = usize::from(u16_le(body, LFH_EXTRA_LEN_OFFSET).unwrap_or(0));
    let start = LFH_MIN_LEN + name_len + extra_len;
    let size = usize_of(compressed_size).unwrap_or(0);
    let payload = body
        .get(start..start.saturating_add(size))
        .ok_or_else(|| invalid("Source ended early"))?;
    if method == METHOD_DEFLATE {
        miniz_oxide::inflate::decompress_to_vec(payload)
            .map_err(|error| invalid(&format!("{error:?}")))
    } else {
        Ok(payload.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_cd(entries: &[(&str, u16, u32, u32)]) -> Vec<u8> {
        let mut cd = Vec::new();
        for (name, method, compressed_size, offset) in entries {
            let mut header = vec![0u8; CDH_MIN_LEN];
            header
                .get_mut(0..4)
                .unwrap()
                .copy_from_slice(&CDH_SIG.to_le_bytes());
            header
                .get_mut(CDH_METHOD_OFFSET..CDH_METHOD_OFFSET + 2)
                .unwrap()
                .copy_from_slice(&method.to_le_bytes());
            header
                .get_mut(CDH_COMPRESSED_SIZE_OFFSET..CDH_COMPRESSED_SIZE_OFFSET + 4)
                .unwrap()
                .copy_from_slice(&compressed_size.to_le_bytes());
            header
                .get_mut(CDH_UNCOMPRESSED_SIZE_OFFSET..CDH_UNCOMPRESSED_SIZE_OFFSET + 4)
                .unwrap()
                .copy_from_slice(&compressed_size.to_le_bytes());
            header
                .get_mut(CDH_NAME_LEN_OFFSET..CDH_NAME_LEN_OFFSET + 2)
                .unwrap()
                .copy_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
            header
                .get_mut(CDH_LOCAL_HEADER_START_OFFSET..CDH_LOCAL_HEADER_START_OFFSET + 4)
                .unwrap()
                .copy_from_slice(&offset.to_le_bytes());
            cd.extend_from_slice(&header);
            cd.extend_from_slice(name.as_bytes());
        }
        cd
    }

    fn build_eocd(cd_size: u32, cd_offset: u32) -> Vec<u8> {
        let mut record = vec![0u8; EOCD_MIN_LEN];
        record
            .get_mut(0..4)
            .unwrap()
            .copy_from_slice(&EOCD_SIG.to_le_bytes());
        record
            .get_mut(EOCD_CD_SIZE_OFFSET..EOCD_CD_SIZE_OFFSET + 4)
            .unwrap()
            .copy_from_slice(&cd_size.to_le_bytes());
        record
            .get_mut(EOCD_CD_START_OFFSET..EOCD_CD_START_OFFSET + 4)
            .unwrap()
            .copy_from_slice(&cd_offset.to_le_bytes());
        record
    }

    #[test]
    fn central_directory_entries_carry_absolute_offsets() {
        let cd = build_cd(&[
            ("2_001.jpg", METHOD_DEFLATE, 1_273_521, 0),
            ("2_002.jpg", METHOD_DEFLATE, 1_357_976, 1_273_588),
        ]);
        let eocd = build_eocd(u32::try_from(cd.len()).unwrap(), 0);
        let tail = [cd.as_slice(), eocd.as_slice()].concat();
        let location = locate_central_directory(&tail, u64::try_from(tail.len()).unwrap()).unwrap();
        let directory = location.parse(&cd).unwrap();
        assert_eq!(directory.entries.len(), 2);
        assert_eq!(directory.entries.get(1).unwrap().name, "2_002.jpg");
        assert_eq!(directory.entries.get(1).unwrap().compressed_size, 1_357_976);
        assert_eq!(
            directory.entries.get(1).unwrap().local_header_offset,
            1_273_588
        );
    }

    #[test]
    fn a_tail_without_an_end_record_is_an_error() {
        assert!(locate_central_directory(&[0u8; 32], 32).is_err());
    }

    #[test]
    fn stored_entries_are_read_past_the_local_header() {
        let payload = b"hello";
        let mut body = vec![0u8; LFH_MIN_LEN];
        body.get_mut(0..4)
            .unwrap()
            .copy_from_slice(&LFH_SIG.to_le_bytes());
        body.get_mut(LFH_NAME_LEN_OFFSET..LFH_NAME_LEN_OFFSET + 2)
            .unwrap()
            .copy_from_slice(&u16::try_from(5).unwrap().to_le_bytes());
        body.extend_from_slice(b"a.jpg");
        body.extend_from_slice(payload);
        let read = read_entry(&body, u64::try_from(payload.len()).unwrap(), METHOD_STORED).unwrap();
        assert_eq!(read, payload);
    }

    #[test]
    fn deflated_entries_are_inflated() {
        let payload = miniz_oxide::deflate::compress_to_vec(b"{\"a\":1}", 6);
        let mut body = vec![0u8; LFH_MIN_LEN];
        body.get_mut(0..4)
            .unwrap()
            .copy_from_slice(&LFH_SIG.to_le_bytes());
        body.extend_from_slice(&payload);
        let read =
            read_entry(&body, u64::try_from(payload.len()).unwrap(), METHOD_DEFLATE).unwrap();
        assert_eq!(read, b"{\"a\":1}");
    }

    #[test]
    fn crc32_matches_the_ieee_polynomial() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
