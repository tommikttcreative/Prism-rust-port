use crate::{Frames, SyncStorage};
use prism_core::sync::{Change, Head, ItemKey, Stamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read};

pub const SYNC_SNAPSHOT_FORMAT: i32 = 2;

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
}

#[derive(Debug, thiserror::Error)]
pub enum SyncRecoveryError {
    #[error("sync storage can't be read: {0}")]
    Storage(#[from] io::Error),
    #[error(transparent)]
    Snapshot(#[from] SnapshotDecodeError),
    #[error(transparent)]
    Log(#[from] SyncLogDecodeError),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemorySyncStorage;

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
}
