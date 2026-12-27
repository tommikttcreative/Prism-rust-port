# Feature Parity

Status values: **Not started**, **In progress**, **Parity pending**, **Parity verified**, **Kotlin retained**, **Rust native**.

| Area | Feature | Status | Migration notes |
|---|---|---|---|
| Playback | YouTube Music integration | Not started | InnerTube and NewPipe behavior remain Kotlin |
| Playback | Stream extraction and resolution | Not started | JavaScript solver and parser adapters remain Kotlin |
| Playback | Authentication | Not started | Account/secrets remain platform/Kotlin |
| Playback | Queue management | In progress | `RefusalRun` and ordered playlist merge logic ported; runtime playback queue remains Kotlin |
| Playback | Search, playlists, albums | Not started | Kotlin engine is primary |
| Playback | Playback history | Not started | Room schema is current source of truth |
| Playback | Local music files | Kotlin retained | Android and desktop file APIs remain platform code |
| Playback | Offline downloads | Kotlin retained | Platform storage and WorkManager integration remain |
| Audio | Decoding | Kotlin retained | Media3/desktop FFmpeg implementations remain |
| Audio | Equalizer/crossfade/automix/DJ | Kotlin retained | Platform audio pipelines remain |
| Audio | Speed/pitch/headphone correction | Kotlin retained | Platform/audio processor code remains |
| Audio | Visualization/gapless playback | Kotlin retained | Platform integration and UI remain |
| Lyrics | Providers and synchronized timing | Not started | Kotlin engine and providers remain |
| Lyrics | Word timing/translations/romanization/editing | Not started | Romanization dependencies require license and dictionary review |
| Smart | Recommendations/mixes/Rewind/Blend | Not started | Kotlin engine/UI remain |
| Smart | Recognition/vocal separation | Kotlin retained | ONNX Runtime integration remains platform-specific initially |
| Smart | Animated covers/Canvas | Kotlin retained | UI/platform implementation remains |
| Connectivity | Chromecast/Cast | Kotlin retained | Android/desktop platform integration |
| Connectivity | Listen Together/party links | In progress | Party-plan timing, wire-format packing/validation, supported-host message extraction and network-derived clock correction are ported; HTTP date extraction, song selection, timezone scheduling and party transport remain Kotlin |
| Connectivity | Playlist sync merge rules | Parity pending | Ordered membership, value, order and rebase logic ported and tested; Kotlin/Rust output comparison and sync protocol remain |
| Connectivity | Device sync/discovery/handoff | In progress | Hybrid logical clock, change identity, winner selection, version-vector join, hello fingerprints, change-head digests, batch preflight/planning, durable winner/drop/pending-base/peer/delivery frames, retired-marker/device/peer/store/unknown-kind caps, tombstone/list/device/peer compaction rules, CRC-framed storage, format-2 snapshot/frame JSON and persisted-state replay ported; primitives are exposed via UniFFI, while automatic compaction scheduling, exchange tracking, re-identification, transport and platform discovery remain Kotlin |
| Connectivity | Web remote | Kotlin retained | HTTP/WebSocket platform implementation remains |
| Platform | Android MediaSession/lock screen/Auto/TV | Kotlin retained | Compose and Android APIs remain |
| Platform | Notifications/background playback | Kotlin retained | Android services remain |
| Platform | Windows media integration | Kotlin retained | JNA/COM and desktop UI remain |
| Storage | Room database compatibility | Not started | Android 1-13 migrations and desktop schema remain authoritative |
| Interop | UniFFI Kotlin bindings | In progress | Rust library and exported playback state exist |
