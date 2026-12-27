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
| Reqwest foundation | Complete |
| SQLite foundation | Complete |
| CLI diagnostic executable | Complete |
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
- Local verification: Rust formatting, Clippy and workspace tests pass (4 core tests plus SQLite test).
- Kotlin verification: blocked locally because Gradle could not resolve `com.android.application:9.4.1` from the configured plugin repositories.

## Remaining Kotlin dependencies

- Playback engine and UI remain in Kotlin.
- Android Media3, MediaSession, WorkManager, notifications and permissions remain Kotlin.
- Desktop Compose, JNA/COM, FFmpeg/Java decoders and Javet remain Kotlin/JVM.
- YouTube, stream solving, lyrics, downloads and sync remain Kotlin until tested parity ports exist.
