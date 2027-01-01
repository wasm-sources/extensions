use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
pub(crate) struct ReaderTicket {
    pub chapter: i64,
    pub nonce: String,
    pub bits: u32,
    pub url: String,
}

#[derive(Serialize)]
pub(crate) struct TicketRequest {
    pub chapter: i64,
    pub nonce: String,
    pub counter: String,
}

#[derive(Deserialize)]
pub(crate) struct TicketResponse {
    pub pages: Vec<TicketPage>,
}

#[derive(Deserialize)]
pub(crate) struct TicketPage {
    pub index: i64,
    pub url: String,
}

const TICKET_MARKER: &str = "readerTicket:";

pub(crate) fn reader_ticket_json(script: &str) -> Option<&str> {
    script
        .match_indices(TICKET_MARKER)
        .find_map(|(start, marker)| {
            let rest = script[start + marker.len()..].trim_start();
            if !rest.starts_with('{') {
                return None;
            }
            let end = rest.find('}')?;
            Some(&rest[..=end])
        })
}

pub(crate) fn solve(nonce: &str, bits: u32) -> Option<String> {
    let mut counter: u64 = 0;
    loop {
        let digest = Sha256::digest(format!("{nonce}:{counter}").as_bytes());
        if leading_zero_bits(&digest) >= bits {
            return Some(counter.to_string());
        }
        counter = counter.checked_add(1)?;
    }
}

fn leading_zero_bits(bytes: &[u8]) -> u32 {
    let mut count = 0;
    for byte in bytes {
        if *byte == 0 {
            count += 8;
        } else {
            return count + byte.leading_zeros();
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_json_is_taken_from_the_first_object_after_the_marker() {
        let script =
            r#"var a = 1; readerTicket: {"chapter":5,"nonce":"n","bits":4,"url":"/api/x"}; more"#;
        assert_eq!(
            reader_ticket_json(script),
            Some(r#"{"chapter":5,"nonce":"n","bits":4,"url":"/api/x"}"#)
        );
        assert_eq!(reader_ticket_json("nothing here"), None);
    }

    #[test]
    fn leading_zero_bits_counts_across_bytes() {
        assert_eq!(leading_zero_bits(&[0x00, 0x0f]), 12);
        assert_eq!(leading_zero_bits(&[0x80]), 0);
        assert_eq!(leading_zero_bits(&[0x00, 0x00]), 16);
    }

    #[test]
    fn solved_counter_meets_the_requested_difficulty() {
        let counter = solve("abc", 8).expect("counter");
        let digest = Sha256::digest(format!("abc:{counter}").as_bytes());
        assert!(leading_zero_bits(&digest) >= 8);
    }
}
