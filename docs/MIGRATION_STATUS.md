# Migration Status

## Repository audit

- **Complete:** source tree, module layout and build manifests.
- **Complete:** Kotlin source counts, test inventory, database migration inventory and platform API inventory.
- **Complete:** major dependency and native library classification.

## Quantitative baseline

| Module | Kotlin files |
|---|---:|
| Android app | 627 |
| Shared core | 68 |
| Desktop app | 406 |

The audit found 13 Android Room database migrations and a corresponding desktop database implementation.

## Foundation

| Item | Status |
|---|---|
| Cargo workspace | Complete |
| Rust formatting and workspace tests | Complete |
| UniFFI bindings crate | Complete |
| Party-link UniFFI API | Complete; Kotlin application integration pending |
| Hybrid logical clock UniFFI API | Complete; Kotlin application integration pending |
| Sync change winner/version-vector UniFFI API | Complete; Kotlin application integration pending |
| Sync hello fingerprint and change-head digest UniFFI API | Complete; Kotlin application integration pending |
| Sync-batch envelope and incoming-change validation | Partial; core and UniFFI preflight APIs ported, app integration pending |
| Reqwest foundation | Complete |
| SQLite foundation | Complete |
| CLI diagnostic executable | Complete |
| Ordered playlist sync rules | Complete |
| Hybrid logical clock | Complete |
| Sync change identity, winner selection and version-vector join | Complete |
| Party-plan clock progression | Complete |
| Party-link binary encoding and validation | Complete |
| Network-derived time correction | Complete |
| Sync file I/O, CRC-framed logs and Kotlin snapshot/frame JSON schema | Partial |
| Android target build automation | Workflow added; local NDK not available |
| Windows target build automation | Workflow added; local x64 Windows GNU executable built |

## First port

**RefusalRun:** complete.

- Kotlin source: `core/src/main/kotlin/com/prism/music/playback/RefusalRun.kt`
- Kotlin test: `core/src/test/kotlin/com/prism/music/playback/RefusalRunTest.kt`
- Rust source: `rust/crates/prism-core/src/playback.rs`
- Rust tests: ten-refusal reset, autoplay hold, and reset behavior
- UniFFI: exported by `rust/crates/prism-bindings`
- Executable: `prism-engine` exercises the migrated playback state machine; it is a development diagnostic, not a replacement music player.
- Windows x64 output: `target/x86_64-pc-windows-gnu/release/prism-engine.exe` (64-bit PE; imports only Windows system DLLs).
- Local verification: Rust formatting, Clippy and workspace tests pass (4 bindings tests, 35 core tests, 5 CLI tests, 7 storage tests).
- Kotlin verification: blocked locally because Gradle could not resolve `com.android.application:9.4.1` from the configured plugin repositories.

## Second port

**Ordered playlist merge rules:** implemented in `rust/crates/prism-core/src/sync.rs`.

- Ported Kotlin `OrderedLists` operations: membership/value separation, `set`, `rebase`, order-item writing, and deterministic resolution.
- Preserved canonical JSON equality, including key ordering, omitted null object properties and numeric normalization.
- Added six focused tests for resolution, tombstones/missing values, set/reorder/removal, rebase, canonical values and ID handling.
- The `prism-engine` console now exercises playlist add/list/remove/reorder against the Rust implementation.
- Kotlin/Rust side-by-side output comparison remains pending because the Kotlin Gradle build cannot resolve its Android Gradle plugin in this environment.
- This does not port the surrounding sync exchange protocol, storage format or device networking.

## Third port

**Hybrid logical clock:** implemented alongside the ordered-list engine in `rust/crates/prism-core/src/sync.rs`.

- Preserves wall/counter/device ordering, monotonic ticks, bounded skew acceptance, `tick_after`, persisted-clock restore, date floor, and counter rollover.
- Uses a mutex so compound clock updates remain atomic across threads; Rust tests exercise concurrent ticks.
- The console exposes `clock`, `clock tick` and `clock receive WALL COUNTER DEVICE`.
- Kotlin/Rust output comparison remains pending because the Kotlin Gradle build cannot resolve its Android Gradle plugin in this environment.

## Fourth port

**Sync protocol primitives:** implemented alongside the ordered-list engine in `rust/crates/prism-core/src/sync.rs`.

- Ported Kotlin `Change` identity helpers (`origin`, deletion marker and `ItemKey`), `Merge.wins`, and max-per-device version-vector join.
- Added tests for tie-breaking by device id, tombstones, item keys, absent items, and joining vectors with missing and lower device counts.
- The exchange messages, fingerprints, persistent sync store and transport remain Kotlin; this is not a complete sync protocol port.

## Fifth port

**Party-plan clock progression:** implemented in `rust/crates/prism-core/src/party.rs`.

- Ported `PartyPlan` duration/end calculations, waiting/current/over states, party-link creation/extraction, and the binary packing and validation format from Kotlin.
- The Windows console can create a share link with `party pack` and inspect its clock-relative state with `party inspect`.
- Added boundary tests, a fixed Kotlin-wire-format compatibility vector, malformed/checksum/time rejection cases, and allowed-host/message extraction cases.
- Song selection, timezone scheduling and party transport remain Kotlin.

## Sixth port

**Network-derived time correction:** implemented in `rust/crates/prism-core/src/network_time.rs`.

- Ported the Kotlin clock's multi-answer median, disagreement tolerance, correction hysteresis, date/latency filtering, and Windows sleep reset behavior.
- Added five tests based on the existing Kotlin cases. HTTP header parsing and trusted-host filtering remain in Kotlin.

## Seventh port

**Sync persistence foundations:** implemented in `rust/crates/prism-storage/src/lib.rs` and `sync_format.rs`.

- Added memory and file-backed storage using Kotlin's `sync.snapshot`, `sync.snapshot.tmp`, `sync.log`, and `.flag` conventions.
- Snapshot replacement writes and syncs a temporary file before an atomic replacement; log appends are synced before returning.
- Ported the big-endian length/CRC-32 frame format and torn-tail recovery, with round-trip, corruption, truncation, and file persistence tests.
- Added typed Rust models for Kotlin format-2 snapshot and frame JSON, including camelCase field names, null/default encoding, forward-compatible unknown-field handling, and detection of newer snapshot formats.
- Added a typed log reader that decodes intact frames, preserves the valid-prefix byte count when a tail is torn, and reports malformed complete frame payloads.
- Added a storage-level recovery reader that streams and validates the snapshot before reading the log, then returns typed frames and torn-tail metadata without mutating stored data.
- Ported snapshot state restoration and ordered frame replay for item winners, held tombstones, version vectors, peer/re-id records, rebased markers, retirement markers and clock restoration; older device-ID epochs are skipped.
- `open_sync_state` checkpoints a new store or a recovered torn log to an atomic snapshot before clearing the log, so later appends cannot land behind a torn frame.
- Compaction, append-failure recovery, tombstone expiry, Kotlin/Rust fixture comparison, peer transport and application wiring remain incomplete; the Kotlin sync engine remains authoritative.

## Eighth port

**Party-link Kotlin ABI:** the Rust party-link creation, message extraction and current-plan timing functions are exported from `prism-bindings` with UniFFI records.

- Added FFI tests for link round trips, party position and the distinction between no party link and an unreadable one.
- The Kotlin application does not yet call these functions; the existing implementation remains active until generated bindings are integrated and parity-verified.

## Ninth port

**Hybrid logical clock Kotlin ABI:** `HybridClock` and `HybridStamp` are now exported through UniFFI, including `tick`, `tick_after`, `receive`, `restore`, and `last`.

- Added FFI tests for local-device identity, monotonic ordering and remote-skew rejection.
- Kotlin sync still uses its existing clock until generated bindings are integrated and side-by-side behavior is verified.

## Tenth port

**Sync merge Kotlin ABI:** `sync_change_wins` and `join_version_vectors` are exported through UniFFI using typed change/stamp records and Kotlin maps.

- Added FFI tests for stamp tie-breaking, tombstone winners, and per-device maximum vector counts.
- Kotlin's sync exchange/store remains authoritative until the generated bindings are integrated and end-to-end sync parity is verified.

## Eleventh port

**Sync protocol fingerprints:** Rust now computes Kotlin-compatible `SyncHello` fingerprints and per-change `Head` digests, including the UTF-16 key ordering Kotlin uses for sorted maps. `SyncBatch` defaults and camelCase serialization are modeled, and the fingerprint/head operations are exposed through UniFFI.

- Added fixed digest vectors, a supplementary-Unicode ordering case, and FFI tests.
- Exchange validation, page selection and application integration remain Kotlin.

## Twelfth port

**Sync-batch preflight and application core:** Rust validates protocol compatibility, recent-hello answers, page change/device/byte caps, device and peer-key lengths, and incoming change shape, clock skew and encoded value size using Kotlin-compatible UTF-16 and JSON-size rules. Its store planner partitions usable changes from skipped-but-counted remote changes, applies retired-marker, device and peer-count caps, resolves winning changes, updates seen vectors, and calculates clash evidence. It also drops the oldest unknown-kind items to honor the unknown-data budget and refuses growth past the calculated store cap. Winning changes, dropped keys, pending bases, peer updates, least-recent peer eviction and delivery acknowledgements are appended as durable frames before recovered state is mutated; failed appends leave application state intact and force a safe checkpoint before retry. Compaction now prunes aged tombstones only after active peers have seen them, removes related list records and stale device/peer state, and snapshots before clearing the log. The envelope and change-shape checks are exported through UniFFI.

- Added boundary tests for protocol and batch caps, future clocks, counter bounds, supplementary Unicode ids, and JSON escaping.
- Exchange tracking and re-identification remain Kotlin; automatic compaction scheduling remains Kotlin although Rust now implements the compaction rules.

## Remaining Kotlin dependencies

- Playback engine and UI remain in Kotlin.
- Android Media3, MediaSession, WorkManager, notifications and permissions remain Kotlin.
- Desktop Compose, JNA/COM, FFmpeg/Java decoders and Javet remain Kotlin/JVM.
- YouTube, stream solving, lyrics, downloads and sync exchange/replay/compaction/transport remain Kotlin until tested parity ports exist.
