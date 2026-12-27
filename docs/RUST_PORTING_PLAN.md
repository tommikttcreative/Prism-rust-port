# Rust Porting Plan

## Audit baseline

The repository is GPL-3.0-or-later and has a single Gradle root with three product areas:

| Area | Source | Current role |
|---|---:|---|
| `core/` | 68 Kotlin files | Shared Kotlin/JVM music engine |
| `app/` | 627 Kotlin files | Android UI, platform services, storage and playback |
| `desktop/` | 406 Kotlin files | Windows/desktop UI and desktop platform integration |

The Android module has 13 Room database versions; the desktop module carries the same model family with desktop migration code. There are 1,325 unit and 1385 test-file matches under the audited source tree, with extensive Android instrumentation and desktop UI tests.

## Dependency decision

| Need | Initial Rust choice | Status and reason |
|---|---|---|
| Shared logic | Cargo workspace | Adopted; platform-neutral modules |
| JNI/Android | UniFFI 0.29 | Preferred stable ABI and generated Kotlin bindings |
| Windows library | Rust `cdylib`/`rlib` | Adopted for cross-platform native code; UI remains Kotlin initially |
| Async | Tokio | Planned for networking and background work |
| HTTP | Reqwest with rustls | Chosen for Rustls TLS without OpenSSL Android/Windows packaging complexity |
| JSON | Serde | Adopted for typed models and persisted interchange |
| SQLite | Rusqlite bundled | Adopted for development and test compatibility; existing Room schemas remain authoritative during migration |
| Logs | Tracing | Adopted foundation; platform adapters remain |
| Errors | thiserror/Result | Adopted in native crates; no panics across FFI |
| Audio decode | Symphonia, plus platform-specific evaluation | Planned; no Media3/FFmpeg replacement until parity tests exist |
| Audio output | CPAL | Planned after decoder parity |

## Migration order

1. **Platform-neutral pure logic**: refusal handling, ordered lists, clocks, queue normalization and parsers.
2. **Sync and merge engine**: preserve timestamps and conflict rules before storage migration.
3. **Network models and stream logic**: port pure parsers and state machines; retain JavaScript solver adapters until parity.
4. **SQLite compatibility**: match Android Room and desktop schemas, migrations and backup formats.
5. **Lyrics**: timing, words, Romanization and providers.
6. **Downloads and playback queue**: add Rust orchestration while Android Media3 and Windows audio remain platform adapters.
7. **Services and UI integration**: Android MediaSession/TV/notifications and Windows media controls remain Kotlin.
8. **Optional native UI evaluation**: Slint and egui only after behavior parity.

## Current milestone

- Added a root Cargo workspace.
- Added `prism-core`, `prism-cli`, `prism-net`, `prism-storage`, and `prism-bindings`.
- Ported `RefusalRun` with Kotlin-equivalent tests and a parity fixture.
- Ported ordered playlist membership, value updates, ordering, rebase behavior and JSON canonical comparison from `core/sync/OrderedLists.kt`.
- Ported Prism's hybrid logical clock, including skew bounds, restart restoration, counter rollover and thread-safe ticks.
- Established UniFFI exports, Reqwest HTTP foundation, and bundled SQLite storage.
- Built `prism-engine.exe` for Windows x64. The developer console exercises refusal handling, clock events and in-memory playlist add/list/remove/reorder behavior; it is not a complete music player.

Build the Windows executable from the repository root:

```sh
cargo build --release -p prism-cli --target x86_64-pc-windows-gnu
```

The result is `target/x86_64-pc-windows-gnu/release/prism-engine.exe`. Type `help` to see the supported console commands. Playlist state is in-memory and is discarded when the process exits.

## Next concrete port

Port the pure YouTube queue/video-ID normalization behavior and ordered list merge logic, then add Rust-to-Kotlin output comparison tests.
