use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

#[derive(uniffi::Record)]
pub struct PartySong {
    pub id: String,
    pub seconds: u32,
}

#[derive(uniffi::Record)]
pub struct PartyDetails {
    pub start_ms: i64,
    pub length_ms: i64,
    pub end_ms: i64,
    pub songs: Vec<PartySong>,
}

#[derive(uniffi::Record)]
pub struct PartyLinkResult {
    pub plan: Option<PartyDetails>,
}

#[derive(uniffi::Record)]
pub struct PartyPosition {
    pub state: String,
    pub index: Option<u32>,
    pub position_ms: Option<i64>,
    pub left_ms: Option<i64>,
    pub in_ms: Option<i64>,
}

#[derive(Clone, uniffi::Record)]
pub struct HybridStamp {
    pub wall: i64,
    pub counter: i32,
    pub device: String,
}

#[derive(Clone, uniffi::Record)]
pub struct SyncChange {
    pub seq: i64,
    pub kind: String,
    pub id: String,
    pub stamp: HybridStamp,
    pub value: Option<String>,
}

#[derive(uniffi::Record)]
pub struct SyncHead {
    pub seq: i64,
    pub stamp: HybridStamp,
    pub digest: String,
}

#[derive(uniffi::Record)]
pub struct SyncBatchInput {
    pub device: String,
    pub changes: Vec<SyncChange>,
    pub seen: HashMap<String, i64>,
    pub protocol: i32,
    pub answers: Option<String>,
    pub more: bool,
    pub your_head: Option<SyncHead>,
}

#[derive(uniffi::Record)]
pub struct SyncBatchLimits {
    pub max_batch_changes: u32,
    pub max_devices: u32,
    pub max_retired: u32,
    pub max_peer_key_utf16_units: u32,
    pub max_page_bytes: u32,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum SyncBatchRefusal {
    #[error("sync batch uses a newer protocol")]
    NewerProtocol,
    #[error("sync batch uses an older protocol")]
    OlderProtocol,
    #[error("sync batch does not answer a recent hello")]
    NotAnswered,
    #[error("sync batch contains too many changes")]
    TooManyChanges,
    #[error("sync batch contains too many devices")]
    TooManyDevices,
    #[error("sync batch has an invalid device id")]
    BadDeviceId,
    #[error("sync batch has an invalid peer key")]
    BadPeerKey,
    #[error("sync batch exceeds the incoming byte limit")]
    PageTooLarge,
}

#[derive(uniffi::Object)]
pub struct HybridClock {
    inner: prism_core::sync::HybridClock,
}

#[uniffi::export]
impl HybridClock {
    #[uniffi::constructor]
    pub fn new(device: String) -> Arc<Self> {
        Arc::new(Self {
            inner: prism_core::sync::HybridClock::new(device),
        })
    }

    pub fn last(&self) -> HybridStamp {
        ffi_stamp(self.inner.last())
    }

    pub fn tick(&self) -> HybridStamp {
        ffi_stamp(self.inner.tick())
    }

    pub fn tick_after(&self, after: Option<HybridStamp>) -> HybridStamp {
        let after = after.as_ref().map(core_stamp);
        ffi_stamp(self.inner.tick_after(after.as_ref()))
    }

    pub fn receive(&self, remote: HybridStamp) {
        self.inner.receive(&core_stamp(&remote));
    }

    pub fn restore(&self, saved: HybridStamp) {
        self.inner.restore(&core_stamp(&saved));
    }
}

fn core_stamp(stamp: &HybridStamp) -> prism_core::sync::Stamp {
    prism_core::sync::Stamp {
        wall: stamp.wall,
        counter: stamp.counter,
        device: stamp.device.clone(),
    }
}

fn ffi_stamp(stamp: prism_core::sync::Stamp) -> HybridStamp {
    HybridStamp {
        wall: stamp.wall,
        counter: stamp.counter,
        device: stamp.device,
    }
}

fn core_change(change: SyncChange) -> prism_core::sync::Change {
    prism_core::sync::Change {
        seq: change.seq,
        kind: change.kind,
        id: change.id,
        stamp: core_stamp(&change.stamp),
        value: change.value,
    }
}

fn core_head(head: SyncHead) -> prism_core::sync::Head {
    prism_core::sync::Head {
        seq: head.seq,
        stamp: core_stamp(&head.stamp),
        digest: head.digest,
    }
}

fn core_batch(batch: SyncBatchInput) -> prism_core::sync::SyncBatch {
    prism_core::sync::SyncBatch {
        device: batch.device,
        changes: batch.changes.into_iter().map(core_change).collect(),
        seen: batch.seen.into_iter().collect(),
        protocol: batch.protocol,
        answers: batch.answers,
        more: batch.more,
        your_head: batch.your_head.map(core_head),
    }
}

#[uniffi::export]
pub fn sync_change_wins(incoming: SyncChange, current: Option<SyncChange>) -> bool {
    let incoming = core_change(incoming);
    let current = current.map(core_change);
    prism_core::sync::change_wins(&incoming, current.as_ref())
}

#[uniffi::export]
pub fn join_version_vectors(
    left: HashMap<String, i64>,
    right: HashMap<String, i64>,
) -> HashMap<String, i64> {
    let left = left.into_iter().collect::<BTreeMap<_, _>>();
    let right = right.into_iter().collect::<BTreeMap<_, _>>();
    prism_core::sync::join_version_vectors(&left, &right)
        .into_iter()
        .collect()
}

#[uniffi::export]
pub fn sync_hello_fingerprint(
    device: String,
    seen: HashMap<String, i64>,
    protocol: i32,
    retired: HashMap<String, String>,
) -> String {
    prism_core::sync::SyncHello {
        device,
        seen: seen.into_iter().collect(),
        protocol,
        retired: retired.into_iter().collect(),
    }
    .fingerprint()
}

#[uniffi::export]
pub fn sync_head(change: SyncChange) -> SyncHead {
    let head = prism_core::sync::Head::of(&core_change(change));
    SyncHead {
        seq: head.seq,
        stamp: ffi_stamp(head.stamp),
        digest: head.digest,
    }
}

#[uniffi::export]
pub fn default_sync_batch_limits() -> SyncBatchLimits {
    let limits = prism_core::sync::SyncBatchLimits::default();
    SyncBatchLimits {
        max_batch_changes: limits.max_batch_changes as u32,
        max_devices: limits.max_devices as u32,
        max_retired: limits.max_retired as u32,
        max_peer_key_utf16_units: limits.max_peer_key_utf16_units as u32,
        max_page_bytes: limits.max_page_bytes as u32,
    }
}

#[uniffi::export]
pub fn validate_sync_batch(
    batch: SyncBatchInput,
    peer_key: String,
    recent_hellos: Vec<String>,
    limits: SyncBatchLimits,
) -> Result<(), SyncBatchRefusal> {
    let limits = prism_core::sync::SyncBatchLimits {
        max_batch_changes: limits.max_batch_changes as usize,
        max_devices: limits.max_devices as usize,
        max_retired: limits.max_retired as usize,
        max_peer_key_utf16_units: limits.max_peer_key_utf16_units as usize,
        max_page_bytes: u64::from(limits.max_page_bytes),
    };
    prism_core::sync::validate_sync_batch(
        &core_batch(batch),
        &peer_key,
        &recent_hellos.into_iter().collect(),
        limits,
    )
    .map_err(|error| match error {
        prism_core::sync::SyncBatchValidationError::NewerProtocol(_) => {
            SyncBatchRefusal::NewerProtocol
        }
        prism_core::sync::SyncBatchValidationError::OlderProtocol(_) => {
            SyncBatchRefusal::OlderProtocol
        }
        prism_core::sync::SyncBatchValidationError::NotAnswered => SyncBatchRefusal::NotAnswered,
        prism_core::sync::SyncBatchValidationError::TooManyChanges => {
            SyncBatchRefusal::TooManyChanges
        }
        prism_core::sync::SyncBatchValidationError::TooManyDevices => {
            SyncBatchRefusal::TooManyDevices
        }
        prism_core::sync::SyncBatchValidationError::BadDeviceId => SyncBatchRefusal::BadDeviceId,
        prism_core::sync::SyncBatchValidationError::BadPeerKey => SyncBatchRefusal::BadPeerKey,
        prism_core::sync::SyncBatchValidationError::PageTooLarge => SyncBatchRefusal::PageTooLarge,
    })
}

#[uniffi::export]
pub fn sync_change_well_formed(change: SyncChange, now_ms: i64, max_future_ms: i64) -> bool {
    prism_core::sync::well_formed_sync_change(&core_change(change), now_ms, max_future_ms)
}

fn core_plan(start_ms: i64, songs: Vec<PartySong>) -> prism_core::party::PartyPlan {
    prism_core::party::PartyPlan {
        start_ms,
        songs: songs
            .into_iter()
            .map(|song| prism_core::party::PlannedSong {
                id: song.id,
                seconds: song.seconds,
            })
            .collect(),
    }
}

fn party_details(plan: prism_core::party::PartyPlan) -> PartyDetails {
    PartyDetails {
        start_ms: plan.start_ms,
        length_ms: plan.length_ms(),
        end_ms: plan.end_ms(),
        songs: plan
            .songs
            .into_iter()
            .map(|song| PartySong {
                id: song.id,
                seconds: song.seconds,
            })
            .collect(),
    }
}

#[uniffi::export]
pub fn create_party_link(start_ms: i64, songs: Vec<PartySong>) -> Option<String> {
    prism_core::party::PartyLink::of(&core_plan(start_ms, songs))
}

#[uniffi::export]
pub fn find_party_link(text: Option<String>, now_ms: i64) -> Option<PartyLinkResult> {
    prism_core::party::PartyLink::find_in(text.as_deref(), now_ms).map(|found| PartyLinkResult {
        plan: found.plan.map(party_details),
    })
}

#[uniffi::export]
pub fn party_position(start_ms: i64, songs: Vec<PartySong>, now_ms: i64) -> PartyPosition {
    let plan = core_plan(start_ms, songs);
    match plan.where_at(now_ms) {
        prism_core::party::PartyWhere::Waiting { in_ms } => PartyPosition {
            state: "waiting".to_owned(),
            index: None,
            position_ms: None,
            left_ms: None,
            in_ms: Some(in_ms),
        },
        prism_core::party::PartyWhere::On {
            index,
            position_ms,
            left_ms,
        } => PartyPosition {
            state: "on".to_owned(),
            index: u32::try_from(index).ok(),
            position_ms: Some(position_ms),
            left_ms: Some(left_ms),
            in_ms: None,
        },
        prism_core::party::PartyWhere::Over => PartyPosition {
            state: "over".to_owned(),
            index: None,
            position_ms: None,
            left_ms: None,
            in_ms: None,
        },
    }
}

#[derive(uniffi::Object)]
pub struct RefusalRun {
    inner: Mutex<prism_core::RefusalRun>,
}

#[uniffi::export]
impl RefusalRun {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(prism_core::RefusalRun::new()),
        })
    }

    pub fn in_a_row(&self) -> u32 {
        self.inner.lock().expect("refusal run lock").in_a_row()
    }

    pub fn holds_autoplay(&self) -> bool {
        self.inner
            .lock()
            .expect("refusal run lock")
            .holds_autoplay()
    }

    pub fn refused(&self) -> bool {
        self.inner.lock().expect("refusal run lock").refused()
    }

    pub fn over(&self) -> bool {
        self.inner.lock().expect("refusal run lock").over()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs() -> Vec<PartySong> {
        vec![
            PartySong {
                id: "AAAAAAAAAAA".to_owned(),
                seconds: 30,
            },
            PartySong {
                id: "__________8".to_owned(),
                seconds: 60,
            },
        ]
    }

    #[test]
    fn party_link_and_position_are_exposed_through_the_ffi_api() {
        let start_ms = 1_800_000_000_000;
        let link = create_party_link(start_ms, songs()).unwrap();
        let result = find_party_link(Some(link), start_ms + 1_000).unwrap();
        let plan = result.plan.unwrap();
        assert_eq!(plan.start_ms, start_ms);
        assert_eq!(plan.length_ms, 90_000);
        assert_eq!(plan.end_ms, start_ms + 90_000);
        assert_eq!(plan.songs.len(), 2);

        let position = party_position(start_ms, songs(), start_ms + 31_000);
        assert_eq!(position.state, "on");
        assert_eq!(position.index, Some(1));
        assert_eq!(position.position_ms, Some(1_000));
        assert_eq!(position.left_ms, Some(59_000));
    }

    #[test]
    fn ffi_distinguishes_no_party_link_from_an_unreadable_party_link() {
        let now_ms = 1_800_000_000_000;
        assert!(find_party_link(Some("ordinary YouTube link".to_owned()), now_ms).is_none());
        let found = find_party_link(
            Some("https://music.youtube.com/watch?v=AAAAAAAAAAA#prism-party=".to_owned()),
            now_ms,
        )
        .unwrap();
        assert!(found.plan.is_none());
    }

    #[test]
    fn hybrid_clock_is_available_through_ffi_and_keeps_its_local_device_id() {
        let clock = HybridClock::new("phone".to_owned());
        let first = clock.tick();
        let next = clock.tick_after(Some(first.clone()));
        assert!(
            next.wall > first.wall
                || (next.wall == first.wall
                    && (next.counter > first.counter
                        || (next.counter == first.counter && next.device > first.device)))
        );
        assert_eq!(next.device, "phone");

        clock.receive(HybridStamp {
            wall: next.wall + 1_000,
            counter: 0,
            device: "desktop".to_owned(),
        });
        assert_eq!(clock.last().wall, next.wall + 1_000);
        assert_eq!(clock.last().device, "phone");

        clock.receive(HybridStamp {
            wall: next.wall + 60 * 60 * 1_000,
            counter: 0,
            device: "fast-clock".to_owned(),
        });
        assert_eq!(clock.last().wall, next.wall + 1_000);
    }

    #[test]
    fn sync_merge_rules_are_available_through_ffi() {
        let stamp = |device: &str| HybridStamp {
            wall: 100,
            counter: 2,
            device: device.to_owned(),
        };
        let earlier = SyncChange {
            seq: 5,
            kind: "playlist".to_owned(),
            id: "p1".to_owned(),
            stamp: stamp("a"),
            value: Some("title".to_owned()),
        };
        let later = SyncChange {
            seq: 2,
            kind: "playlist".to_owned(),
            id: "p1".to_owned(),
            stamp: stamp("b"),
            value: None,
        };
        assert!(sync_change_wins(later.clone(), Some(earlier.clone())));
        assert!(!sync_change_wins(earlier, Some(later)));

        let joined = join_version_vectors(
            HashMap::from([("phone".to_owned(), 8), ("pc".to_owned(), 3)]),
            HashMap::from([("phone".to_owned(), 4), ("tablet".to_owned(), 7)]),
        );
        assert_eq!(
            joined,
            HashMap::from([
                ("phone".to_owned(), 8),
                ("pc".to_owned(), 3),
                ("tablet".to_owned(), 7)
            ])
        );
    }

    #[test]
    fn sync_hello_fingerprint_and_head_are_available_through_ffi() {
        let fingerprint = sync_hello_fingerprint(
            "phone".to_owned(),
            HashMap::from([("a".to_owned(), 2), ("z".to_owned(), 3)]),
            2,
            HashMap::from([("old".to_owned(), "abcd".to_owned())]),
        );
        assert_eq!(fingerprint, "c9bf4d6979463ef87ce6f676");

        let head = sync_head(SyncChange {
            seq: 1,
            kind: "playlist".to_owned(),
            id: "favorites".to_owned(),
            stamp: HybridStamp {
                wall: 1,
                counter: 0,
                device: "phone".to_owned(),
            },
            value: Some("[]".to_owned()),
        });
        assert_eq!(head.seq, 1);
        assert_eq!(head.stamp.device, "phone");
        assert_eq!(head.digest, "81a2e49e1829350f");
    }

    #[test]
    fn sync_batch_preflight_is_available_through_ffi() {
        let batch = SyncBatchInput {
            device: "phone".to_owned(),
            changes: Vec::new(),
            seen: HashMap::new(),
            protocol: prism_core::sync::SyncHello::PROTOCOL,
            answers: Some("hello".to_owned()),
            more: false,
            your_head: None,
        };
        let limits = default_sync_batch_limits();
        assert!(validate_sync_batch(
            batch,
            "paired-device".to_owned(),
            vec!["hello".to_owned()],
            limits
        )
        .is_ok());

        let refused = SyncBatchInput {
            device: "phone".to_owned(),
            changes: Vec::new(),
            seen: HashMap::new(),
            protocol: prism_core::sync::SyncHello::PROTOCOL,
            answers: Some("not-a-recent-hello".to_owned()),
            more: false,
            your_head: None,
        };
        assert!(matches!(
            validate_sync_batch(
                refused,
                "paired-device".to_owned(),
                vec!["hello".to_owned()],
                default_sync_batch_limits()
            ),
            Err(SyncBatchRefusal::NotAnswered)
        ));
    }

    #[test]
    fn sync_change_shape_check_is_available_through_ffi() {
        let change = SyncChange {
            seq: 1,
            kind: "playlist".to_owned(),
            id: "favorites".to_owned(),
            stamp: HybridStamp {
                wall: 110,
                counter: 0,
                device: "phone".to_owned(),
            },
            value: Some("[]".to_owned()),
        };
        assert!(sync_change_well_formed(change.clone(), 100, 10));
        assert!(!sync_change_well_formed(change, 100, 9));
    }
}

uniffi::setup_scaffolding!();
