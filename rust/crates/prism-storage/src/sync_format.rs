use crate::{Frames, SyncStorage};
use prism_core::sync::{
    change_wins, json_string_size, partition_sync_batch_changes, sync_change_size, Change, Head,
    HybridClock, ItemKey, Stamp, SyncBatch,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};

pub const SYNC_SNAPSHOT_FORMAT: i32 = 2;
pub const RETIRED_KIND: &str = "_retired";
pub const TOMBSTONE_KEEP_MS: i64 = 400 * 24 * 60 * 60 * 1_000;
const MAX_DEVICE_ID_UTF16_UNITS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncBatchPlan {
    pub winners: Vec<Change>,
    pub bases: Vec<BasedChange>,
    pub dropped: Vec<ItemKey>,
    pub raise: BTreeMap<String, i64>,
    pub retired_progress: BTreeMap<String, i64>,
    pub retired_ids: BTreeSet<String>,
    pub peer_update: Option<SyncPeerUpdate>,
    pub forget: Vec<String>,
    pub skipped: usize,
    pub proof: bool,
    pub evidence: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncPeerUpdate {
    pub key: String,
    pub seen: BTreeMap<String, i64>,
    pub device: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncBatchPlanLimits {
    pub max_future_ms: i64,
    pub max_retired: usize,
    pub max_devices: usize,
    pub max_peers: usize,
    pub max_unknown_bytes: u64,
    pub max_store_bytes: u64,
    pub known_kinds: Option<BTreeSet<String>>,
}

#[derive(Debug, thiserror::Error)]
pub enum SyncBatchApplyError {
    #[error(transparent)]
    Storage(#[from] io::Error),
    #[error(transparent)]
    Frame(#[from] crate::FrameError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Recovery(#[from] SyncRecoveryError),
}

#[derive(Debug, thiserror::Error)]
pub enum SyncCompactionError {
    #[error(transparent)]
    Storage(#[from] io::Error),
    #[error(transparent)]
    Recovery(#[from] SyncRecoveryError),
    #[error(transparent)]
    State(#[from] SyncStateRecoveryError),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncBatchPlanError {
    #[error("too many devices")]
    TooManyDevices,
    #[error("the sync store is full")]
    StoreFull,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPeer {
    pub seen: BTreeMap<String, i64>,
    pub at: i64,
    #[serde(default)]
    pub device: Option<String>,
    #[serde(default)]
    pub retired: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BasedChange {
    pub key: ItemKey,
    #[serde(default)]
    pub base: Option<Change>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldItem {
    pub key: ItemKey,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebasedItem {
    pub key: ItemKey,
    #[serde(default)]
    pub list: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSnapshot {
    pub format: i32,
    pub device: String,
    pub clock: Stamp,
    pub seen: BTreeMap<String, i64>,
    pub items: Vec<Change>,
    #[serde(default)]
    pub pending: Vec<BasedChange>,
    #[serde(default)]
    pub held: Vec<HeldItem>,
    #[serde(default)]
    pub peers: BTreeMap<String, SyncPeer>,
    #[serde(default)]
    pub heard: BTreeMap<String, i64>,
    #[serde(default)]
    pub heads: BTreeMap<String, Head>,
    #[serde(default)]
    pub reid_at: BTreeMap<String, i64>,
    #[serde(default)]
    pub reids: Vec<i64>,
    #[serde(default)]
    pub epoch: i64,
    #[serde(default)]
    pub reid_due: bool,
    #[serde(default)]
    pub rebased: Vec<RebasedItem>,
}

impl SyncSnapshot {
    pub fn encode_json(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }

    pub fn decode_json(bytes: &[u8]) -> serde_json::Result<Self> {
        serde_json::from_slice(bytes)
    }

    pub fn decode_supported_json(bytes: &[u8]) -> Result<Self, SnapshotDecodeError> {
        let snapshot = Self::decode_json(bytes)?;
        Self::ensure_supported(snapshot)
    }

    pub fn decode_supported_reader<R: Read>(reader: R) -> Result<Self, SnapshotDecodeError> {
        let snapshot = serde_json::from_reader(reader)?;
        Self::ensure_supported(snapshot)
    }

    fn ensure_supported(snapshot: Self) -> Result<Self, SnapshotDecodeError> {
        if snapshot.uses_newer_format() {
            return Err(SnapshotDecodeError::NewerFormat(snapshot.format));
        }
        Ok(snapshot)
    }

    pub fn uses_newer_format(&self) -> bool {
        self.format > SYNC_SNAPSHOT_FORMAT
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SnapshotDecodeError {
    #[error("the sync snapshot can't be read: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the sync snapshot is from a newer Prism (format {0})")]
    NewerFormat(i32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncFrame {
    #[serde(default)]
    pub changes: Vec<Change>,
    #[serde(default)]
    pub seen: BTreeMap<String, i64>,
    #[serde(default)]
    pub clock: Option<Stamp>,
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    pub bases: Vec<BasedChange>,
    #[serde(default)]
    pub delivered: Vec<ItemKey>,
    #[serde(default)]
    pub peer: Option<String>,
    #[serde(default)]
    pub peer_seen: Option<BTreeMap<String, i64>>,
    #[serde(default)]
    pub dropped: Vec<ItemKey>,
    #[serde(default)]
    pub epoch: i64,
    #[serde(default)]
    pub peer_device: Option<String>,
    #[serde(default)]
    pub forget: Vec<String>,
    #[serde(default)]
    pub reid_due: Option<bool>,
    #[serde(default)]
    pub rebased: Vec<RebasedItem>,
}

impl SyncFrame {
    pub fn encode_json(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }

    pub fn decode_json(bytes: &[u8]) -> serde_json::Result<Self> {
        serde_json::from_slice(bytes)
    }
}

#[derive(Debug)]
pub struct RecoveredSyncLog {
    pub frames: Vec<SyncFrame>,
    pub good_bytes: usize,
    pub total_bytes: usize,
}

impl RecoveredSyncLog {
    pub fn is_torn(&self) -> bool {
        self.good_bytes < self.total_bytes
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SyncLogDecodeError {
    #[error("sync log frame {frame_index} can't be read: {source}")]
    Frame {
        frame_index: usize,
        #[source]
        source: serde_json::Error,
    },
}

pub fn read_sync_log(bytes: &[u8]) -> Result<RecoveredSyncLog, SyncLogDecodeError> {
    let framed = Frames::read(bytes);
    let frames = framed
        .payloads
        .iter()
        .enumerate()
        .map(|(frame_index, payload)| {
            SyncFrame::decode_json(payload).map_err(|source| SyncLogDecodeError::Frame {
                frame_index,
                source,
            })
        })
        .collect::<Result<_, _>>()?;

    Ok(RecoveredSyncLog {
        frames,
        good_bytes: framed.good_bytes,
        total_bytes: framed.total_bytes,
    })
}

#[derive(Debug)]
pub struct SyncRecoveryData {
    pub snapshot: Option<SyncSnapshot>,
    pub log: RecoveredSyncLog,
}

impl SyncRecoveryData {
    pub fn replayable_frames(&self) -> impl Iterator<Item = &SyncFrame> {
        let epoch = self.snapshot.as_ref().map_or(0, |snapshot| snapshot.epoch);
        self.log
            .frames
            .iter()
            .filter(move |frame| frame.epoch >= epoch)
    }

    pub fn last_clock(&self) -> Option<Stamp> {
        let mut last = self
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.clock.clone());
        for frame in self.replayable_frames() {
            if let Some(clock) = &frame.clock {
                if last.as_ref().is_none_or(|saved| clock > saved) {
                    last = Some(clock.clone());
                }
            }
        }
        last
    }

    pub fn restore_state(
        self,
        new_device_id: impl FnOnce() -> String,
        now_ms: i64,
    ) -> Result<SyncRecoveredState, SyncStateRecoveryError> {
        let device = self
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.device.clone())
            .unwrap_or_else(new_device_id);
        if device.trim().is_empty() || device.encode_utf16().count() > MAX_DEVICE_ID_UTF16_UNITS {
            return Err(SyncStateRecoveryError::BadDeviceId);
        }

        let mut state = SyncRecoveredState::new(device);
        if let Some(snapshot) = self.snapshot {
            state.clock = Some(snapshot.clock);
            state.items = snapshot
                .items
                .into_iter()
                .map(|change| (change.key(), change))
                .collect();
            state.seen = snapshot.seen;
            state.pending = snapshot
                .pending
                .into_iter()
                .map(|based| (based.key, based.base))
                .collect();
            state.held_since = snapshot
                .held
                .into_iter()
                .map(|held| (held.key, held.at))
                .collect();
            state.peers = snapshot.peers;
            state.heard = snapshot.heard;
            state.heads = snapshot.heads;
            state.reid_at = snapshot.reid_at;
            state.reids = snapshot.reids;
            state.epoch = snapshot.epoch;
            state.reid_due = snapshot.reid_due;
            state.rebased = snapshot
                .rebased
                .into_iter()
                .filter_map(|rebased| rebased.list.map(|list| (rebased.key, list)))
                .collect();
            state.honor_waiting(now_ms);
        }

        for frame in self.log.frames {
            if frame.epoch >= state.epoch {
                state.apply_frame(frame);
            }
        }
        let initial_clock = Stamp {
            wall: 0,
            counter: 0,
            device: state.device.clone(),
        };
        let restored_clock = state.clock.as_ref().map(|saved| Stamp {
            wall: saved.wall,
            counter: saved.counter,
            device: state.device.clone(),
        });
        state.clock = Some(
            restored_clock
                .filter(|saved| saved > &initial_clock)
                .unwrap_or(initial_clock),
        );
        Ok(state)
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SyncStateRecoveryError {
    #[error("bad device id")]
    BadDeviceId,
    #[error("sync state has no clock")]
    MissingClock,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRecoveredState {
    pub device: String,
    pub clock: Option<Stamp>,
    pub items: BTreeMap<ItemKey, Change>,
    pub seen: BTreeMap<String, i64>,
    pub pending: BTreeMap<ItemKey, Option<Change>>,
    pub held_since: BTreeMap<ItemKey, i64>,
    pub peers: BTreeMap<String, SyncPeer>,
    pub heard: BTreeMap<String, i64>,
    pub heads: BTreeMap<String, Head>,
    pub reid_at: BTreeMap<String, i64>,
    pub reids: Vec<i64>,
    pub epoch: i64,
    pub reid_due: bool,
    pub retired_ids: BTreeSet<String>,
    pub retired_me: bool,
    pub rebased: BTreeMap<ItemKey, String>,
    pub clash_votes: BTreeMap<String, usize>,
    log_suspect: bool,
    log_bytes: usize,
}

impl SyncRecoveredState {
    /// Plans stateful batch decisions after envelope validation; this does not mutate or persist state.
    pub fn plan_batch(
        &self,
        batch: &SyncBatch,
        peer_key: &str,
        now_ms: i64,
        limits: &SyncBatchPlanLimits,
    ) -> Result<SyncBatchPlan, SyncBatchPlanError> {
        let mut partition =
            partition_sync_batch_changes(batch, &self.device, now_ms, limits.max_future_ms);
        let mut room = limits.max_retired.saturating_sub(
            self.items
                .values()
                .filter(|change| change.kind == RETIRED_KIND && change.value.is_some())
                .count(),
        );
        let mut marker_skips = 0;
        partition.usable.retain(|change| {
            let new_marker = change.kind == RETIRED_KIND
                && change.value.is_some()
                && self
                    .items
                    .get(&change.key())
                    .is_none_or(|current| current.value.is_none());
            if !new_marker {
                return true;
            }
            if room == 0 {
                marker_skips += 1;
                false
            } else {
                room -= 1;
                true
            }
        });
        partition.skipped += marker_skips;

        let mut live = self.live_ids(now_ms);
        live.insert(batch.device.clone());
        let mut retired_ids = self.retired_ids.clone();
        for change in &partition.usable {
            if change.kind == RETIRED_KIND
                && change.value.is_some()
                && change.id != self.device
                && !live.contains(&change.id)
            {
                retired_ids.insert(change.id.clone());
            }
        }

        let mut devices = self.seen.keys().cloned().collect::<BTreeSet<_>>();
        devices.extend(
            partition
                .counted
                .iter()
                .map(|change| change.stamp.device.clone()),
        );
        if !batch.more {
            devices.extend(partition.vector.keys().cloned());
        }
        devices.retain(|device| !retired_ids.contains(device));
        if devices.len() > limits.max_devices {
            return Err(SyncBatchPlanError::TooManyDevices);
        }

        let mut raise = BTreeMap::new();
        let mut retired_progress = BTreeMap::new();
        for change in &partition.counted {
            if retired_ids.contains(&change.stamp.device) {
                retired_progress
                    .entry(change.stamp.device.clone())
                    .and_modify(|sequence: &mut i64| *sequence = (*sequence).max(change.seq))
                    .or_insert(change.seq);
            } else {
                let floor = self
                    .seen
                    .get(&change.stamp.device)
                    .copied()
                    .unwrap_or(0)
                    .max(raise.get(&change.stamp.device).copied().unwrap_or(0));
                if change.seq > floor {
                    raise.insert(change.stamp.device.clone(), change.seq);
                }
            }
        }

        let mut winners: Vec<Change> = Vec::new();
        let mut winner_indices = BTreeMap::new();
        let mut proof = false;
        for change in &partition.usable {
            if change.stamp.device == self.device
                && (change.seq > self.seen.get(&self.device).copied().unwrap_or(0)
                    || (self.items.get(&change.key()) != Some(change)
                        && change_wins(change, self.items.get(&change.key()))))
            {
                proof = true;
            }
            let key = change.key();
            let existing_index = winner_indices.get(&key).copied();
            let current = existing_index
                .map(|index| &winners[index])
                .or_else(|| self.items.get(&key));
            if change_wins(change, current) {
                if let Some(index) = existing_index {
                    winners[index] = change.clone();
                } else {
                    winner_indices.insert(key, winners.len());
                    winners.push(change.clone());
                }
            }
        }

        let mut evidence = batch
            .your_head
            .as_ref()
            .zip(self.heads.get(&self.device))
            .is_some_and(|(given, mine)| given.seq == mine.seq && given != mine);
        if !batch.more {
            if partition.vector.get(&self.device).copied().unwrap_or(0)
                > self.seen.get(&self.device).copied().unwrap_or(0)
            {
                evidence = true;
            }
            for (device, sequence) in &partition.vector {
                if !retired_ids.contains(device) {
                    let floor = self
                        .seen
                        .get(device)
                        .copied()
                        .unwrap_or(0)
                        .max(raise.get(device).copied().unwrap_or(0));
                    if *sequence > floor {
                        raise.insert(device.clone(), *sequence);
                    }
                }
            }
        }

        let is_unknown = |kind: &str| {
            limits
                .known_kinds
                .as_ref()
                .is_some_and(|known| !kind.starts_with('_') && !known.contains(kind))
        };
        let replaced = winners.iter().fold(0_i128, |total, change| {
            total
                + self
                    .items
                    .get(&change.key())
                    .map_or(0, |current| sync_change_size(current) as i128)
        });
        let adding = winners
            .iter()
            .map(|change| sync_change_size(change) as i128)
            .sum::<i128>();
        let unknown_adding = winners.iter().fold(0_i128, |total, change| {
            total
                + if is_unknown(&change.kind) {
                    sync_change_size(change) as i128
                } else {
                    0
                }
                - if self
                    .items
                    .get(&change.key())
                    .is_some_and(|current| is_unknown(&current.kind))
                {
                    self.items
                        .get(&change.key())
                        .map_or(0, |current| sync_change_size(current) as i128)
                } else {
                    0
                }
        });
        let unknown_bytes = self
            .items
            .values()
            .filter(|change| is_unknown(&change.kind))
            .map(|change| sync_change_size(change) as i128)
            .sum::<i128>();
        let over_unknown = unknown_bytes + unknown_adding - limits.max_unknown_bytes as i128;
        let mut dropped = Vec::new();
        if over_unknown > 0 {
            let mut candidates = self
                .items
                .values()
                .filter(|change| {
                    is_unknown(&change.kind) && !winner_indices.contains_key(&change.key())
                })
                .collect::<Vec<_>>();
            candidates.sort_by(|left, right| left.stamp.cmp(&right.stamp));
            let mut freed = 0_i128;
            for change in candidates {
                if freed >= over_unknown {
                    break;
                }
                dropped.push(change.key());
                freed += sync_change_size(change) as i128;
            }
        }
        let dropped_bytes = dropped
            .iter()
            .filter_map(|key| self.items.get(key))
            .map(|change| sync_change_size(change) as i128)
            .sum::<i128>();
        let growth = adding - replaced - dropped_bytes;
        let total_bytes = self
            .items
            .values()
            .map(|change| sync_change_size(change) as i128)
            .sum::<i128>();
        if growth > 0
            && total_bytes + self.meta_bytes() as i128 + growth > limits.max_store_bytes as i128
        {
            return Err(SyncBatchPlanError::StoreFull);
        }
        winners.retain(|change| !dropped.contains(&change.key()));

        let peer_update = if !batch.more && batch.device != self.device {
            let peer_seen = partition.vector.clone();
            let current = self.peers.get(peer_key);
            (current.is_none_or(|peer| {
                peer.seen != peer_seen || peer.device.as_deref() != Some(batch.device.as_str())
            }))
            .then(|| SyncPeerUpdate {
                key: peer_key.to_owned(),
                seen: peer_seen,
                device: batch.device.clone(),
            })
        } else {
            None
        };
        let forget = if peer_update.is_some()
            && !self.peers.contains_key(peer_key)
            && self.peers.len() >= limits.max_peers
        {
            self.peers
                .iter()
                .min_by(|(left_key, left), (right_key, right)| {
                    left.at.cmp(&right.at).then(left_key.cmp(right_key))
                })
                .map(|(key, _)| vec![key.clone()])
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let bases = winners
            .iter()
            .filter(|change| {
                !change.kind.starts_with('_') && !self.pending.contains_key(&change.key())
            })
            .map(|change| BasedChange {
                key: change.key(),
                base: self.items.get(&change.key()).cloned(),
            })
            .collect();

        Ok(SyncBatchPlan {
            winners,
            bases,
            dropped,
            raise,
            retired_progress,
            retired_ids,
            peer_update,
            forget,
            skipped: partition.skipped,
            proof,
            evidence,
        })
    }

    fn new(device: String) -> Self {
        Self {
            device,
            clock: None,
            items: BTreeMap::new(),
            seen: BTreeMap::new(),
            pending: BTreeMap::new(),
            held_since: BTreeMap::new(),
            peers: BTreeMap::new(),
            heard: BTreeMap::new(),
            heads: BTreeMap::new(),
            reid_at: BTreeMap::new(),
            reids: Vec::new(),
            epoch: 0,
            reid_due: false,
            retired_ids: BTreeSet::new(),
            retired_me: false,
            rebased: BTreeMap::new(),
            clash_votes: BTreeMap::new(),
            log_suspect: false,
            log_bytes: 0,
        }
    }

    fn to_snapshot(&self) -> Result<SyncSnapshot, SyncStateRecoveryError> {
        Ok(SyncSnapshot {
            format: SYNC_SNAPSHOT_FORMAT,
            device: self.device.clone(),
            clock: self
                .clock
                .clone()
                .ok_or(SyncStateRecoveryError::MissingClock)?,
            seen: self.seen.clone(),
            items: self.items.values().cloned().collect(),
            pending: self
                .pending
                .iter()
                .map(|(key, base)| BasedChange {
                    key: key.clone(),
                    base: base.clone(),
                })
                .collect(),
            held: self
                .held_since
                .iter()
                .map(|(key, at)| HeldItem {
                    key: key.clone(),
                    at: *at,
                })
                .collect(),
            peers: self.peers.clone(),
            heard: self.heard.clone(),
            heads: self.heads.clone(),
            reid_at: self.reid_at.clone(),
            reids: self.reids.clone(),
            epoch: self.epoch,
            reid_due: self.reid_due,
            rebased: self
                .rebased
                .iter()
                .map(|(key, list)| RebasedItem {
                    key: key.clone(),
                    list: Some(list.clone()),
                })
                .collect(),
        })
    }

    fn meta_bytes(&self) -> u64 {
        let mut bytes = 0_u64;
        for device in self.seen.keys().chain(self.heard.keys()) {
            bytes = bytes.saturating_add(json_string_size(device) as u64 + 24);
        }
        for device in self.heads.keys() {
            bytes = bytes.saturating_add(json_string_size(device) as u64 + 120);
        }
        for (key, peer) in &self.peers {
            bytes = bytes.saturating_add(json_string_size(key) as u64 + 32);
            if let Some(device) = &peer.device {
                bytes = bytes.saturating_add(json_string_size(device) as u64);
            }
            for device in peer.seen.keys() {
                bytes = bytes.saturating_add(json_string_size(device) as u64 + 24);
            }
            for (device, digest) in &peer.retired {
                bytes = bytes.saturating_add(
                    json_string_size(device) as u64 + json_string_size(digest) as u64 + 8,
                );
            }
        }
        for peer in self.clash_votes.keys() {
            bytes = bytes.saturating_add(json_string_size(peer) as u64 + 16);
        }
        for peer in self.reid_at.keys() {
            bytes = bytes.saturating_add(json_string_size(peer) as u64 + 24);
        }
        bytes = bytes.saturating_add(self.reids.len() as u64 * 16);
        for (key, list) in &self.rebased {
            bytes = bytes.saturating_add(
                json_string_size(&key.kind) as u64
                    + json_string_size(&key.id) as u64
                    + json_string_size(list) as u64
                    + 16,
            );
        }
        bytes
    }

    pub fn checkpoint(&self, storage: &dyn SyncStorage) -> Result<(), SyncRecoveryError> {
        let snapshot = self.to_snapshot()?;
        storage.write_snapshot_stream(&mut |writer| {
            serde_json::to_writer(writer, &snapshot).map_err(io::Error::other)
        })?;
        storage.clear_log()?;
        Ok(())
    }

    pub fn apply_batch_plan(
        &mut self,
        storage: &dyn SyncStorage,
        plan: &SyncBatchPlan,
        at: i64,
        max_drift_ms: i64,
        floor_ms: i64,
    ) -> Result<Vec<Change>, SyncBatchApplyError> {
        if plan.winners.is_empty()
            && plan.raise.is_empty()
            && plan.dropped.is_empty()
            && plan.peer_update.is_none()
            && plan.forget.is_empty()
        {
            return Ok(Vec::new());
        }
        let clock = HybridClock::with_clock(
            self.device.clone(),
            move || at,
            self.clock.clone(),
            max_drift_ms,
            floor_ms,
        );
        for change in &plan.winners {
            clock.receive(&change.stamp);
        }
        let frame = SyncFrame {
            changes: plan.winners.clone(),
            seen: plan.raise.clone(),
            clock: Some(clock.last()),
            at,
            bases: plan.bases.clone(),
            delivered: Vec::new(),
            peer: plan.peer_update.as_ref().map(|update| update.key.clone()),
            peer_seen: plan.peer_update.as_ref().map(|update| update.seen.clone()),
            dropped: plan.dropped.clone(),
            epoch: self.epoch,
            peer_device: plan
                .peer_update
                .as_ref()
                .map(|update| update.device.clone()),
            forget: plan.forget.clone(),
            reid_due: None,
            rebased: Vec::new(),
        };
        self.append_frame(storage, &frame)?;
        self.apply_frame(frame);
        Ok(plan.winners.clone())
    }

    pub fn delivered(
        &mut self,
        storage: &dyn SyncStorage,
        keys: impl IntoIterator<Item = ItemKey>,
        at: i64,
    ) -> Result<Vec<ItemKey>, SyncBatchApplyError> {
        let delivered = keys
            .into_iter()
            .filter(|key| self.pending.contains_key(key))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        if delivered.is_empty() {
            return Ok(delivered);
        }
        let frame = SyncFrame {
            changes: Vec::new(),
            seen: BTreeMap::new(),
            clock: self.clock.clone(),
            at,
            bases: Vec::new(),
            delivered: delivered.clone(),
            peer: None,
            peer_seen: None,
            dropped: Vec::new(),
            epoch: self.epoch,
            peer_device: None,
            forget: Vec::new(),
            reid_due: None,
            rebased: Vec::new(),
        };
        self.append_frame(storage, &frame)?;
        self.apply_frame(frame);
        Ok(delivered)
    }

    pub fn compact(
        &mut self,
        storage: &dyn SyncStorage,
        now_ms: i64,
        list_parents: &BTreeMap<String, String>,
    ) -> Result<(), SyncCompactionError> {
        let mut compacted = self.clone();
        let active_peers = compacted
            .peers
            .values()
            .filter(|peer| now_ms.wrapping_sub(peer.at) < TOMBSTONE_KEEP_MS)
            .collect::<Vec<_>>();
        let expired = compacted
            .items
            .values()
            .filter(|change| {
                change.value.is_none()
                    && now_ms.wrapping_sub(
                        compacted
                            .held_since
                            .get(&change.key())
                            .copied()
                            .unwrap_or(now_ms),
                    ) >= TOMBSTONE_KEEP_MS
                    && active_peers.iter().all(|peer| {
                        peer.seen.get(&change.stamp.device).copied().unwrap_or(0) >= change.seq
                    })
            })
            .map(|change| change.key())
            .collect::<BTreeSet<_>>();
        let gone_parents = expired.clone();
        for key in &expired {
            compacted.forget(key);
        }
        for (entry_kind, parent_kind) in list_parents {
            let order_kind = format!("{entry_kind}#order");
            let value_kind = format!("{entry_kind}#value");
            let related = compacted
                .items
                .values()
                .filter(|change| {
                    let list_id = if change.kind == order_kind {
                        change.id.as_str()
                    } else if change.kind == *entry_kind || change.kind == value_kind {
                        change.id.split('/').next().unwrap_or(&change.id)
                    } else {
                        return false;
                    };
                    gone_parents.contains(&ItemKey {
                        kind: parent_kind.clone(),
                        id: list_id.to_owned(),
                    })
                })
                .map(|change| change.key())
                .collect::<Vec<_>>();
            for key in related {
                compacted.forget(&key);
            }
        }

        let origins = compacted
            .items
            .values()
            .map(|change| change.stamp.device.clone())
            .collect::<BTreeSet<_>>();
        let mut devices = compacted.seen.keys().cloned().collect::<BTreeSet<_>>();
        devices.extend(compacted.heard.keys().cloned());
        let quiet = devices
            .into_iter()
            .filter(|device| {
                device != &compacted.device
                    && !origins.contains(device)
                    && now_ms.wrapping_sub(
                        compacted
                            .heard
                            .get(device)
                            .copied()
                            .unwrap_or(0)
                            .max(compacted.peers.get(device).map_or(0, |peer| peer.at)),
                    ) >= TOMBSTONE_KEEP_MS
            })
            .collect::<Vec<_>>();
        for device in quiet {
            compacted.seen.remove(&device);
            compacted.heard.remove(&device);
            compacted.heads.remove(&device);
        }

        let quiet_peers = compacted
            .peers
            .iter()
            .filter(|(_, peer)| now_ms.wrapping_sub(peer.at) >= TOMBSTONE_KEEP_MS)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for peer in quiet_peers {
            compacted.drop_peer(&peer);
        }

        let active_peers = compacted
            .peers
            .values()
            .filter(|peer| now_ms.wrapping_sub(peer.at) < TOMBSTONE_KEEP_MS)
            .map(|peer| peer.retired.clone())
            .collect::<Vec<_>>();
        let retired = compacted.retired_ids.iter().cloned().collect::<Vec<_>>();
        for id in retired {
            if !origins.contains(&id)
                && active_peers
                    .iter()
                    .all(|retired| retired.get(&id).map(String::as_str) == Some("0"))
            {
                compacted.retired_ids.remove(&id);
                compacted.forget(&ItemKey {
                    kind: RETIRED_KIND.to_owned(),
                    id,
                });
            }
        }

        let snapshot = compacted.to_snapshot()?;
        storage.write_snapshot_stream(&mut |writer| {
            serde_json::to_writer(writer, &snapshot).map_err(io::Error::other)
        })?;
        *self = compacted;
        if let Err(error) = storage.clear_log() {
            self.log_suspect = true;
            return Err(error.into());
        }
        self.log_bytes = 0;
        self.log_suspect = false;
        Ok(())
    }

    fn append_frame(
        &mut self,
        storage: &dyn SyncStorage,
        frame: &SyncFrame,
    ) -> Result<(), SyncBatchApplyError> {
        let encoded = Frames::encode(&frame.encode_json()?)?;
        if self.log_suspect {
            self.checkpoint(storage)?;
            self.log_suspect = false;
            self.log_bytes = 0;
        }
        if let Err(error) = storage.append_log(&encoded) {
            self.log_suspect = true;
            return Err(error.into());
        }
        self.log_bytes += encoded.len();
        Ok(())
    }

    fn apply_frame(&mut self, frame: SyncFrame) {
        for key in frame.dropped {
            self.forget(&key);
        }
        for based in frame.bases {
            self.pending.insert(based.key, based.base);
        }
        for change in &frame.changes {
            self.hold(change, frame.at);
        }
        for (device, sequence) in frame.seen {
            let current = self.seen.get(&device).copied().unwrap_or(0);
            if sequence > current {
                self.seen.insert(device, sequence);
            }
        }
        for peer in frame.forget {
            self.peers.remove(&peer);
            self.reid_at.remove(&peer);
            self.clash_votes.remove(&peer);
        }
        if let (Some(peer), Some(seen)) = (frame.peer, frame.peer_seen) {
            let retired = self
                .peers
                .get(&peer)
                .map_or_else(BTreeMap::new, |existing| existing.retired.clone());
            self.peers.insert(
                peer,
                SyncPeer {
                    seen,
                    at: frame.at,
                    device: frame.peer_device,
                    retired,
                },
            );
        }
        self.retire_from(&frame.changes, frame.at);
        for key in frame.delivered {
            self.pending.remove(&key);
        }
        if let Some(reid_due) = frame.reid_due {
            self.reid_due = reid_due;
        }
        for rebased in frame.rebased {
            if let Some(list) = rebased.list {
                self.rebased.insert(rebased.key, list);
            } else {
                self.rebased.remove(&rebased.key);
            }
        }
        if let Some(clock) = frame.clock {
            if self.clock.as_ref().is_none_or(|current| clock > *current) {
                self.clock = Some(clock);
            }
        }
    }

    fn hold(&mut self, change: &Change, at: i64) {
        let key = change.key();
        if self
            .items
            .get(&key)
            .is_none_or(|current| change.stamp > current.stamp)
        {
            self.items.insert(key.clone(), change.clone());
            if change.value.is_none() {
                self.held_since.insert(key, at);
            } else {
                self.held_since.remove(&key);
            }
        }
        if !self.retired_ids.contains(&change.stamp.device) {
            let sequence = self.seen.get(&change.stamp.device).copied().unwrap_or(0);
            if change.seq > sequence {
                self.seen.insert(change.stamp.device.clone(), change.seq);
            }
        }
        let head_sequence = self
            .heads
            .get(&change.stamp.device)
            .map_or(0, |head| head.seq);
        if change.seq >= head_sequence {
            self.heads
                .insert(change.stamp.device.clone(), Head::of(change));
        }
        if change.stamp.device != self.device {
            let heard = self.heard.get(&change.stamp.device).copied().unwrap_or(0);
            if at > heard {
                self.heard.insert(change.stamp.device.clone(), at);
            }
        }
    }

    fn retire_from(&mut self, changes: &[Change], at: i64) {
        let live_ids = self.live_ids(at);
        for change in changes {
            if change.kind != RETIRED_KIND
                || change.value.is_none()
                || self.items.get(&change.key()) != Some(change)
            {
                continue;
            }
            if change.id == self.device {
                self.retired_me = true;
            } else if !live_ids.contains(&change.id) {
                self.retire(&change.id);
            }
        }
    }

    fn honor_waiting(&mut self, at: i64) {
        let live_ids = self.live_ids(at);
        let markers = self
            .items
            .values()
            .filter(|change| change.kind == RETIRED_KIND && change.value.is_some())
            .map(|change| change.id.clone())
            .collect::<Vec<_>>();
        for id in markers {
            if self.retired_ids.contains(&id) {
                continue;
            }
            if id == self.device {
                self.retired_me = true;
            } else if !live_ids.contains(&id) {
                self.retire(&id);
            }
        }
    }

    fn live_ids(&self, at: i64) -> BTreeSet<String> {
        self.peers
            .values()
            .filter(|peer| at.wrapping_sub(peer.at) < TOMBSTONE_KEEP_MS)
            .filter_map(|peer| peer.device.as_ref())
            .filter(|device| **device != self.device)
            .cloned()
            .collect()
    }

    fn retire(&mut self, id: &str) {
        self.seen.remove(id);
        self.heads.remove(id);
        self.retired_ids.insert(id.to_owned());
    }

    fn forget(&mut self, key: &ItemKey) {
        self.items.remove(key);
        self.held_since.remove(key);
        self.pending.remove(key);
    }

    fn drop_peer(&mut self, peer: &str) {
        self.peers.remove(peer);
        self.reid_at.remove(peer);
        self.clash_votes.remove(peer);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SyncRecoveryError {
    #[error("sync storage can't be read: {0}")]
    Storage(#[from] io::Error),
    #[error(transparent)]
    Snapshot(#[from] SnapshotDecodeError),
    #[error(transparent)]
    Log(#[from] SyncLogDecodeError),
    #[error(transparent)]
    State(#[from] SyncStateRecoveryError),
}

pub fn read_sync_recovery(
    storage: &dyn SyncStorage,
) -> Result<SyncRecoveryData, SyncRecoveryError> {
    let snapshot = storage
        .open_snapshot()?
        .map(SyncSnapshot::decode_supported_reader)
        .transpose()?;
    let log = read_sync_log(&storage.read_log()?)?;
    Ok(SyncRecoveryData { snapshot, log })
}

pub fn open_sync_state(
    storage: &dyn SyncStorage,
    new_device_id: impl FnOnce() -> String,
    now_ms: i64,
) -> Result<SyncRecoveredState, SyncRecoveryError> {
    let recovery = read_sync_recovery(storage)?;
    let checkpoint_needed = recovery.snapshot.is_none() || recovery.log.is_torn();
    let log_bytes = recovery.log.total_bytes;
    let mut state = recovery.restore_state(new_device_id, now_ms)?;
    if checkpoint_needed {
        state.checkpoint(storage)?;
    } else {
        state.log_bytes = log_bytes;
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemorySyncStorage;
    use std::io;

    struct FailingAppendStorage;

    impl SyncStorage for FailingAppendStorage {
        fn read_snapshot(&self) -> io::Result<Option<Vec<u8>>> {
            Ok(None)
        }

        fn write_snapshot(&self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }

        fn read_log(&self) -> io::Result<Vec<u8>> {
            Ok(Vec::new())
        }

        fn append_log(&self, _: &[u8]) -> io::Result<()> {
            Err(io::Error::other("injected append failure"))
        }

        fn clear_log(&self) -> io::Result<()> {
            Ok(())
        }

        fn flag(&self, _: &str) -> io::Result<bool> {
            Ok(false)
        }

        fn set_flag(&self, _: &str, _: bool) -> io::Result<()> {
            Ok(())
        }
    }

    const FORMAT_2_SAMPLE: &str = r#"{
        "format":2,
        "device":"phone",
        "clock":{"wall":1700000000000,"counter":2,"device":"phone"},
        "seen":{"phone":4},
        "items":[{"seq":4,"kind":"playlist","id":"favorites","stamp":{"wall":1700000000000,"counter":2,"device":"phone"},"value":null}],
        "pending":[],
        "held":[],
        "peers":{},
        "heard":{},
        "heads":{},
        "reidAt":{},
        "reids":[],
        "epoch":0,
        "reidDue":false,
        "rebased":[],
        "futureField":"ignored"
    }"#;

    #[test]
    fn decodes_format_2_snapshot_and_emits_default_fields() {
        let snapshot = SyncSnapshot::decode_json(FORMAT_2_SAMPLE.as_bytes()).unwrap();
        assert_eq!(snapshot.format, SYNC_SNAPSHOT_FORMAT);
        assert!(!snapshot.uses_newer_format());
        assert_eq!(snapshot.items[0].id, "favorites");

        let encoded: serde_json::Value =
            serde_json::from_slice(&snapshot.encode_json().unwrap()).unwrap();
        assert_eq!(encoded["reidAt"], serde_json::json!({}));
        assert_eq!(encoded["reidDue"], false);
        assert_eq!(encoded["rebased"], serde_json::json!([]));
        assert_eq!(encoded["items"][0]["value"], serde_json::Value::Null);
    }

    #[test]
    fn newer_snapshot_format_is_detected_without_rejecting_decode() {
        let mut snapshot = SyncSnapshot::decode_json(FORMAT_2_SAMPLE.as_bytes()).unwrap();
        snapshot.format = SYNC_SNAPSHOT_FORMAT + 1;
        assert!(snapshot.uses_newer_format());

        assert!(matches!(
            SyncSnapshot::decode_supported_json(&snapshot.encode_json().unwrap()),
            Err(SnapshotDecodeError::NewerFormat(3))
        ));
    }

    #[test]
    fn frame_uses_kotlin_camel_case_fields_and_keeps_null_defaults() {
        let frame = SyncFrame {
            changes: Vec::new(),
            seen: BTreeMap::new(),
            clock: None,
            at: 0,
            bases: Vec::new(),
            delivered: Vec::new(),
            peer: None,
            peer_seen: None,
            dropped: Vec::new(),
            epoch: 0,
            peer_device: None,
            forget: Vec::new(),
            reid_due: None,
            rebased: Vec::new(),
        };

        let encoded: serde_json::Value =
            serde_json::from_slice(&frame.encode_json().unwrap()).unwrap();
        assert_eq!(encoded["peerSeen"], serde_json::Value::Null);
        assert_eq!(encoded["peerDevice"], serde_json::Value::Null);
        assert_eq!(encoded["reidDue"], serde_json::Value::Null);
        assert!(SyncFrame::decode_json(&frame.encode_json().unwrap()).is_ok());
    }

    #[test]
    fn sync_log_decodes_intact_frames_and_drops_only_a_torn_tail() {
        let frame = SyncFrame {
            changes: Vec::new(),
            seen: BTreeMap::new(),
            clock: None,
            at: 0,
            bases: Vec::new(),
            delivered: Vec::new(),
            peer: None,
            peer_seen: None,
            dropped: Vec::new(),
            epoch: 0,
            peer_device: None,
            forget: Vec::new(),
            reid_due: None,
            rebased: Vec::new(),
        };
        let payload = frame.encode_json().unwrap();
        let encoded = Frames::encode(&payload).unwrap();
        let mut log = encoded.clone();
        log.extend_from_slice(&[0, 0, 0]);

        let recovered = read_sync_log(&log).unwrap();
        assert_eq!(recovered.frames, [frame]);
        assert_eq!(recovered.good_bytes, encoded.len());
        assert!(recovered.is_torn());
    }

    #[test]
    fn sync_log_reports_a_complete_frame_with_invalid_json() {
        let encoded = Frames::encode(b"{").unwrap();
        assert!(matches!(
            read_sync_log(&encoded),
            Err(SyncLogDecodeError::Frame { frame_index: 0, .. })
        ));
    }

    #[test]
    fn recovery_reads_snapshot_and_valid_log_prefix_from_storage() {
        let storage = MemorySyncStorage::default();
        storage.write_snapshot(FORMAT_2_SAMPLE.as_bytes()).unwrap();
        let frame = Frames::encode(b"{}").unwrap();
        storage.append_log(&frame).unwrap();
        storage.append_log(&[0, 0, 0]).unwrap();

        let recovery = read_sync_recovery(&storage).unwrap();
        assert_eq!(recovery.snapshot.unwrap().format, SYNC_SNAPSHOT_FORMAT);
        assert_eq!(recovery.log.frames.len(), 1);
        assert_eq!(recovery.log.good_bytes, frame.len());
        assert!(recovery.log.is_torn());
    }

    #[test]
    fn recovery_rejects_a_newer_snapshot_before_parsing_the_log() {
        let storage = MemorySyncStorage::default();
        let mut snapshot = SyncSnapshot::decode_json(FORMAT_2_SAMPLE.as_bytes()).unwrap();
        snapshot.format += 1;
        storage
            .write_snapshot(&snapshot.encode_json().unwrap())
            .unwrap();
        storage.append_log(&Frames::encode(b"{").unwrap()).unwrap();

        assert!(matches!(
            read_sync_recovery(&storage),
            Err(SyncRecoveryError::Snapshot(
                SnapshotDecodeError::NewerFormat(3)
            ))
        ));
    }

    #[test]
    fn recovery_skips_old_epoch_frames_and_keeps_the_latest_clock() {
        let mut snapshot = SyncSnapshot::decode_json(FORMAT_2_SAMPLE.as_bytes()).unwrap();
        snapshot.epoch = 5;
        snapshot.clock.wall = 100;

        let frame = |epoch, wall| {
            let mut frame: SyncFrame = serde_json::from_value(serde_json::json!({})).unwrap();
            frame.epoch = epoch;
            frame.clock = Some(Stamp {
                wall,
                counter: 0,
                device: "phone".to_owned(),
            });
            frame
        };
        let recovery = SyncRecoveryData {
            snapshot: Some(snapshot),
            log: RecoveredSyncLog {
                frames: vec![frame(4, 200), frame(5, 90), frame(5, 150)],
                good_bytes: 0,
                total_bytes: 0,
            },
        };

        assert_eq!(
            recovery
                .replayable_frames()
                .map(|frame| frame.epoch)
                .collect::<Vec<_>>(),
            [5, 5]
        );
        assert_eq!(recovery.last_clock().unwrap().wall, 150);
    }

    #[test]
    fn state_restore_replays_snapshot_and_current_epoch_frames_in_order() {
        let mut snapshot = SyncSnapshot::decode_json(FORMAT_2_SAMPLE.as_bytes()).unwrap();
        snapshot.epoch = 2;
        snapshot.seen.insert("old".to_owned(), 9);
        snapshot.heads.insert(
            "old".to_owned(),
            Head {
                seq: 9,
                stamp: Stamp {
                    wall: 1,
                    counter: 0,
                    device: "old".to_owned(),
                },
                digest: "old-head".to_owned(),
            },
        );
        snapshot.pending.push(BasedChange {
            key: ItemKey {
                kind: "playlist".to_owned(),
                id: "pending".to_owned(),
            },
            base: None,
        });
        snapshot.held.push(HeldItem {
            key: ItemKey {
                kind: "playlist".to_owned(),
                id: "favorites".to_owned(),
            },
            at: 77,
        });
        snapshot.peers.insert(
            "stale-connection".to_owned(),
            SyncPeer {
                seen: BTreeMap::new(),
                at: 1,
                device: Some("old-device".to_owned()),
                retired: BTreeMap::new(),
            },
        );
        snapshot.reid_at.insert("stale-connection".to_owned(), 1);
        snapshot.rebased.push(RebasedItem {
            key: ItemKey {
                kind: "playlist".to_owned(),
                id: "list".to_owned(),
            },
            list: Some("old-list".to_owned()),
        });

        let change = |seq, kind: &str, id: &str, wall, value: Option<&str>| {
            serde_json::json!({
                "seq": seq,
                "kind": kind,
                "id": id,
                "stamp": {"wall": wall, "counter": 0, "device": "peer"},
                "value": value
            })
        };
        let stale = serde_json::from_value(serde_json::json!({
            "epoch": 1,
            "at": 500,
            "changes": [change(1, "playlist", "ignored", 2000, Some("stale"))],
            "clock": {"wall": 3000, "counter": 0, "device": "peer"}
        }))
        .unwrap();
        let at = 1_700_000_000_200_i64;
        let current = serde_json::from_value(serde_json::json!({
            "epoch": 2,
            "at": at,
            "changes": [
                change(5, "playlist", "pending", 1700000000100_i64, Some("new")),
                change(6, "playlist", "removed", 1700000000101_i64, None),
                change(7, RETIRED_KIND, "old", 1700000000102_i64, Some("1")),
                change(8, RETIRED_KIND, "tablet", 1700000000103_i64, Some("1")),
                change(9, RETIRED_KIND, "phone", 1700000000104_i64, Some("1"))
            ],
            "seen": {"peer": 10, "old": 12},
            "bases": [{"key": {"kind": "playlist", "id": "pending"}, "base": null}],
            "delivered": [{"kind": "playlist", "id": "pending"}],
            "dropped": [{"kind": "playlist", "id": "favorites"}],
            "peer": "new-connection",
            "peerSeen": {"phone": 5},
            "peerDevice": "tablet",
            "forget": ["stale-connection"],
            "reidDue": true,
            "rebased": [
                {"key": {"kind": "playlist", "id": "list"}, "list": null},
                {"key": {"kind": "playlist", "id": "another-list"}, "list": "encoded-state"}
            ],
            "clock": {"wall": 1700000000500_i64, "counter": 1, "device": "previous-device"}
        }))
        .unwrap();
        let recovery = SyncRecoveryData {
            snapshot: Some(snapshot),
            log: RecoveredSyncLog {
                frames: vec![stale, current],
                good_bytes: 0,
                total_bytes: 0,
            },
        };

        let state = recovery.restore_state(|| "unused".to_owned(), at).unwrap();
        let pending = ItemKey {
            kind: "playlist".to_owned(),
            id: "pending".to_owned(),
        };
        let removed = ItemKey {
            kind: "playlist".to_owned(),
            id: "removed".to_owned(),
        };
        let favorites = ItemKey {
            kind: "playlist".to_owned(),
            id: "favorites".to_owned(),
        };
        assert_eq!(state.device, "phone");
        assert_eq!(state.epoch, 2);
        assert_eq!(state.items[&pending].value.as_deref(), Some("new"));
        assert_eq!(state.items[&removed].value, None);
        assert!(!state.items.contains_key(&favorites));
        assert!(!state.items.contains_key(&ItemKey {
            kind: "playlist".to_owned(),
            id: "ignored".to_owned()
        }));
        assert!(!state.pending.contains_key(&pending));
        assert_eq!(state.held_since[&removed], at);
        assert!(!state.held_since.contains_key(&favorites));
        assert_eq!(state.seen["peer"], 10);
        assert!(!state.seen.contains_key("old"));
        assert!(!state.heads.contains_key("old"));
        assert!(state.retired_ids.contains("old"));
        assert!(!state.retired_ids.contains("tablet"));
        assert!(state.retired_me);
        assert!(!state.peers.contains_key("stale-connection"));
        assert_eq!(
            state.peers["new-connection"].device.as_deref(),
            Some("tablet")
        );
        assert!(!state.reid_at.contains_key("stale-connection"));
        assert!(state.reid_due);
        assert!(!state.rebased.contains_key(&ItemKey {
            kind: "playlist".to_owned(),
            id: "list".to_owned()
        }));
        assert_eq!(
            state.rebased[&ItemKey {
                kind: "playlist".to_owned(),
                id: "another-list".to_owned()
            }],
            "encoded-state"
        );
        let clock = state.clock.unwrap();
        assert_eq!(clock.wall, 1700000000500_i64);
        assert_eq!(clock.device, "phone");
    }

    #[test]
    fn state_restore_validates_device_id_only_when_creating_a_store() {
        let empty = || SyncRecoveryData {
            snapshot: None,
            log: RecoveredSyncLog {
                frames: Vec::new(),
                good_bytes: 0,
                total_bytes: 0,
            },
        };
        let state = empty().restore_state(|| "created".to_owned(), 0).unwrap();
        assert_eq!(
            state.clock,
            Some(Stamp {
                wall: 0,
                counter: 0,
                device: "created".to_owned()
            })
        );
        assert!(matches!(
            empty().restore_state(|| " ".to_owned(), 0),
            Err(SyncStateRecoveryError::BadDeviceId)
        ));
        let long_device = "d".repeat(MAX_DEVICE_ID_UTF16_UNITS + 1);
        assert!(matches!(
            empty().restore_state(|| long_device, 0),
            Err(SyncStateRecoveryError::BadDeviceId)
        ));
    }

    #[test]
    fn batch_plan_applies_marker_and_device_limits_and_resolves_winners() {
        let mut state = SyncRecoveredState::new("phone".to_owned());
        state.seen.insert("phone".to_owned(), 1);
        state.clock = Some(Stamp {
            wall: 50,
            counter: 0,
            device: "phone".to_owned(),
        });
        let existing = Change {
            seq: 1,
            kind: "playlist".to_owned(),
            id: "favorites".to_owned(),
            stamp: Stamp {
                wall: 50,
                counter: 0,
                device: "peer".to_owned(),
            },
            value: Some("old".to_owned()),
        };
        state.items.insert(existing.key(), existing.clone());
        let legacy = Change {
            seq: 1,
            kind: "future-kind".to_owned(),
            id: "retained".to_owned(),
            stamp: Stamp {
                wall: 1,
                counter: 0,
                device: "legacy".to_owned(),
            },
            value: Some("unknown".to_owned()),
        };
        state.items.insert(legacy.key(), legacy.clone());
        state.peers.insert(
            "old-peer".to_owned(),
            SyncPeer {
                seen: BTreeMap::new(),
                at: 1,
                device: Some("old-device".to_owned()),
                retired: BTreeMap::from([("retired".to_owned(), "digest".to_owned())]),
            },
        );
        state.peers.insert(
            "newer-peer".to_owned(),
            SyncPeer {
                seen: BTreeMap::new(),
                at: 2,
                device: Some("newer-device".to_owned()),
                retired: BTreeMap::new(),
            },
        );
        state.reid_at.insert("old-peer".to_owned(), 1);
        state.clash_votes.insert("old-peer".to_owned(), 1);

        let incoming = |seq, kind: &str, id: &str, wall, value: Option<&str>| Change {
            seq,
            kind: kind.to_owned(),
            id: id.to_owned(),
            stamp: Stamp {
                wall,
                counter: 0,
                device: "peer".to_owned(),
            },
            value: value.map(str::to_owned),
        };
        let batch = SyncBatch {
            device: "peer".to_owned(),
            changes: vec![
                incoming(3, "playlist", "favorites", 60, Some("winner")),
                incoming(5, "playlist", "favorites", 40, Some("loser")),
                incoming(2, "playlist", "future", 1_000, Some("skipped")),
                incoming(4, RETIRED_KIND, "old-device", 70, Some("1")),
                incoming(6, "playlist", "z-key", 61, Some("first")),
                incoming(7, "playlist", "a-key", 62, Some("second")),
                incoming(8, "playlist", "z-key", 63, Some("replacement")),
            ],
            seen: BTreeMap::from([("phone".to_owned(), 2), ("peer".to_owned(), 5)]),
            protocol: 2,
            answers: Some("hello".to_owned()),
            more: false,
            your_head: None,
        };

        let limits = SyncBatchPlanLimits {
            max_future_ms: 10,
            max_retired: 0,
            max_devices: 2,
            max_peers: 2,
            max_unknown_bytes: 0,
            max_store_bytes: 100_000,
            known_kinds: Some(BTreeSet::from(["playlist".to_owned()])),
        };
        let plan = state.plan_batch(&batch, "new-peer", 100, &limits).unwrap();
        assert_eq!(plan.winners.len(), 3);
        assert_eq!(plan.winners[0].value.as_deref(), Some("winner"));
        assert_eq!(plan.winners[1].id, "z-key");
        assert_eq!(plan.winners[1].value.as_deref(), Some("replacement"));
        assert_eq!(plan.winners[2].id, "a-key");
        assert_eq!(plan.skipped, 2);
        assert_eq!(plan.dropped, [legacy.key()]);
        assert_eq!(plan.forget, ["old-peer"]);
        assert_eq!(plan.peer_update.as_ref().unwrap().device, "peer");
        assert_eq!(
            plan.raise,
            BTreeMap::from([("peer".to_owned(), 8), ("phone".to_owned(), 2)])
        );
        assert!(plan.retired_ids.is_empty());
        assert!(plan.evidence);
        assert!(matches!(
            state.plan_batch(
                &batch,
                "new-peer",
                100,
                &SyncBatchPlanLimits {
                    max_devices: 1,
                    ..limits.clone()
                }
            ),
            Err(SyncBatchPlanError::TooManyDevices)
        ));
        assert!(matches!(
            state.plan_batch(
                &batch,
                "new-peer",
                100,
                &SyncBatchPlanLimits {
                    max_store_bytes: 1,
                    ..limits.clone()
                }
            ),
            Err(SyncBatchPlanError::StoreFull)
        ));

        let unchanged_items = state.items.clone();
        let unchanged_seen = state.seen.clone();
        state.checkpoint(&FailingAppendStorage).unwrap();
        assert!(matches!(
            state.apply_batch_plan(
                &FailingAppendStorage,
                &plan,
                100,
                HybridClock::MAX_DRIFT_MS,
                0
            ),
            Err(SyncBatchApplyError::Storage(_))
        ));
        assert_eq!(state.items, unchanged_items);
        assert_eq!(state.seen, unchanged_seen);

        let storage = MemorySyncStorage::default();
        let applied = state
            .apply_batch_plan(&storage, &plan, 100, HybridClock::MAX_DRIFT_MS, 0)
            .unwrap();
        assert_eq!(applied.len(), 3);
        let recovered = open_sync_state(&storage, || "unused".to_owned(), 100).unwrap();
        assert_eq!(
            recovered.items[&ItemKey {
                kind: "playlist".to_owned(),
                id: "favorites".to_owned()
            }]
                .value
                .as_deref(),
            Some("winner")
        );
        assert_eq!(recovered.seen["peer"], 8);
        assert_eq!(recovered.seen["phone"], 2);
        assert_eq!(recovered.pending.len(), 3);
        assert!(!recovered.items.contains_key(&legacy.key()));
        assert!(!recovered.peers.contains_key("old-peer"));
        assert!(recovered.peers.contains_key("new-peer"));
        assert!(recovered.peers.contains_key("newer-peer"));
        assert!(!state.reid_at.contains_key("old-peer"));
        assert!(!state.clash_votes.contains_key("old-peer"));
    }

    #[test]
    fn delivery_is_durable_idempotent_and_atomic_on_append_failure() {
        let mut state = SyncRecoveredState::new("phone".to_owned());
        state.clock = Some(Stamp {
            wall: 100,
            counter: 0,
            device: "phone".to_owned(),
        });
        let key = ItemKey {
            kind: "playlist".to_owned(),
            id: "favorites".to_owned(),
        };
        state.pending.insert(key.clone(), None);

        state.checkpoint(&FailingAppendStorage).unwrap();
        assert!(matches!(
            state.delivered(&FailingAppendStorage, [key.clone()], 101),
            Err(SyncBatchApplyError::Storage(_))
        ));
        assert!(state.pending.contains_key(&key));

        let storage = MemorySyncStorage::default();
        assert_eq!(
            state
                .delivered(&storage, [key.clone(), key.clone()], 101)
                .unwrap(),
            vec![key.clone()]
        );
        assert!(!state.pending.contains_key(&key));
        let log_size = storage.log_size();
        assert!(state.delivered(&storage, [key], 102).unwrap().is_empty());
        assert_eq!(storage.log_size(), log_size);

        let recovered = open_sync_state(&storage, || "unused".to_owned(), 102).unwrap();
        assert!(recovered.pending.is_empty());
    }

    #[test]
    fn compaction_prunes_acknowledged_tombstones_list_children_and_quiet_records() {
        let now = TOMBSTONE_KEEP_MS + 1_000;
        let mut state = SyncRecoveredState::new("phone".to_owned());
        state.clock = Some(Stamp {
            wall: now,
            counter: 0,
            device: "phone".to_owned(),
        });
        let make_change = |kind: &str, id: &str, origin: &str, value: Option<&str>| Change {
            seq: 1,
            kind: kind.to_owned(),
            id: id.to_owned(),
            stamp: Stamp {
                wall: 1,
                counter: 0,
                device: origin.to_owned(),
            },
            value: value.map(str::to_owned),
        };
        let tombstone = make_change("playlist", "gone", "device-a", None);
        let tombstone_key = tombstone.key();
        state.items.insert(tombstone_key.clone(), tombstone);
        state.held_since.insert(tombstone_key, 0);
        for change in [
            make_change("playlist.song", "gone/song", "device-a", Some("song")),
            make_change(
                "playlist.song#value",
                "gone/song",
                "device-a",
                Some("value"),
            ),
            make_change("playlist.song#order", "gone", "device-a", Some("order")),
            make_change("playlist.song", "keep/song", "device-a", Some("keep")),
        ] {
            state.items.insert(change.key(), change);
        }
        state.seen.insert("device-a".to_owned(), 1);
        state.seen.insert("quiet-device".to_owned(), 2);
        state.heard.insert("quiet-device".to_owned(), 0);
        state.heads.insert(
            "quiet-device".to_owned(),
            Head {
                seq: 2,
                stamp: Stamp {
                    wall: 2,
                    counter: 0,
                    device: "quiet-device".to_owned(),
                },
                digest: "head".to_owned(),
            },
        );
        state.peers.insert(
            "active-peer".to_owned(),
            SyncPeer {
                seen: BTreeMap::from([("device-a".to_owned(), 1)]),
                at: now - 1_000,
                device: Some("peer-device".to_owned()),
                retired: BTreeMap::from([("retired-device".to_owned(), "0".to_owned())]),
            },
        );
        state.peers.insert(
            "quiet-peer".to_owned(),
            SyncPeer {
                seen: BTreeMap::new(),
                at: 0,
                device: None,
                retired: BTreeMap::new(),
            },
        );
        state.reid_at.insert("quiet-peer".to_owned(), 1);
        state.clash_votes.insert("quiet-peer".to_owned(), 1);
        state.retired_ids.insert("retired-device".to_owned());
        state.items.insert(
            ItemKey {
                kind: RETIRED_KIND.to_owned(),
                id: "retired-device".to_owned(),
            },
            make_change(RETIRED_KIND, "retired-device", "phone", Some("1")),
        );

        let storage = MemorySyncStorage::default();
        state.checkpoint(&storage).unwrap();
        storage.append_log(&Frames::encode(b"{}").unwrap()).unwrap();
        state
            .compact(
                &storage,
                now,
                &BTreeMap::from([("playlist.song".to_owned(), "playlist".to_owned())]),
            )
            .unwrap();

        assert!(!state.items.contains_key(&ItemKey {
            kind: "playlist".to_owned(),
            id: "gone".to_owned()
        }));
        assert!(!state.items.contains_key(&ItemKey {
            kind: "playlist.song".to_owned(),
            id: "gone/song".to_owned()
        }));
        assert!(!state.items.contains_key(&ItemKey {
            kind: "playlist.song#value".to_owned(),
            id: "gone/song".to_owned()
        }));
        assert!(!state.items.contains_key(&ItemKey {
            kind: "playlist.song#order".to_owned(),
            id: "gone".to_owned()
        }));
        assert!(state.items.contains_key(&ItemKey {
            kind: "playlist.song".to_owned(),
            id: "keep/song".to_owned()
        }));
        assert!(!state.seen.contains_key("quiet-device"));
        assert!(!state.heads.contains_key("quiet-device"));
        assert!(!state.peers.contains_key("quiet-peer"));
        assert!(!state.reid_at.contains_key("quiet-peer"));
        assert!(!state.clash_votes.contains_key("quiet-peer"));
        assert!(!state.retired_ids.contains("retired-device"));
        assert_eq!(storage.log_size(), 0);
    }

    #[test]
    fn compaction_keeps_a_tombstone_until_every_active_peer_has_seen_it() {
        let now = TOMBSTONE_KEEP_MS + 1;
        let mut state = SyncRecoveredState::new("phone".to_owned());
        state.clock = Some(Stamp {
            wall: now,
            counter: 0,
            device: "phone".to_owned(),
        });
        let tombstone = Change {
            seq: 4,
            kind: "playlist".to_owned(),
            id: "deleted".to_owned(),
            stamp: Stamp {
                wall: 1,
                counter: 0,
                device: "remote".to_owned(),
            },
            value: None,
        };
        let key = tombstone.key();
        state.items.insert(key.clone(), tombstone);
        state.held_since.insert(key.clone(), 0);
        state.peers.insert(
            "active-peer".to_owned(),
            SyncPeer {
                seen: BTreeMap::from([("remote".to_owned(), 3)]),
                at: now - 1,
                device: Some("peer-device".to_owned()),
                retired: BTreeMap::new(),
            },
        );

        state
            .compact(&MemorySyncStorage::default(), now, &BTreeMap::new())
            .unwrap();
        assert!(state.items.contains_key(&key));
    }

    #[test]
    fn open_checkpoints_a_torn_log_before_returning_recovered_state() {
        let storage = MemorySyncStorage::default();
        storage.write_snapshot(FORMAT_2_SAMPLE.as_bytes()).unwrap();
        let frame = serde_json::json!({
            "epoch": 0,
            "at": 1700000000100_i64,
            "changes": [{
                "seq": 5,
                "kind": "playlist",
                "id": "after-restart",
                "stamp": {"wall": 1700000000100_i64, "counter": 0, "device": "phone"},
                "value": "saved"
            }]
        });
        let encoded = Frames::encode(&serde_json::to_vec(&frame).unwrap()).unwrap();
        storage.append_log(&encoded).unwrap();
        storage.append_log(&[0, 0, 0]).unwrap();

        let state = open_sync_state(&storage, || "unused".to_owned(), 1_700_000_000_100).unwrap();
        assert_eq!(
            state.items[&ItemKey {
                kind: "playlist".to_owned(),
                id: "after-restart".to_owned()
            }]
                .value
                .as_deref(),
            Some("saved")
        );
        assert!(storage.read_log().unwrap().is_empty());
        let saved = SyncSnapshot::decode_supported_json(
            storage.read_snapshot().unwrap().as_deref().unwrap(),
        )
        .unwrap();
        assert!(
            saved
                .items
                .iter()
                .any(|change| change.id == "after-restart"
                    && change.value.as_deref() == Some("saved"))
        );
    }

    #[test]
    fn opening_without_a_snapshot_checkpoints_a_new_store() {
        let storage = MemorySyncStorage::default();
        let state = open_sync_state(&storage, || "new-device".to_owned(), 100).unwrap();
        assert_eq!(state.device, "new-device");
        assert_eq!(state.clock.unwrap().wall, 0);

        let snapshot = SyncSnapshot::decode_supported_json(
            storage.read_snapshot().unwrap().as_deref().unwrap(),
        )
        .unwrap();
        assert_eq!(snapshot.device, "new-device");
        assert_eq!(snapshot.format, SYNC_SNAPSHOT_FORMAT);
        assert!(storage.read_log().unwrap().is_empty());
    }
}
