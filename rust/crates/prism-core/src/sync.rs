use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Stamp {
    pub wall: i64,
    pub counter: i32,
    pub device: String,
}

impl Stamp {
    /// The smallest stamp for `device` greater than this one.
    pub fn next(&self, device: impl Into<String>) -> Self {
        if self.counter >= HybridClock::MAX_COUNTER {
            Self {
                wall: self.wall.saturating_add(1),
                counter: 0,
                device: device.into(),
            }
        } else {
            Self {
                wall: self.wall,
                counter: self.counter + 1,
                device: device.into(),
            }
        }
    }
}

impl std::fmt::Display for Stamp {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}.{}@{}", self.wall, self.counter, self.device)
    }
}

/// A hybrid logical clock with bounded remote skew, matching Prism's Kotlin
/// sync clock. Its mutex makes each operation atomic across threads.
pub struct HybridClock {
    device: String,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    last: Mutex<Stamp>,
    max_drift_ms: i64,
    floor_ms: i64,
}

impl HybridClock {
    pub const MAX_DRIFT_MS: i64 = 5 * 60_000;
    pub const FLOOR_MS: i64 = 1_796_083_200_000;
    pub const MAX_COUNTER: i32 = i32::MAX / 2;

    pub fn new(device: impl Into<String>) -> Self {
        Self::with_clock(
            device,
            || {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |duration| duration.as_millis() as i64)
            },
            None,
            Self::MAX_DRIFT_MS,
            Self::FLOOR_MS,
        )
    }

    pub fn with_clock(
        device: impl Into<String>,
        now: impl Fn() -> i64 + Send + Sync + 'static,
        last: Option<Stamp>,
        max_drift_ms: i64,
        floor_ms: i64,
    ) -> Self {
        let device = device.into();
        let last = last.map_or_else(
            || Stamp {
                wall: 0,
                counter: 0,
                device: device.clone(),
            },
            |stamp| Stamp {
                device: device.clone(),
                ..stamp
            },
        );
        Self {
            device,
            now: Arc::new(now),
            last: Mutex::new(last),
            max_drift_ms,
            floor_ms,
        }
    }

    pub fn last(&self) -> Stamp {
        self.lock_last().clone()
    }

    pub fn physical(&self) -> i64 {
        (self.now)().max(self.floor_ms)
    }

    pub fn tick(&self) -> Stamp {
        let mut last = self.lock_last();
        self.tick_locked(&mut last)
    }

    pub fn tick_after(&self, after: Option<&Stamp>) -> Stamp {
        let mut last = self.lock_last();
        let stamp = self.tick_locked(&mut last);
        let Some(after) = after else {
            return stamp;
        };
        if stamp > *after {
            return stamp;
        }

        let bumped = after.next(self.device.clone());
        if bumped.wall <= self.physical().saturating_add(self.max_drift_ms) {
            *last = bumped.clone();
        }
        bumped
    }

    pub fn receive(&self, remote: &Stamp) {
        let mut last = self.lock_last();
        if remote.wall > self.physical().saturating_add(self.max_drift_ms)
            || remote.counter > Self::MAX_COUNTER
        {
            return;
        }
        let received = Stamp {
            device: self.device.clone(),
            ..remote.clone()
        };
        if received > *last {
            *last = received;
        }
    }

    pub fn restore(&self, saved: &Stamp) {
        let mut last = self.lock_last();
        let restored = Stamp {
            device: self.device.clone(),
            ..saved.clone()
        };
        if restored > *last {
            *last = restored;
        }
    }

    fn tick_locked(&self, last: &mut Stamp) -> Stamp {
        let physical = self.physical();
        *last = if physical > last.wall {
            Stamp {
                wall: physical,
                counter: 0,
                device: self.device.clone(),
            }
        } else if last.counter >= Self::MAX_COUNTER {
            Stamp {
                wall: last.wall.saturating_add(1),
                counter: 0,
                device: self.device.clone(),
            }
        } else {
            Stamp {
                wall: last.wall,
                counter: last.counter + 1,
                device: self.device.clone(),
            }
        };
        last.clone()
    }

    fn lock_last(&self) -> MutexGuard<'_, Stamp> {
        self.last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub seq: i64,
    pub kind: String,
    pub id: String,
    pub stamp: Stamp,
    #[serde(default)]
    pub value: Option<String>,
}

impl Change {
    pub fn origin(&self) -> &str {
        &self.stamp.device
    }

    pub fn is_deleted(&self) -> bool {
        self.value.is_none()
    }

    pub fn key(&self) -> ItemKey {
        ItemKey {
            kind: self.kind.clone(),
            id: self.id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ItemKey {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Head {
    pub seq: i64,
    pub stamp: Stamp,
    #[serde(default)]
    pub digest: String,
}

impl Head {
    pub fn of(change: &Change) -> Self {
        let value = change.value.as_deref().unwrap_or("\u{1}");
        let content = format!("{}\0{}\0{value}", change.kind, change.id);
        let digest = ring::digest::digest(&ring::digest::SHA256, content.as_bytes());
        Self {
            seq: change.seq,
            stamp: change.stamp.clone(),
            digest: hex_prefix(digest.as_ref(), 8),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncHello {
    pub device: String,
    pub seen: BTreeMap<String, i64>,
    #[serde(default = "default_sync_protocol")]
    pub protocol: i32,
    #[serde(default)]
    pub retired: BTreeMap<String, String>,
}

impl SyncHello {
    pub const PROTOCOL: i32 = 2;

    pub fn fingerprint(&self) -> String {
        let mut text = format!("{}|{}", self.protocol, self.device);
        for (device, sequence) in java_sorted_entries(&self.seen) {
            write!(text, "|{device}={sequence}").expect("writing to a string");
        }
        if !self.retired.is_empty() {
            for (device, digest) in java_sorted_entries(&self.retired) {
                write!(text, "|r:{device}={digest}").expect("writing to a string");
            }
        }
        let digest = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
        hex_prefix(digest.as_ref(), 12)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncBatch {
    pub device: String,
    pub changes: Vec<Change>,
    pub seen: BTreeMap<String, i64>,
    #[serde(default = "default_sync_protocol")]
    pub protocol: i32,
    #[serde(default)]
    pub answers: Option<String>,
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub your_head: Option<Head>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncBatchLimits {
    pub max_batch_changes: usize,
    pub max_devices: usize,
    pub max_retired: usize,
    pub max_peer_key_utf16_units: usize,
    pub max_page_bytes: u64,
}

impl Default for SyncBatchLimits {
    fn default() -> Self {
        Self {
            max_batch_changes: 20_000,
            max_devices: 1_000,
            max_retired: 32,
            max_peer_key_utf16_units: 128,
            max_page_bytes: 16 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncBatchValidationError {
    #[error("protocol {0}: newer than this build's")]
    NewerProtocol(i32),
    #[error("protocol {0}")]
    OlderProtocol(i32),
    #[error("not an answer to this device's hello")]
    NotAnswered,
    #[error("too many changes or devices")]
    TooManyChanges,
    #[error("too many changes or devices")]
    TooManyDevices,
    #[error("bad device id")]
    BadDeviceId,
    #[error("bad peer key")]
    BadPeerKey,
    #[error("page exceeds the incoming byte limit")]
    PageTooLarge,
}

pub fn validate_sync_batch(
    batch: &SyncBatch,
    peer_key: &str,
    recent_hellos: &HashSet<String>,
    limits: SyncBatchLimits,
) -> Result<(), SyncBatchValidationError> {
    if batch.protocol > SyncHello::PROTOCOL {
        return Err(SyncBatchValidationError::NewerProtocol(batch.protocol));
    }
    if batch.protocol < SyncHello::PROTOCOL {
        return Err(SyncBatchValidationError::OlderProtocol(batch.protocol));
    }
    if batch
        .answers
        .as_ref()
        .is_none_or(|answer| !recent_hellos.contains(answer))
    {
        return Err(SyncBatchValidationError::NotAnswered);
    }
    if batch.changes.len() > limits.max_batch_changes {
        return Err(SyncBatchValidationError::TooManyChanges);
    }
    if batch.seen.len() > limits.max_devices.saturating_add(limits.max_retired) {
        return Err(SyncBatchValidationError::TooManyDevices);
    }
    if batch.device.trim().is_empty() || utf16_length(&batch.device) > MAX_DEVICE_ID_UTF16_UNITS {
        return Err(SyncBatchValidationError::BadDeviceId);
    }
    if peer_key.trim().is_empty() || utf16_length(peer_key) > limits.max_peer_key_utf16_units {
        return Err(SyncBatchValidationError::BadPeerKey);
    }
    let page_bytes = batch.changes.iter().fold(0_u64, |total, change| {
        total.saturating_add(sync_change_size(change))
    });
    if page_bytes > limits.max_page_bytes {
        return Err(SyncBatchValidationError::PageTooLarge);
    }
    Ok(())
}

pub fn well_formed_sync_change(change: &Change, now_ms: i64, max_future_ms: i64) -> bool {
    !change.kind.is_empty()
        && utf16_length(&change.kind) <= MAX_INCOMING_KEY_UTF16_UNITS
        && !change.id.is_empty()
        && utf16_length(&change.id) <= MAX_INCOMING_KEY_UTF16_UNITS
        && change.seq > 0
        && change.stamp.wall >= 0
        && change.stamp.wall <= now_ms.wrapping_add(max_future_ms)
        && (0..=HybridClock::MAX_COUNTER).contains(&change.stamp.counter)
        && !change.stamp.device.trim().is_empty()
        && utf16_length(&change.stamp.device) <= MAX_DEVICE_ID_UTF16_UNITS
        && change
            .value
            .as_deref()
            .is_none_or(|value| json_string_size(value) <= MAX_INCOMING_VALUE_BYTES)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncBatchPartition {
    pub usable: Vec<Change>,
    pub counted: Vec<Change>,
    pub vector: BTreeMap<String, i64>,
    pub skipped: usize,
}

pub fn partition_sync_batch_changes(
    batch: &SyncBatch,
    local_device: &str,
    now_ms: i64,
    max_future_ms: i64,
) -> SyncBatchPartition {
    let mut usable = Vec::with_capacity(batch.changes.len());
    let mut counted = Vec::with_capacity(batch.changes.len());
    let mut skipped = 0;
    for change in &batch.changes {
        if well_formed_sync_change(change, now_ms, max_future_ms) {
            usable.push(change.clone());
        } else {
            skipped += 1;
            if change.seq > 0
                && !change.stamp.device.trim().is_empty()
                && utf16_length(&change.stamp.device) <= MAX_DEVICE_ID_UTF16_UNITS
                && change.stamp.device != local_device
            {
                counted.push(change.clone());
            }
        }
    }
    counted.extend(usable.iter().cloned());
    let vector = batch
        .seen
        .iter()
        .filter(|(device, sequence)| {
            !device.trim().is_empty()
                && utf16_length(device) <= MAX_DEVICE_ID_UTF16_UNITS
                && **sequence >= 0
        })
        .map(|(device, sequence)| (device.clone(), *sequence))
        .collect();

    SyncBatchPartition {
        usable,
        counted,
        vector,
        skipped,
    }
}

fn utf16_length(value: &str) -> usize {
    value.encode_utf16().count()
}

pub fn json_string_size(value: &str) -> usize {
    value.chars().fold(0_usize, |size, character| {
        let bytes = match character {
            '"' | '\\' => 2,
            '\0'..='\u{1f}' => 6,
            '\u{20}'..='\u{7f}' => 1,
            '\u{80}'..='\u{7ff}' => 2,
            '\u{800}'..='\u{ffff}' => 3,
            _ => 4,
        };
        size.saturating_add(bytes)
    })
}

pub fn sync_change_size(change: &Change) -> u64 {
    let value_size = change.value.as_deref().map(json_string_size).unwrap_or(4);
    (json_string_size(&change.kind)
        + json_string_size(&change.id)
        + json_string_size(&change.stamp.device)
        + value_size
        + 80) as u64
}

const MAX_DEVICE_ID_UTF16_UNITS: usize = 64;
const MAX_INCOMING_KEY_UTF16_UNITS: usize = 4_096;
const MAX_INCOMING_VALUE_BYTES: usize = 8_000_000;

fn default_sync_protocol() -> i32 {
    SyncHello::PROTOCOL
}

fn java_sorted_entries<V>(map: &BTreeMap<String, V>) -> Vec<(&String, &V)> {
    let mut entries = map.iter().collect::<Vec<_>>();
    entries.sort_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
    entries
}

fn hex_prefix(bytes: &[u8], count: usize) -> String {
    let mut hex = String::with_capacity(count * 2);
    for byte in bytes.iter().take(count) {
        write!(hex, "{byte:02x}").expect("writing to a string");
    }
    hex
}

impl std::fmt::Display for ItemKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}/{}", self.kind, self.id)
    }
}

pub type VersionVector = BTreeMap<String, i64>;

pub fn join_version_vectors(left: &VersionVector, right: &VersionVector) -> VersionVector {
    let mut joined = left.clone();
    for (device, sequence) in right {
        if *sequence > joined.get(device).copied().unwrap_or(0) {
            joined.insert(device.clone(), *sequence);
        }
    }
    joined
}

pub fn change_wins(incoming: &Change, current: Option<&Change>) -> bool {
    current.is_none_or(|current| incoming.stamp > current.stamp)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub kind: String,
    pub id: String,
    pub value: Option<String>,
    pub after: Option<Stamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    pub value: String,
}

impl Member {
    pub fn new(id: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            value: value.into(),
        }
    }
}

/// The part of the sync store needed by ordered playlist membership.
///
/// Implementations own transactionality and conflict stamping. `write` must
/// apply all edits or return an error without changing the store, and return
/// one resulting change for each edit in input order.
pub trait OrderedListStore {
    type Error;

    fn get(&self, kind: &str, id: &str) -> Result<Option<Change>, Self::Error>;
    fn scan(&self, kind: &str, id_prefix: &str) -> Result<Vec<Change>, Self::Error>;
    fn write(&mut self, edits: Vec<Edit>) -> Result<Vec<Change>, Self::Error>;

    fn value(&self, kind: &str, id: &str) -> Result<Option<String>, Self::Error> {
        Ok(self.get(kind, id)?.and_then(|change| change.value))
    }

    fn put(
        &mut self,
        kind: &str,
        id: &str,
        value: String,
        after: Option<Stamp>,
    ) -> Result<Change, Self::Error> {
        let mut changes = self.write(vec![Edit {
            kind: kind.to_owned(),
            id: id.to_owned(),
            value: Some(value),
            after,
        }])?;
        Ok(changes.remove(0))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum OrderedListError<E> {
    InvalidListId,
    Store(E),
}

pub struct OrderedLists;

impl OrderedLists {
    pub fn order_kind(entry_kind: &str) -> String {
        format!("{entry_kind}#order")
    }

    pub fn value_kind(entry_kind: &str) -> String {
        format!("{entry_kind}#value")
    }

    pub fn entry_id(list_id: &str, member_id: &str) -> Result<String, &'static str> {
        if list_id.contains('/') {
            return Err("a list id cannot contain '/'");
        }
        Ok(format!("{list_id}/{member_id}"))
    }

    pub fn list_of(entry_id: &str) -> &str {
        entry_id.split_once('/').map_or(entry_id, |(list, _)| list)
    }

    pub fn member_of(entry_id: &str) -> &str {
        entry_id.split_once('/').map_or("", |(_, member)| member)
    }

    pub fn members<S: OrderedListStore>(
        store: &S,
        entry_kind: &str,
        list_id: &str,
    ) -> Result<Vec<Member>, S::Error> {
        let entries = store.scan(entry_kind, &format!("{list_id}/"))?;
        let values = store.scan(&Self::value_kind(entry_kind), &format!("{list_id}/"))?;
        let order = store.get(&Self::order_kind(entry_kind), list_id)?;
        Ok(Self::resolve(&entries, &values, order.as_ref()))
    }

    pub fn set<S: OrderedListStore>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        wanted: &[Member],
    ) -> Result<Vec<Change>, OrderedListError<S::Error>> {
        Self::set_with(store, entry_kind, list_id, wanted, canonical_same)
    }

    pub fn set_with<S, F>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        wanted: &[Member],
        same: F,
    ) -> Result<Vec<Change>, OrderedListError<S::Error>>
    where
        S: OrderedListStore,
        F: Fn(&str, &str) -> bool,
    {
        if list_id.contains('/') {
            return Err(OrderedListError::InvalidListId);
        }
        let wanted = distinct_members(wanted);
        let entries = store
            .scan(entry_kind, &format!("{list_id}/"))
            .map_err(OrderedListError::Store)?
            .into_iter()
            .map(|change| (Self::member_of(&change.id).to_owned(), change))
            .collect::<HashMap<_, _>>();
        let values = store
            .scan(&Self::value_kind(entry_kind), &format!("{list_id}/"))
            .map_err(OrderedListError::Store)?
            .into_iter()
            .map(|change| (Self::member_of(&change.id).to_owned(), change))
            .collect::<HashMap<_, _>>();
        let order = store
            .get(&Self::order_kind(entry_kind), list_id)
            .map_err(OrderedListError::Store)?;
        let mut edits = Vec::new();
        let mut ids = HashSet::new();

        for member in &wanted {
            ids.insert(member.id.as_str());
            let entry_id = format!("{list_id}/{}", member.id);
            if entries
                .get(&member.id)
                .is_none_or(|entry| entry.value.is_none())
            {
                edits.push(Edit {
                    kind: entry_kind.to_owned(),
                    id: entry_id.clone(),
                    value: Some(PRESENT.to_owned()),
                    after: order.as_ref().map(|change| change.stamp.clone()),
                });
            }
            let current_value = values
                .get(&member.id)
                .and_then(|change| change.value.as_deref());
            if current_value.is_none_or(|current| !same(current, &member.value)) {
                edits.push(Edit {
                    kind: Self::value_kind(entry_kind),
                    id: entry_id,
                    value: Some(member.value.clone()),
                    after: None,
                });
            }
        }

        for (id, entry) in &entries {
            if entry.value.is_some()
                && !ids.contains(id.as_str())
                && values.get(id).is_some_and(|value| value.value.is_some())
            {
                let entry_id = format!("{list_id}/{id}");
                edits.push(Edit {
                    kind: entry_kind.to_owned(),
                    id: entry_id.clone(),
                    value: None,
                    after: None,
                });
                edits.push(Edit {
                    kind: Self::value_kind(entry_kind),
                    id: entry_id,
                    value: None,
                    after: None,
                });
            }
        }

        let mut out = store.write(edits).map_err(OrderedListError::Store)?;
        let now = Self::members(store, entry_kind, list_id)
            .map_err(OrderedListError::Store)?
            .into_iter()
            .map(|member| member.id)
            .collect::<Vec<_>>();
        let target = wanted
            .iter()
            .map(|member| member.id.clone())
            .collect::<Vec<_>>();
        if now != target {
            out.push(
                Self::put_order(store, entry_kind, list_id, &target)
                    .map_err(OrderedListError::Store)?,
            );
        }
        Ok(out)
    }

    pub fn rebase<S: OrderedListStore>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        base: &[Member],
        app: &[Member],
    ) -> Result<Vec<Change>, OrderedListError<S::Error>> {
        Self::rebase_with(store, entry_kind, list_id, base, app, canonical_same)
    }

    pub fn rebase_with<S, F>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        base: &[Member],
        app: &[Member],
        same: F,
    ) -> Result<Vec<Change>, OrderedListError<S::Error>>
    where
        S: OrderedListStore,
        F: Fn(&str, &str) -> bool,
    {
        if list_id.contains('/') {
            return Err(OrderedListError::InvalidListId);
        }
        let before = base
            .iter()
            .map(|member| (member.id.as_str(), member))
            .collect::<HashMap<_, _>>();
        let now = distinct_members(app);
        let now_ids = now
            .iter()
            .map(|member| member.id.as_str())
            .collect::<HashSet<_>>();
        let order = store
            .get(&Self::order_kind(entry_kind), list_id)
            .map_err(OrderedListError::Store)?;
        let mut edits = Vec::new();

        for member in &now {
            let entry_id = format!("{list_id}/{}", member.id);
            match before.get(member.id.as_str()) {
                None => {
                    if store
                        .value(entry_kind, &entry_id)
                        .map_err(OrderedListError::Store)?
                        .is_none()
                    {
                        edits.push(Edit {
                            kind: entry_kind.to_owned(),
                            id: entry_id.clone(),
                            value: Some(PRESENT.to_owned()),
                            after: order.as_ref().map(|change| change.stamp.clone()),
                        });
                    }
                    let value_kind = Self::value_kind(entry_kind);
                    let value = store
                        .value(&value_kind, &entry_id)
                        .map_err(OrderedListError::Store)?;
                    if value.is_none_or(|value| !same(&value, &member.value)) {
                        edits.push(Edit {
                            kind: value_kind,
                            id: entry_id,
                            value: Some(member.value.clone()),
                            after: None,
                        });
                    }
                }
                Some(base_member) if !same(&base_member.value, &member.value) => {
                    edits.push(Edit {
                        kind: Self::value_kind(entry_kind),
                        id: entry_id,
                        value: Some(member.value.clone()),
                        after: None,
                    });
                }
                Some(_) => {}
            }
        }

        for member in base {
            if !now_ids.contains(member.id.as_str()) {
                let entry_id = format!("{list_id}/{}", member.id);
                if store
                    .value(entry_kind, &entry_id)
                    .map_err(OrderedListError::Store)?
                    .is_some()
                {
                    edits.push(Edit {
                        kind: entry_kind.to_owned(),
                        id: entry_id.clone(),
                        value: None,
                        after: None,
                    });
                }
                let value_kind = Self::value_kind(entry_kind);
                if store
                    .value(&value_kind, &entry_id)
                    .map_err(OrderedListError::Store)?
                    .is_some()
                {
                    edits.push(Edit {
                        kind: value_kind,
                        id: entry_id,
                        value: None,
                        after: None,
                    });
                }
            }
        }

        let mut out = store.write(edits).map_err(OrderedListError::Store)?;
        let common = before
            .keys()
            .filter(|id| now_ids.contains(**id))
            .copied()
            .collect::<HashSet<_>>();
        let before_common = base
            .iter()
            .filter(|member| common.contains(member.id.as_str()))
            .map(|member| member.id.as_str())
            .collect::<Vec<_>>();
        let now_common = now
            .iter()
            .filter(|member| common.contains(member.id.as_str()))
            .map(|member| member.id.as_str())
            .collect::<Vec<_>>();
        if before_common != now_common {
            let order = now
                .iter()
                .map(|member| member.id.clone())
                .collect::<Vec<_>>();
            out.push(
                Self::put_order(store, entry_kind, list_id, &order)
                    .map_err(OrderedListError::Store)?,
            );
        }
        Ok(out)
    }

    pub fn resolve(entries: &[Change], values: &[Change], order: Option<&Change>) -> Vec<Member> {
        struct Live {
            id: String,
            value: String,
            added: Stamp,
        }

        let value_of = values
            .iter()
            .map(|change| (Self::member_of(&change.id), change.value.as_deref()))
            .collect::<HashMap<_, _>>();
        let mut live = HashMap::new();
        for change in entries {
            if change.value.is_none() {
                continue;
            }
            let id = Self::member_of(&change.id);
            if let Some(Some(value)) = value_of.get(id) {
                live.insert(
                    id.to_owned(),
                    Live {
                        id: id.to_owned(),
                        value: (*value).to_owned(),
                        added: change.stamp.clone(),
                    },
                );
            }
        }

        let mut out = Vec::with_capacity(live.len());
        let mut placed = HashSet::new();
        if let Some(order) = order.filter(|change| change.value.is_some()) {
            let order_stamp = &order.stamp;
            if let Some(ids) = order.value.as_deref().and_then(decode_ids) {
                for id in ids {
                    if let Some(member) = live.get(&id) {
                        if member.added < *order_stamp && placed.insert(id) {
                            out.push(Member::new(member.id.clone(), member.value.clone()));
                        }
                    }
                }
            }
        }

        let mut remaining = live
            .into_values()
            .filter(|member| !placed.contains(member.id.as_str()))
            .collect::<Vec<_>>();
        remaining.sort_by(|left, right| left.added.cmp(&right.added).then(left.id.cmp(&right.id)));
        out.extend(
            remaining
                .into_iter()
                .map(|member| Member::new(member.id, member.value)),
        );
        out
    }

    fn put_order<S: OrderedListStore>(
        store: &mut S,
        entry_kind: &str,
        list_id: &str,
        order: &[String],
    ) -> Result<Change, S::Error> {
        let mut latest = store
            .scan(entry_kind, &format!("{list_id}/"))?
            .into_iter()
            .map(|change| change.stamp)
            .max();
        if let Some(order) = store.get(&Self::order_kind(entry_kind), list_id)? {
            if latest.as_ref().is_none_or(|stamp| order.stamp > *stamp) {
                latest = Some(order.stamp);
            }
        }
        store.put(
            &Self::order_kind(entry_kind),
            list_id,
            serde_json::to_string(order).expect("string array serialization cannot fail"),
            latest,
        )
    }
}

pub const PRESENT: &str = "1";

fn distinct_members(members: &[Member]) -> Vec<Member> {
    let mut seen = HashSet::new();
    members
        .iter()
        .filter(|member| seen.insert(member.id.as_str()))
        .cloned()
        .collect()
}

fn decode_ids(value: &str) -> Option<Vec<String>> {
    serde_json::from_str(value).ok()
}

/// Compares JSON values by meaning, matching the Kotlin sync canonicalizer:
/// object keys are sorted, null object fields are omitted, and numeric scale
/// does not affect equality. Non-JSON values compare as their original text.
pub fn canonical_same(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    match (
        serde_json::from_str::<Value>(left),
        serde_json::from_str::<Value>(right),
    ) {
        (Ok(left), Ok(right)) => canonical_json(&left) == canonical_json(&right),
        _ => false,
    }
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => canonical_number(&value.to_string()),
        Value::String(value) => {
            serde_json::to_string(value).expect("string serialization cannot fail")
        }
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Object(values) => {
            let sorted = values.iter().collect::<BTreeMap<_, _>>();
            format!(
                "{{{}}}",
                sorted
                    .into_iter()
                    .filter(|(_, value)| !value.is_null())
                    .map(|(key, value)| format!(
                        "{}:{}",
                        serde_json::to_string(key).expect("key serialization cannot fail"),
                        canonical_json(value)
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
    }
}

fn canonical_number(number: &str) -> String {
    let (mantissa, exponent) = number
        .find(['e', 'E'])
        .map(|index| (&number[..index], number[index + 1..].parse::<i64>().ok()))
        .unwrap_or((number, Some(0)));
    let Some(exponent) = exponent else {
        return number.to_owned();
    };
    let (negative, unsigned) = mantissa
        .strip_prefix('-')
        .map_or((false, mantissa), |value| (true, value));
    let (integer, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let mut digits = format!("{integer}{fraction}");
    let leading_zeros = digits.bytes().take_while(|byte| *byte == b'0').count();
    digits.drain(..leading_zeros);
    if digits.is_empty() {
        return "0".to_owned();
    }
    let mut scale = exponent - fraction.len() as i64;
    let original_len = digits.len();
    while digits.ends_with('0') {
        digits.pop();
    }
    scale += (original_len - digits.len()) as i64;
    if negative {
        format!("-{digits}e{scale}")
    } else {
        format!("{digits}e{scale}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;
    use std::sync::atomic::{AtomicI64, Ordering};

    #[derive(Clone, Default)]
    struct MemoryStore {
        rows: BTreeMap<(String, String), Change>,
        next_wall: i64,
        seq: i64,
        device: String,
    }

    impl MemoryStore {
        fn seed(&mut self, kind: &str, id: &str, stamp: i64, value: Option<&str>) {
            self.rows.insert(
                (kind.to_owned(), id.to_owned()),
                Change {
                    seq: stamp,
                    kind: kind.to_owned(),
                    id: id.to_owned(),
                    stamp: Stamp {
                        wall: stamp,
                        counter: 0,
                        device: "seed".to_owned(),
                    },
                    value: value.map(str::to_owned),
                },
            );
            self.next_wall = self.next_wall.max(stamp);
        }

        fn live_members(&self, entry_kind: &str, list_id: &str) -> Vec<Member> {
            OrderedLists::members(self, entry_kind, list_id).unwrap()
        }

        fn merge_from(&mut self, other: &Self) {
            for (key, incoming) in &other.rows {
                if self
                    .rows
                    .get(key)
                    .is_none_or(|current| incoming.stamp > current.stamp)
                {
                    self.rows.insert(key.clone(), incoming.clone());
                }
            }
            self.next_wall = self.next_wall.max(other.next_wall);
        }
    }

    impl OrderedListStore for MemoryStore {
        type Error = Infallible;

        fn get(&self, kind: &str, id: &str) -> Result<Option<Change>, Self::Error> {
            Ok(self.rows.get(&(kind.to_owned(), id.to_owned())).cloned())
        }

        fn scan(&self, kind: &str, prefix: &str) -> Result<Vec<Change>, Self::Error> {
            Ok(self
                .rows
                .iter()
                .filter(|((row_kind, id), _)| row_kind == kind && id.starts_with(prefix))
                .map(|(_, change)| change.clone())
                .collect())
        }

        fn write(&mut self, edits: Vec<Edit>) -> Result<Vec<Change>, Self::Error> {
            let mut changes = Vec::new();
            for edit in edits {
                self.seq += 1;
                let current = self
                    .rows
                    .get(&(edit.kind.clone(), edit.id.clone()))
                    .map(|change| change.stamp.clone());
                let after = current.into_iter().chain(edit.after).max();
                self.next_wall = self.next_wall.max(after.map_or(0, |stamp| stamp.wall)) + 1;
                let change = Change {
                    seq: self.seq,
                    kind: edit.kind,
                    id: edit.id,
                    stamp: Stamp {
                        wall: self.next_wall,
                        counter: 0,
                        device: if self.device.is_empty() {
                            "local".to_owned()
                        } else {
                            self.device.clone()
                        },
                    },
                    value: edit.value,
                };
                self.rows
                    .insert((change.kind.clone(), change.id.clone()), change.clone());
                changes.push(change);
            }
            Ok(changes)
        }
    }

    #[test]
    fn resolve_orders_older_members_first_and_appends_new_members() {
        let mut store = MemoryStore::default();
        store.seed("songs", "P/a", 1, Some(PRESENT));
        store.seed("songs", "P/b", 2, Some(PRESENT));
        store.seed("songs", "P/c", 4, Some(PRESENT));
        store.seed("songs#value", "P/a", 1, Some("A"));
        store.seed("songs#value", "P/b", 2, Some("B"));
        store.seed("songs#value", "P/c", 4, Some("C"));
        store.seed("songs#order", "P", 3, Some(r#"["b","a","missing","b"]"#));

        assert_eq!(
            store.live_members("songs", "P"),
            vec![
                Member::new("b", "B"),
                Member::new("a", "A"),
                Member::new("c", "C")
            ]
        );
    }

    #[test]
    fn missing_values_and_tombstoned_members_are_excluded() {
        let mut store = MemoryStore::default();
        store.seed("songs", "P/live", 1, Some(PRESENT));
        store.seed("songs", "P/no-value", 2, Some(PRESENT));
        store.seed("songs", "P/deleted", 3, None);
        store.seed("songs#value", "P/live", 1, Some("ok"));
        store.seed("songs#value", "P/deleted", 1, Some("gone"));

        assert_eq!(
            store.live_members("songs", "P"),
            vec![Member::new("live", "ok")]
        );
    }

    #[test]
    fn set_adds_removes_and_reorders_without_rewriting_identical_lists() {
        let mut store = MemoryStore::default();
        let initial = vec![Member::new("a", r#"{"title":"A"}"#), Member::new("b", "B")];
        assert!(!OrderedLists::set(&mut store, "songs", "P", &initial)
            .unwrap()
            .is_empty());
        assert_eq!(store.live_members("songs", "P"), initial);
        assert!(OrderedLists::set(&mut store, "songs", "P", &initial)
            .unwrap()
            .is_empty());

        let reordered = vec![initial[1].clone(), initial[0].clone()];
        OrderedLists::set(&mut store, "songs", "P", &reordered).unwrap();
        assert_eq!(store.live_members("songs", "P"), reordered);

        let only_a = vec![initial[0].clone()];
        OrderedLists::set(&mut store, "songs", "P", &only_a).unwrap();
        assert_eq!(store.live_members("songs", "P"), only_a);
        assert_eq!(store.value("songs", "P/b").unwrap(), None);
        assert_eq!(store.value("songs#value", "P/b").unwrap(), None);
    }

    #[test]
    fn rebase_keeps_unedited_incoming_members_and_applies_local_removal() {
        let mut store = MemoryStore::default();
        store.seed("songs", "P/a", 1, Some(PRESENT));
        store.seed("songs#value", "P/a", 1, Some("A"));
        store.seed("songs", "P/b", 2, Some(PRESENT));
        store.seed("songs#value", "P/b", 2, Some("B"));
        let base = vec![Member::new("a", "A"), Member::new("b", "B")];
        store.seed("songs", "P/incoming", 3, Some(PRESENT));
        store.seed("songs#value", "P/incoming", 3, Some("I"));

        let app = vec![Member::new("b", "B")];
        OrderedLists::rebase(&mut store, "songs", "P", &base, &app).unwrap();
        assert_eq!(
            store.live_members("songs", "P"),
            vec![Member::new("b", "B"), Member::new("incoming", "I")]
        );
    }

    #[test]
    fn concurrent_reorder_and_append_converge_with_new_member_at_end() {
        let mut initial = MemoryStore::default();
        let base = vec![
            Member::new("a", "A"),
            Member::new("b", "B"),
            Member::new("c", "C"),
        ];
        OrderedLists::set(&mut initial, "songs", "P", &base).unwrap();

        let mut phone = initial.clone();
        phone.device = "phone".to_owned();
        let mut pc = initial;
        pc.device = "pc".to_owned();

        let reordered = vec![base[2].clone(), base[1].clone(), base[0].clone()];
        OrderedLists::set(&mut phone, "songs", "P", &reordered).unwrap();
        let mut appended = base.clone();
        appended.push(Member::new("new", "N"));
        OrderedLists::set(&mut pc, "songs", "P", &appended).unwrap();

        phone.merge_from(&pc);
        pc.merge_from(&phone);
        let expected = vec![
            Member::new("c", "C"),
            Member::new("b", "B"),
            Member::new("a", "A"),
            Member::new("new", "N"),
        ];
        assert_eq!(phone.live_members("songs", "P"), expected);
        assert_eq!(pc.live_members("songs", "P"), expected);
    }

    #[test]
    fn canonical_values_ignore_object_order_null_fields_and_numeric_scale() {
        assert!(canonical_same(
            r#"{"b":2.0,"a":null,"c":[1.000]}"#,
            r#"{"c":[1],"b":2}"#
        ));
        assert!(!canonical_same("raw one", "raw two"));
        assert!(!canonical_same(r#"{"a":1}"#, r#"{"a":2}"#));
    }

    #[test]
    fn canonical_numbers_normalize_fractional_and_exponent_forms() {
        assert_eq!(canonical_number("0.0100"), "1e-2");
        assert_eq!(canonical_number("1e-2"), "1e-2");
        assert_eq!(canonical_number("1000.0"), "1e3");
        assert_eq!(canonical_number("10e2"), "1e3");
        assert_eq!(canonical_number("-0.0"), "0");
    }

    #[test]
    fn entry_ids_reject_slashes_in_list_ids_and_keep_member_suffix() {
        assert_eq!(
            OrderedLists::entry_id("list", "member/variant").unwrap(),
            "list/member/variant"
        );
        assert!(OrderedLists::entry_id("list/invalid", "member").is_err());
        assert_eq!(OrderedLists::list_of("list/member/variant"), "list");
        assert_eq!(
            OrderedLists::member_of("list/member/variant"),
            "member/variant"
        );
    }

    #[test]
    fn version_vectors_join_each_device_at_the_highest_sequence() {
        let left = VersionVector::from([("phone".to_owned(), 8), ("pc".to_owned(), 3)]);
        let right = VersionVector::from([("phone".to_owned(), 4), ("tablet".to_owned(), 7)]);
        assert_eq!(
            join_version_vectors(&left, &right),
            VersionVector::from([
                ("phone".to_owned(), 8),
                ("pc".to_owned(), 3),
                ("tablet".to_owned(), 7)
            ])
        );
        let invalid = VersionVector::from([("new-device".to_owned(), -1)]);
        assert_eq!(join_version_vectors(&left, &invalid), left);
    }

    #[test]
    fn sync_hello_fingerprint_matches_kotlin_wire_format_and_string_order() {
        let hello = SyncHello {
            device: "phone".to_owned(),
            seen: BTreeMap::from([("a".to_owned(), 2), ("z".to_owned(), 3)]),
            protocol: SyncHello::PROTOCOL,
            retired: BTreeMap::from([("old".to_owned(), "abcd".to_owned())]),
        };
        assert_eq!(hello.fingerprint(), "c9bf4d6979463ef87ce6f676");

        let unicode = SyncHello {
            device: "phone".to_owned(),
            seen: BTreeMap::from([("\u{e000}".to_owned(), 2), ("\u{10000}".to_owned(), 1)]),
            protocol: SyncHello::PROTOCOL,
            retired: BTreeMap::new(),
        };
        assert_eq!(unicode.fingerprint(), "423e4f28d097959d1cdff1c1");
    }

    #[test]
    fn sync_head_digest_matches_kotlin_value_and_tombstone_inputs() {
        let mut change = Change {
            seq: 1,
            kind: "playlist".to_owned(),
            id: "favorites".to_owned(),
            stamp: Stamp {
                wall: 1,
                counter: 0,
                device: "phone".to_owned(),
            },
            value: Some("[]".to_owned()),
        };
        assert_eq!(Head::of(&change).digest, "81a2e49e1829350f");
        change.value = None;
        assert_eq!(Head::of(&change).digest, "e5d21cf971d30091");
    }

    #[test]
    fn sync_batch_preserves_kotlin_default_and_camel_case_fields() {
        let batch: SyncBatch =
            serde_json::from_str(r#"{"device":"phone","changes":[],"seen":{}}"#).unwrap();
        assert_eq!(batch.protocol, SyncHello::PROTOCOL);
        assert_eq!(
            serde_json::to_value(batch).unwrap(),
            serde_json::json!({
                "device":"phone",
                "changes":[],
                "seen":{},
                "protocol":2,
                "answers":null,
                "more":false,
                "yourHead":null
            })
        );
    }

    #[test]
    fn sync_batch_validation_matches_protocol_and_envelope_limits() {
        let answer = "hello".to_owned();
        let hellos = HashSet::from([answer.clone()]);
        let limits = SyncBatchLimits {
            max_batch_changes: 1,
            max_devices: 1,
            max_retired: 0,
            max_peer_key_utf16_units: 4,
            max_page_bytes: 92,
        };
        let valid = SyncBatch {
            device: "phone".to_owned(),
            changes: vec![Change {
                seq: 1,
                kind: "k".to_owned(),
                id: "i".to_owned(),
                stamp: Stamp {
                    wall: 100,
                    counter: 0,
                    device: "peer".to_owned(),
                },
                value: Some("\n".to_owned()),
            }],
            seen: BTreeMap::new(),
            protocol: SyncHello::PROTOCOL,
            answers: Some(answer),
            more: false,
            your_head: None,
        };
        assert_eq!(sync_change_size(&valid.changes[0]), 92);
        assert!(validate_sync_batch(&valid, "peer", &hellos, limits).is_ok());

        let mut batch = valid.clone();
        batch.protocol += 1;
        assert_eq!(
            validate_sync_batch(&batch, "peer", &hellos, limits),
            Err(SyncBatchValidationError::NewerProtocol(3))
        );
        batch.protocol -= 2;
        assert_eq!(
            validate_sync_batch(&batch, "peer", &hellos, limits),
            Err(SyncBatchValidationError::OlderProtocol(1))
        );
        batch.protocol += 1;
        batch.answers = None;
        assert_eq!(
            validate_sync_batch(&batch, "peer", &hellos, limits),
            Err(SyncBatchValidationError::NotAnswered)
        );

        let mut batch = valid.clone();
        batch.changes.push(batch.changes[0].clone());
        assert_eq!(
            validate_sync_batch(&batch, "peer", &hellos, limits),
            Err(SyncBatchValidationError::TooManyChanges)
        );
        let mut batch = valid.clone();
        batch.seen.insert("second".to_owned(), 1);
        batch.seen.insert("third".to_owned(), 1);
        assert_eq!(
            validate_sync_batch(&batch, "peer", &hellos, limits),
            Err(SyncBatchValidationError::TooManyDevices)
        );
        assert_eq!(
            validate_sync_batch(&valid, "p".repeat(5).as_str(), &hellos, limits),
            Err(SyncBatchValidationError::BadPeerKey)
        );

        let too_large = SyncBatchLimits {
            max_page_bytes: 91,
            ..limits
        };
        assert_eq!(
            validate_sync_batch(&valid, "peer", &hellos, too_large),
            Err(SyncBatchValidationError::PageTooLarge)
        );
    }

    #[test]
    fn incoming_sync_change_validation_checks_utf16_lengths_and_future_skew() {
        let change = Change {
            seq: 1,
            kind: "playlist".to_owned(),
            id: "favorites".to_owned(),
            stamp: Stamp {
                wall: 110,
                counter: 0,
                device: "peer".to_owned(),
            },
            value: Some("[]".to_owned()),
        };
        assert!(well_formed_sync_change(&change, 100, 10));
        let mut invalid = change.clone();
        invalid.stamp.wall = 111;
        assert!(!well_formed_sync_change(&invalid, 100, 10));
        invalid = change.clone();
        invalid.stamp.counter = HybridClock::MAX_COUNTER + 1;
        assert!(!well_formed_sync_change(&invalid, 100, 10));
        invalid = change.clone();
        invalid.seq = 0;
        assert!(!well_formed_sync_change(&invalid, 100, 10));
        invalid = change.clone();
        invalid.stamp.device = "\u{10000}".repeat(33);
        assert!(!well_formed_sync_change(&invalid, 100, 10));
        invalid = change.clone();
        invalid.value = Some("x".repeat(MAX_INCOMING_VALUE_BYTES + 1));
        assert!(!well_formed_sync_change(&invalid, 100, 10));
    }

    #[test]
    fn batch_partition_counts_skipped_remote_changes_but_not_local_or_invalid_origins() {
        let make_change = |seq, device: &str, wall| Change {
            seq,
            kind: "playlist".to_owned(),
            id: format!("item-{seq}"),
            stamp: Stamp {
                wall,
                counter: 0,
                device: device.to_owned(),
            },
            value: Some("value".to_owned()),
        };
        let batch = SyncBatch {
            device: "peer".to_owned(),
            changes: vec![
                make_change(1, "peer", 100),
                make_change(2, "peer", 111),
                make_change(3, "phone", 111),
                make_change(4, " ", 111),
                make_change(0, "peer", 111),
            ],
            seen: BTreeMap::from([
                ("peer".to_owned(), 5),
                ("".to_owned(), 3),
                ("invalid".to_owned(), -1),
                ("\u{10000}".repeat(33), 2),
            ]),
            protocol: SyncHello::PROTOCOL,
            answers: Some("hello".to_owned()),
            more: false,
            your_head: None,
        };

        let partition = partition_sync_batch_changes(&batch, "phone", 100, 10);
        assert_eq!(partition.skipped, 4);
        assert_eq!(partition.usable.len(), 1);
        assert_eq!(partition.counted.len(), 2);
        assert_eq!(partition.counted[0].seq, 2);
        assert_eq!(partition.counted[1].seq, 1);
        assert_eq!(partition.vector, BTreeMap::from([("peer".to_owned(), 5)]));
    }

    #[test]
    fn change_identity_and_last_stamp_winner_match_sync_rules() {
        let incoming = Change {
            seq: 2,
            kind: "playlist".to_owned(),
            id: "p1".to_owned(),
            stamp: Stamp {
                wall: 100,
                counter: 2,
                device: "b".to_owned(),
            },
            value: None,
        };
        let current = Change {
            seq: 5,
            kind: "playlist".to_owned(),
            id: "p1".to_owned(),
            stamp: Stamp {
                wall: 100,
                counter: 2,
                device: "a".to_owned(),
            },
            value: Some("Road trip".to_owned()),
        };

        assert_eq!(incoming.origin(), "b");
        assert!(incoming.is_deleted());
        assert_eq!(
            incoming.key(),
            ItemKey {
                kind: "playlist".to_owned(),
                id: "p1".to_owned(),
            }
        );
        assert_eq!(incoming.key().to_string(), "playlist/p1");
        assert!(change_wins(&incoming, Some(&current)));
        assert!(!change_wins(&current, Some(&incoming)));
        assert!(change_wins(&current, None));
    }

    #[test]
    fn set_and_rebase_reject_invalid_list_ids_without_panicking() {
        let mut store = MemoryStore::default();
        assert_eq!(
            OrderedLists::set(&mut store, "songs", "bad/list", &[Member::new("a", "A")]),
            Err(OrderedListError::InvalidListId)
        );
        assert_eq!(
            OrderedLists::rebase(&mut store, "songs", "bad/list", &[], &[]),
            Err(OrderedListError::InvalidListId)
        );
    }

    #[test]
    fn hybrid_clock_never_runs_backwards_when_wall_time_does() {
        let now = Arc::new(AtomicI64::new(10_000));
        let clock_now = Arc::clone(&now);
        let clock = HybridClock::with_clock(
            "device",
            move || clock_now.load(Ordering::Relaxed),
            None,
            HybridClock::MAX_DRIFT_MS,
            0,
        );

        let first = clock.tick();
        now.store(5_000, Ordering::Relaxed);
        let second = clock.tick();
        let third = clock.tick();
        assert!(second > first && third > second);
        assert_eq!(third.wall, 10_000);
    }

    #[test]
    fn hybrid_clock_orders_stamps_by_wall_counter_and_device() {
        let mut stamps = [
            Stamp {
                wall: 2,
                counter: 0,
                device: "a".to_owned(),
            },
            Stamp {
                wall: 1,
                counter: 5,
                device: "z".to_owned(),
            },
            Stamp {
                wall: 1,
                counter: 5,
                device: "b".to_owned(),
            },
            Stamp {
                wall: 1,
                counter: 0,
                device: "z".to_owned(),
            },
        ];
        stamps.sort();
        assert_eq!(
            stamps.iter().map(ToString::to_string).collect::<Vec<_>>(),
            ["1.0@z", "1.5@b", "1.5@z", "2.0@a"]
        );
    }

    #[test]
    fn hybrid_clock_accepts_small_skew_but_does_not_spread_far_ahead_clock() {
        let clock = HybridClock::with_clock("phone", || 1_000, None, 300_000, 0);
        let near = Stamp {
            wall: 121_000,
            counter: 0,
            device: "pc".to_owned(),
        };
        clock.receive(&near);
        assert_eq!(clock.last().wall, 121_000);
        assert_eq!(clock.tick().wall, 121_000);

        let before_far = clock.last();
        let far = Stamp {
            wall: 1_000 + 3 * 60 * 60 * 1_000,
            counter: 0,
            device: "fast-pc".to_owned(),
        };
        clock.receive(&far);
        assert_eq!(clock.last(), before_far);
    }

    #[test]
    fn edit_after_a_far_ahead_change_still_wins_without_moving_the_clock() {
        let clock = HybridClock::with_clock("phone", || 1_000, None, 300_000, 0);
        let far = Stamp {
            wall: 1_000 + 3 * 60 * 60 * 1_000,
            counter: 0,
            device: "pc".to_owned(),
        };
        let after = clock.tick_after(Some(&far));
        assert_eq!(after, far.next("phone"));
        assert_eq!(clock.last().wall, 1_000);
        assert_eq!(
            clock.tick(),
            Stamp {
                wall: 1_000,
                counter: 1,
                device: "phone".to_owned(),
            }
        );
    }

    #[test]
    fn hybrid_clock_rolls_over_counters_and_ticks_after_maximum_counter() {
        let now = 10_000;
        let clock = HybridClock::with_clock(
            "device",
            move || now,
            Some(Stamp {
                wall: now,
                counter: HybridClock::MAX_COUNTER,
                device: "old-device".to_owned(),
            }),
            HybridClock::MAX_DRIFT_MS,
            0,
        );
        assert_eq!(
            clock.tick(),
            Stamp {
                wall: now + 1,
                counter: 0,
                device: "device".to_owned(),
            }
        );

        let clock = HybridClock::with_clock("device", move || now, None, 300_000, 0);
        let after = Stamp {
            wall: now + 5,
            counter: HybridClock::MAX_COUNTER,
            device: "other".to_owned(),
        };
        assert_eq!(
            clock.tick_after(Some(&after)),
            Stamp {
                wall: now + 6,
                counter: 0,
                device: "device".to_owned(),
            }
        );
    }

    #[test]
    fn restore_keeps_the_clock_monotonic_and_floor_holds_up_dead_clock() {
        let clock = HybridClock::with_clock("device", || 100, None, 300_000, 0);
        clock.restore(&Stamp {
            wall: 1_000,
            counter: 4,
            device: "saved".to_owned(),
        });
        assert_eq!(
            clock.tick(),
            Stamp {
                wall: 1_000,
                counter: 5,
                device: "device".to_owned(),
            }
        );

        let dead = HybridClock::with_clock(
            "dead",
            || 0,
            None,
            HybridClock::MAX_DRIFT_MS,
            HybridClock::FLOOR_MS,
        );
        assert_eq!(dead.tick().wall, HybridClock::FLOOR_MS);
    }

    #[test]
    fn hybrid_clock_serializes_concurrent_ticks() {
        let clock = Arc::new(HybridClock::with_clock("device", || 1_000, None, 0, 0));
        let threads = (0..8)
            .map(|_| {
                let clock = Arc::clone(&clock);
                std::thread::spawn(move || (0..100).map(|_| clock.tick()).collect::<Vec<_>>())
            })
            .collect::<Vec<_>>();
        let mut stamps = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>();
        stamps.sort();
        stamps.dedup();
        assert_eq!(stamps.len(), 800);
        assert_eq!(clock.last().counter, 799);
    }
}
