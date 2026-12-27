use crate::checksum::crc32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedSong {
    pub id: String,
    pub seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartyWhere {
    Waiting {
        in_ms: i64,
    },
    On {
        index: usize,
        position_ms: i64,
        left_ms: i64,
    },
    Over,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyPlan {
    pub start_ms: i64,
    pub songs: Vec<PlannedSong>,
}

impl PartyPlan {
    pub const MIN_SONGS: usize = 2;
    pub const MAX_SONGS: usize = 50;
    pub const MAX_SECONDS: u32 = u16::MAX as u32;

    pub fn length_ms(&self) -> i64 {
        self.songs.iter().fold(0_i64, |length, song| {
            length.saturating_add(i64::from(song.seconds).saturating_mul(1_000))
        })
    }

    pub fn end_ms(&self) -> i64 {
        self.start_ms.saturating_add(self.length_ms())
    }

    pub fn where_at(&self, now_ms: i64) -> PartyWhere {
        let elapsed = now_ms.saturating_sub(self.start_ms);
        if elapsed < 0 {
            return PartyWhere::Waiting {
                in_ms: elapsed.saturating_neg(),
            };
        }

        if elapsed >= self.length_ms() {
            return PartyWhere::Over;
        }

        let mut starts_at = 0_i64;
        for (index, song) in self.songs.iter().enumerate() {
            let duration = i64::from(song.seconds).saturating_mul(1_000);
            let ends_at = starts_at.saturating_add(duration);
            if elapsed < ends_at {
                return PartyWhere::On {
                    index,
                    position_ms: elapsed - starts_at,
                    left_ms: ends_at - elapsed,
                };
            }
            starts_at = ends_at;
        }

        PartyWhere::Over
    }

    pub fn pack(&self) -> Option<String> {
        if !(Self::MIN_SONGS..=Self::MAX_SONGS).contains(&self.songs.len())
            || self.start_ms < 0
            || self.start_ms % 1_000 != 0
        {
            return None;
        }
        let start = u64::try_from(self.start_ms / 1_000).ok()?;
        if start > 0xff_ffff_ffff {
            return None;
        }
        let mut bytes = Vec::with_capacity(11 + 10 * self.songs.len());
        bytes.push(1);
        bytes.push((start >> 32) as u8);
        bytes.extend_from_slice(&(start as u32).to_be_bytes());
        bytes.push(self.songs.len() as u8);
        for song in &self.songs {
            if !(1..=Self::MAX_SECONDS).contains(&song.seconds) {
                return None;
            }
            bytes.extend_from_slice(&youtube_id_bits(&song.id)?.to_be_bytes());
            bytes.extend_from_slice(&(song.seconds as u16).to_be_bytes());
        }
        let checksum = crc32(&bytes);
        bytes.extend_from_slice(&checksum.to_be_bytes());
        Some(base64_url_encode(&bytes))
    }

    pub fn read_packed(packed: &str, now_ms: i64) -> Option<Self> {
        if packed.len() > ((11 + 10 * Self::MAX_SONGS) * 4 / 3 + 2) {
            return None;
        }
        let bytes = base64_url_decode(packed)?;
        if bytes.len() < 11 || bytes[0] != 1 {
            return None;
        }
        let start_seconds = (u64::from(bytes[1]) << 32)
            | u64::from(u32::from_be_bytes(bytes.get(2..6)?.try_into().ok()?));
        let count = usize::from(bytes[6]);
        if !(Self::MIN_SONGS..=Self::MAX_SONGS).contains(&count) || bytes.len() != 11 + 10 * count {
            return None;
        }
        let checksum_at = bytes.len() - 4;
        let expected_checksum = u32::from_be_bytes(bytes[checksum_at..].try_into().ok()?);
        if crc32(&bytes[..checksum_at]) != expected_checksum {
            return None;
        }

        const FIRST_START_S: u64 = 1_796_083_200;
        const MAX_AHEAD_MS: i64 = 366 * 24 * 60 * 60 * 1_000;
        if start_seconds < FIRST_START_S {
            return None;
        }
        let start_ms = i64::try_from(start_seconds.checked_mul(1_000)?).ok()?;
        if start_ms.saturating_sub(now_ms) > MAX_AHEAD_MS {
            return None;
        }

        let mut songs = Vec::with_capacity(count);
        let mut cursor = 7;
        for _ in 0..count {
            let bits = u64::from_be_bytes(bytes.get(cursor..cursor + 8)?.try_into().ok()?);
            let seconds = u16::from_be_bytes(bytes.get(cursor + 8..cursor + 10)?.try_into().ok()?);
            if seconds == 0 {
                return None;
            }
            songs.push(PlannedSong {
                id: youtube_id(bits),
                seconds: u32::from(seconds),
            });
            cursor += 10;
        }
        Some(Self { start_ms, songs })
    }
}

pub struct PartyLinkFound {
    pub plan: Option<PartyPlan>,
}

pub struct PartyLink;

impl PartyLink {
    pub const MAX_TEXT: usize = 20_000;
    const MARK: &str = "prism-party";

    pub fn of(plan: &PartyPlan) -> Option<String> {
        let packed = plan.pack()?;
        Some(format!(
            "https://music.youtube.com/watch?v={}#{}={packed}",
            plan.songs.first()?.id,
            Self::MARK
        ))
    }

    pub fn find_in(text: Option<&str>, now_ms: i64) -> Option<PartyLinkFound> {
        let text = text?.chars().take(Self::MAX_TEXT).collect::<String>();
        let bytes = text.as_bytes();
        let mut search_from = 0;

        while search_from < bytes.len() {
            let (start, scheme_len) = find_scheme(bytes, search_from)?;
            let authority_start = start + scheme_len;
            let Some(slash) = bytes[authority_start..]
                .iter()
                .position(|byte| *byte == b'/')
                .map(|offset| authority_start + offset)
            else {
                search_from = authority_start;
                continue;
            };
            let host = std::str::from_utf8(&bytes[authority_start..slash]).ok()?;
            if is_youtube_host(host) {
                if let Some(packed) = find_party_payload(bytes, slash + 1) {
                    return Some(PartyLinkFound {
                        plan: PartyPlan::read_packed(packed, now_ms),
                    });
                }
            }
            search_from = authority_start;
        }
        None
    }
}

fn find_scheme(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    let remaining = bytes.get(from..)?;
    for (offset, byte) in remaining.iter().enumerate() {
        if *byte != b'h' && *byte != b'H' {
            continue;
        }
        let start = from + offset;
        if starts_ascii_case(bytes, start, b"https://") {
            return Some((start, 8));
        }
        if starts_ascii_case(bytes, start, b"http://") {
            return Some((start, 7));
        }
    }
    None
}

fn find_party_payload(bytes: &[u8], mut pos: usize) -> Option<&str> {
    while pos < bytes.len() {
        if starts_ascii_case(bytes, pos, b"#prism-party") {
            pos += 1 + PartyLink::MARK.len();
        } else if starts_ascii_case(bytes, pos, b"%23prism-party") {
            pos += 3 + PartyLink::MARK.len();
        } else {
            let width = match bytes[pos] {
                0x00..=0x7f => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => return None,
            };
            let character = std::str::from_utf8(bytes.get(pos..pos + width)?)
                .ok()?
                .chars()
                .next()?;
            if character.is_whitespace() || character == '#' {
                return None;
            }
            pos += character.len_utf8();
            continue;
        }

        if starts_ascii_case(bytes, pos, b"=") {
            pos += 1;
        } else if starts_ascii_case(bytes, pos, b"%3d") {
            pos += 3;
        } else {
            return None;
        }
        let payload_start = pos;
        while pos < bytes.len() && is_base64_url_byte(bytes[pos]) {
            pos += 1;
        }
        return std::str::from_utf8(bytes.get(payload_start..pos)?).ok();
    }
    None
}

fn starts_ascii_case(bytes: &[u8], offset: usize, expected: &[u8]) -> bool {
    bytes
        .get(offset..offset.saturating_add(expected.len()))
        .is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
}

fn is_base64_url_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

fn is_youtube_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    if host.is_empty()
        || !host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
    {
        return false;
    }
    ["youtube.com", "youtu.be"].iter().any(|domain| {
        host == *domain
            || host
                .strip_suffix(&format!(".{domain}"))
                .is_some_and(|prefix| !prefix.is_empty())
    })
}

fn youtube_id_bits(id: &str) -> Option<u64> {
    if id.len() != 11 {
        return None;
    }
    let bytes = base64_url_decode(id)?;
    let bits = u64::from_be_bytes(bytes.try_into().ok()?);
    (youtube_id(bits) == id).then_some(bits)
}

fn youtube_id(bits: u64) -> String {
    base64_url_encode(&bits.to_be_bytes())
}

fn base64_url_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        encoded.push(char::from(ALPHABET[((value >> 18) & 63) as usize]));
        encoded.push(char::from(ALPHABET[((value >> 12) & 63) as usize]));
        if chunk.len() > 1 {
            encoded.push(char::from(ALPHABET[((value >> 6) & 63) as usize]));
        }
        if chunk.len() > 2 {
            encoded.push(char::from(ALPHABET[(value & 63) as usize]));
        }
    }
    encoded
}

fn base64_url_decode(encoded: &str) -> Option<Vec<u8>> {
    if encoded.len() % 4 == 1 {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len() * 3 / 4);
    let mut buffer = 0_u32;
    let mut bits = 0_u8;
    for byte in encoded.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
        }
    }
    if bits > 0 && buffer & ((1 << bits) - 1) != 0 {
        return None;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> PartyPlan {
        PartyPlan {
            start_ms: 1_800_000_000_000,
            songs: vec![
                PlannedSong {
                    id: "first".to_owned(),
                    seconds: 100,
                },
                PlannedSong {
                    id: "second".to_owned(),
                    seconds: 1,
                },
                PlannedSong {
                    id: "third".to_owned(),
                    seconds: 60,
                },
            ],
        }
    }

    #[test]
    fn party_clock_reports_waiting_and_song_boundaries() {
        let plan = plan();
        let start = plan.start_ms;

        assert_eq!(
            plan.where_at(start - 300_000),
            PartyWhere::Waiting { in_ms: 300_000 }
        );
        assert_eq!(plan.where_at(start - 1), PartyWhere::Waiting { in_ms: 1 });
        assert_eq!(
            plan.where_at(start),
            PartyWhere::On {
                index: 0,
                position_ms: 0,
                left_ms: 100_000
            }
        );
        assert_eq!(
            plan.where_at(start + 99_999),
            PartyWhere::On {
                index: 0,
                position_ms: 99_999,
                left_ms: 1
            }
        );
        assert_eq!(
            plan.where_at(start + 100_000),
            PartyWhere::On {
                index: 1,
                position_ms: 0,
                left_ms: 1_000
            }
        );
        assert_eq!(
            plan.where_at(start + 101_000),
            PartyWhere::On {
                index: 2,
                position_ms: 0,
                left_ms: 60_000
            }
        );
        assert_eq!(
            plan.where_at(start + 160_999),
            PartyWhere::On {
                index: 2,
                position_ms: 59_999,
                left_ms: 1
            }
        );
        assert_eq!(plan.where_at(start + 161_000), PartyWhere::Over);
    }

    #[test]
    fn party_plan_length_and_end_are_derived_from_song_durations() {
        let plan = plan();
        assert_eq!(plan.length_ms(), 161_000);
        assert_eq!(plan.end_ms(), plan.start_ms + 161_000);
    }

    #[test]
    fn empty_plan_is_over_at_its_start() {
        let plan = PartyPlan {
            start_ms: 10,
            songs: Vec::new(),
        };
        assert_eq!(plan.where_at(9), PartyWhere::Waiting { in_ms: 1 });
        assert_eq!(plan.where_at(10), PartyWhere::Over);
    }

    #[test]
    fn party_link_encoding_matches_the_kotlin_wire_format() {
        let plan = PartyPlan {
            start_ms: 1_800_000_000_000,
            songs: vec![
                PlannedSong {
                    id: "AAAAAAAAAAA".to_owned(),
                    seconds: 1,
                },
                PlannedSong {
                    id: "__________8".to_owned(),
                    seconds: u16::MAX.into(),
                },
            ],
        };
        let packed = plan.pack().unwrap();
        assert_eq!(packed, "AQBrSdIAAgAAAAAAAAAAAAH_____________OHlhfQ");
        assert_eq!(
            PartyPlan::read_packed(&packed, 1_800_000_000_000),
            Some(plan)
        );
    }

    #[test]
    fn party_link_rejects_invalid_lengths_checksums_and_times() {
        let plan = PartyPlan {
            start_ms: 1_800_000_000_000,
            songs: vec![
                PlannedSong {
                    id: "AAAAAAAAAAA".to_owned(),
                    seconds: 30,
                },
                PlannedSong {
                    id: "__________8".to_owned(),
                    seconds: 60,
                },
            ],
        };
        let packed = plan.pack().unwrap();
        assert!(PartyPlan::read_packed("", plan.start_ms).is_none());
        assert!(PartyPlan::read_packed(&packed[..packed.len() - 1], plan.start_ms).is_none());
        let mut corrupted = base64_url_decode(&packed).unwrap();
        corrupted[7] ^= 1;
        assert!(PartyPlan::read_packed(&base64_url_encode(&corrupted), plan.start_ms).is_none());
        assert!(PartyPlan::read_packed(&packed, 0).is_none());

        let invalid_id = PartyPlan {
            songs: vec![
                PlannedSong {
                    id: "short".to_owned(),
                    seconds: 30,
                },
                plan.songs[1].clone(),
            ],
            ..plan
        };
        assert!(invalid_id.pack().is_none());
    }

    #[test]
    fn party_links_are_extracted_from_supported_urls_and_messages() {
        let plan = PartyPlan {
            start_ms: 1_800_000_000_000,
            songs: vec![
                PlannedSong {
                    id: "AAAAAAAAAAA".to_owned(),
                    seconds: 30,
                },
                PlannedSong {
                    id: "__________8".to_owned(),
                    seconds: 60,
                },
            ],
        };
        let link = PartyLink::of(&plan).unwrap();
        assert!(link.starts_with("https://music.youtube.com/watch?v=AAAAAAAAAAA#prism-party="));
        assert_eq!(
            PartyLink::find_in(Some(&link), plan.start_ms).unwrap().plan,
            Some(plan.clone())
        );
        assert_eq!(
            PartyLink::find_in(Some(&format!("Join me: ({link})")), plan.start_ms)
                .unwrap()
                .plan,
            Some(plan.clone())
        );
        let escaped = link
            .replace('#', "%23")
            .replace("prism-party=", "prism-party%3D");
        assert_eq!(
            PartyLink::find_in(Some(&escaped), plan.start_ms)
                .unwrap()
                .plan,
            Some(plan.clone())
        );
        assert_eq!(
            PartyLink::find_in(
                Some(&link.replace("music.youtube.com", "www.youtube.com")),
                plan.start_ms
            )
            .unwrap()
            .plan,
            Some(plan)
        );
    }

    #[test]
    fn party_link_extraction_rejects_other_hosts_and_bounds_hostile_text() {
        let link = "https://music.youtube.com/watch?v=AAAAAAAAAAA#prism-party=";
        for host in [
            "example.com",
            "evilyoutube.com",
            "youtube.com.example.com",
            "youtube.com:443",
            "bad..youtube.com",
        ] {
            assert!(PartyLink::find_in(
                Some(&link.replace("music.youtube.com", host)),
                1_800_000_000_000
            )
            .is_none());
        }
        assert!(PartyLink::find_in(None, 1_800_000_000_000).is_none());
        assert!(PartyLink::find_in(Some(""), 1_800_000_000_000).is_none());
        assert!(PartyLink::find_in(
            Some(&"https://music.youtube.com/".repeat(100_000)),
            1_800_000_000_000
        )
        .is_none());
    }
}
