# Rust Port Architecture

## Repository model

The Kotlin application remains operational during migration. Rust is introduced as a native engine beside it, not as a replacement UI.

```text
Compose/Android UI          Desktop Compose UI
        |                           |
        +------ Kotlin adapters ----+
                     |
             UniFFI / JNI ABI
                     |
        Cargo workspace native engine
```

## Rust workspace

- `prism-core`: platform-neutral behavior, models and pure algorithms.
- `prism-net`: HTTP networking and future API/session abstractions.
- `prism-storage`: SQLite storage and migrations.
- `prism-bindings`: UniFFI exports for Android and Windows-compatible native consumers.

## Platform boundaries

Android keeps Media3, MediaSession, MediaBrowser, Android Auto/TV, WorkManager, Room during coexistence, notifications and permission handling. Windows keeps Compose Desktop, Windows media flyouts/keys, JNA/COM adapters and current audio decoders until Rust replacements pass parity tests.

## Interoperability

UniFFI is the primary Kotlin ABI. Party-link construction, extraction, timing, hybrid-clock operations, change winner selection, version-vector joins, sync-hello fingerprints, change-head digests and sync-batch preflight checks are exposed as Rust records/functions; the existing Kotlin UI, sync engine, and HTTP adapters are not yet switched to them. JNI remains available for Android-specific fallback or platform integrations where UniFFI is not suitable. Existing Kotlin implementations stay active until Rust output, persistence and platform behavior are verified.

## Storage

No database compatibility break is allowed. Migration work must compare Room schema 13 and desktop migrations, preserve existing table data and validate backup/restore behavior. SQLite foreign keys and WAL are enabled in the Rust foundation. The storage crate provides Kotlin-compatible sync file paths, CRC-framed torn-tail recovery, typed format-2 snapshot/frame JSON models, persisted-state replay and safe checkpointing of new/torn stores; full compaction/append-failure recovery is not ported and the Rust storage layer is not yet connected to the Kotlin sync engine.

## Error and async rules

Native APIs use typed `Result`/error values and never expose implementation panics across FFI. Network and I/O operations use bounded async APIs. Logging is tracing-based.

## Licensing

The root project remains GPL-3.0-or-later. Rust dependencies must be reviewed for compatibility; native SQLite is public-domain; Reqwest/rustls dependencies remain separate MIT/Apache/BSD-style dependencies and must be represented in release notices.
