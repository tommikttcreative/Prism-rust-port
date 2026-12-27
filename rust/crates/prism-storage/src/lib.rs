use prism_core::checksum::crc32;
use rusqlite::Connection;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub mod sync_format;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub struct Database {
    connection: Connection,
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        Ok(Self { connection })
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let connection = Connection::open_in_memory()?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Self { connection })
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.connection
    }

    pub fn user_version(&self) -> Result<i32, StorageError> {
        Ok(self
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))?)
    }
}

pub trait SyncStorage: Send + Sync {
    fn read_snapshot(&self) -> io::Result<Option<Vec<u8>>>;
    fn write_snapshot(&self, bytes: &[u8]) -> io::Result<()>;
    fn read_log(&self) -> io::Result<Vec<u8>>;
    fn append_log(&self, bytes: &[u8]) -> io::Result<()>;
    fn clear_log(&self) -> io::Result<()>;

    fn write_snapshot_stream(
        &self,
        write: &mut dyn FnMut(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut bytes = Vec::new();
        write(&mut bytes)?;
        self.write_snapshot(&bytes)
    }

    fn open_snapshot(&self) -> io::Result<Option<Box<dyn Read + Send>>> {
        self.read_snapshot().map(|bytes| {
            bytes.map(|bytes| Box::new(io::Cursor::new(bytes)) as Box<dyn Read + Send>)
        })
    }

    fn flag(&self, name: &str) -> io::Result<bool>;
    fn set_flag(&self, name: &str, on: bool) -> io::Result<()>;
}

#[derive(Default)]
struct MemoryState {
    snapshot: Option<Vec<u8>>,
    log: Vec<u8>,
    flags: HashSet<String>,
}

#[derive(Default)]
pub struct MemorySyncStorage {
    state: Mutex<MemoryState>,
}

impl MemorySyncStorage {
    pub fn cut_log(&self, tail_bytes: usize) {
        let mut state = self.lock_state();
        let new_len = state.log.len().saturating_sub(tail_bytes);
        state.log.truncate(new_len);
    }

    pub fn log_size(&self) -> usize {
        self.lock_state().log.len()
    }

    fn lock_state(&self) -> MutexGuard<'_, MemoryState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl SyncStorage for MemorySyncStorage {
    fn read_snapshot(&self) -> io::Result<Option<Vec<u8>>> {
        Ok(self.lock_state().snapshot.clone())
    }

    fn write_snapshot(&self, bytes: &[u8]) -> io::Result<()> {
        self.lock_state().snapshot = Some(bytes.to_vec());
        Ok(())
    }

    fn read_log(&self) -> io::Result<Vec<u8>> {
        Ok(self.lock_state().log.clone())
    }

    fn append_log(&self, bytes: &[u8]) -> io::Result<()> {
        self.lock_state().log.extend_from_slice(bytes);
        Ok(())
    }

    fn clear_log(&self) -> io::Result<()> {
        self.lock_state().log.clear();
        Ok(())
    }

    fn flag(&self, name: &str) -> io::Result<bool> {
        validate_flag_name(name)?;
        Ok(self.lock_state().flags.contains(name))
    }

    fn set_flag(&self, name: &str, on: bool) -> io::Result<()> {
        validate_flag_name(name)?;
        let mut state = self.lock_state();
        if on {
            state.flags.insert(name.to_owned());
        } else {
            state.flags.remove(name);
        }
        Ok(())
    }
}

pub struct FileSyncStorage {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl FileSyncStorage {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            lock: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn flag_path(&self, name: &str) -> io::Result<PathBuf> {
        validate_flag_name(name)?;
        Ok(self.dir.join(format!("{name}.flag")))
    }
}

impl SyncStorage for FileSyncStorage {
    fn read_snapshot(&self) -> io::Result<Option<Vec<u8>>> {
        let _guard = self.lock();
        match fs::read(self.dir.join("sync.snapshot")) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn write_snapshot(&self, bytes: &[u8]) -> io::Result<()> {
        self.write_snapshot_stream(&mut |out| out.write_all(bytes))
    }

    fn write_snapshot_stream(
        &self,
        write: &mut dyn FnMut(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()> {
        let _guard = self.lock();
        fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join("sync.snapshot.tmp");
        let snapshot = self.dir.join("sync.snapshot");
        {
            let mut file = File::create(&tmp)?;
            write(&mut file)?;
            file.sync_all()?;
        }
        atomic_replace(&tmp, &snapshot)?;
        sync_directory(&self.dir)?;
        Ok(())
    }

    fn read_log(&self) -> io::Result<Vec<u8>> {
        let _guard = self.lock();
        match fs::read(self.dir.join("sync.log")) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    fn append_log(&self, bytes: &[u8]) -> io::Result<()> {
        let _guard = self.lock();
        fs::create_dir_all(&self.dir)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("sync.log"))?;
        file.write_all(bytes)?;
        file.sync_all()
    }

    fn clear_log(&self) -> io::Result<()> {
        let _guard = self.lock();
        let path = self.dir.join("sync.log");
        match OpenOptions::new().write(true).truncate(true).open(path) {
            Ok(file) => file.sync_all(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn open_snapshot(&self) -> io::Result<Option<Box<dyn Read + Send>>> {
        let _guard = self.lock();
        let path = self.dir.join("sync.snapshot");
        match File::open(path) {
            Ok(file) => Ok(Some(Box::new(io::BufReader::new(file)))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn flag(&self, name: &str) -> io::Result<bool> {
        let _guard = self.lock();
        Ok(self.flag_path(name)?.is_file())
    }

    fn set_flag(&self, name: &str, on: bool) -> io::Result<()> {
        let _guard = self.lock();
        let path = self.flag_path(name)?;
        if on {
            fs::create_dir_all(&self.dir)?;
            match OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut file) => {
                    file.write_all(b"1")?;
                    file.sync_all()
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                Err(error) => Err(error),
            }
        } else {
            match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            }
        }
    }
}

fn validate_flag_name(name: &str) -> io::Result<()> {
    if !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphabetic() || byte == b'_')
    {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "flag names may contain only ASCII letters and underscores",
        ))
    }
}

#[cfg(windows)]
fn atomic_replace(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    let source = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let destination = destination
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }

    // The paths are NUL-terminated UTF-16 buffers owned for this call.
    let result = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn atomic_replace(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_: &Path) -> io::Result<()> {
    Ok(())
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("frame too big: {0} bytes")]
    TooLarge(usize),
}

pub struct Frames;

impl Frames {
    const HEADER: usize = 8;
    pub const MAX_FRAME: usize = 64 * 1024 * 1024;

    pub fn encode(payload: &[u8]) -> Result<Vec<u8>, FrameError> {
        if payload.len() > Self::MAX_FRAME {
            return Err(FrameError::TooLarge(payload.len()));
        }
        let mut frame = Vec::with_capacity(Self::HEADER + payload.len());
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frame.extend_from_slice(&crc32(payload).to_be_bytes());
        frame.extend_from_slice(payload);
        Ok(frame)
    }

    pub fn read(bytes: &[u8]) -> FrameRead {
        let mut payloads = Vec::new();
        let mut pos = 0;
        while pos < bytes.len() {
            if bytes.len() - pos < Self::HEADER {
                break;
            }
            let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            let checksum = u32::from_be_bytes(bytes[pos + 4..pos + 8].try_into().unwrap());
            if len > Self::MAX_FRAME {
                break;
            }
            let payload_start = pos + Self::HEADER;
            let Some(end) = payload_start.checked_add(len) else {
                break;
            };
            if end > bytes.len() || crc32(&bytes[payload_start..end]) != checksum {
                break;
            }
            payloads.push(bytes[payload_start..end].to_vec());
            pos = end;
        }
        FrameRead {
            payloads,
            good_bytes: pos,
            total_bytes: bytes.len(),
        }
    }
}

pub struct FrameRead {
    pub payloads: Vec<Vec<u8>>,
    pub good_bytes: usize,
    pub total_bytes: usize,
}

impl FrameRead {
    pub fn is_torn(&self) -> bool {
        self.good_bytes < self.total_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_TEMP_DIR: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("prism-sync-storage-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn opens_in_memory_and_enables_foreign_keys() {
        let db = Database::open_in_memory().unwrap();
        let foreign_keys: i32 = db
            .connection()
            .pragma_query_value(None, "foreign_keys", |row| row.get(0))
            .unwrap();
        assert_eq!(foreign_keys, 1);
        assert_eq!(db.user_version().unwrap(), 0);
    }

    #[test]
    fn frames_round_trip_and_only_return_the_intact_prefix() {
        let payloads = [
            b"a".to_vec(),
            Vec::new(),
            "ü and 😀".as_bytes().to_vec(),
            vec![b'x'; 100_000],
        ];
        let mut bytes = Vec::new();
        for payload in &payloads {
            bytes.extend(Frames::encode(payload).unwrap());
        }
        let read = Frames::read(&bytes);
        assert_eq!(read.payloads, payloads);
        assert!(!read.is_torn());

        let first_len = Frames::encode(&payloads[0]).unwrap().len();
        let second_len = Frames::encode(&payloads[1]).unwrap().len();
        let cut = Frames::read(&bytes[..first_len + second_len - 1]);
        assert_eq!(cut.payloads, payloads[..1]);
        assert!(cut.is_torn());

        let mut corrupt = bytes;
        corrupt[first_len + 4] ^= 1;
        let read = Frames::read(&corrupt);
        assert_eq!(read.payloads, payloads[..1]);
        assert!(read.is_torn());
    }

    #[test]
    fn memory_sync_storage_copies_data_and_truncates_a_torn_tail() {
        let storage = MemorySyncStorage::default();
        storage.write_snapshot(b"snapshot").unwrap();
        storage.append_log(b"whole frame and tail").unwrap();
        storage.cut_log(5);
        assert_eq!(storage.read_snapshot().unwrap().unwrap(), b"snapshot");
        assert_eq!(storage.read_log().unwrap(), b"whole frame and");
        storage.set_flag("copied", true).unwrap();
        assert!(storage.flag("copied").unwrap());
        storage.set_flag("copied", false).unwrap();
        assert!(!storage.flag("copied").unwrap());
        assert!(storage.flag("../unsafe").is_err());
    }

    #[test]
    fn file_sync_storage_replaces_snapshots_and_syncs_logs_and_flags() {
        let dir = TempDir::new();
        let storage = FileSyncStorage::new(&dir.0);
        assert_eq!(storage.read_snapshot().unwrap(), None);
        assert_eq!(storage.read_log().unwrap(), Vec::<u8>::new());
        assert!(!storage.flag("seeded").unwrap());

        storage.write_snapshot(b"old snapshot").unwrap();
        storage
            .write_snapshot_stream(&mut |out| {
                out.write_all(b"streamed snapshot")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            storage.read_snapshot().unwrap().unwrap(),
            b"streamed snapshot"
        );
        assert!(!dir.0.join("sync.snapshot.tmp").exists());
        let mut snapshot = Vec::new();
        storage
            .open_snapshot()
            .unwrap()
            .unwrap()
            .read_to_end(&mut snapshot)
            .unwrap();
        assert_eq!(snapshot, b"streamed snapshot");

        storage.append_log(b"first").unwrap();
        storage.append_log(b" second").unwrap();
        assert_eq!(storage.read_log().unwrap(), b"first second");
        storage.clear_log().unwrap();
        assert!(storage.read_log().unwrap().is_empty());

        storage.set_flag("seeded", true).unwrap();
        assert!(storage.flag("seeded").unwrap());
        storage.set_flag("seeded", false).unwrap();
        assert!(!storage.flag("seeded").unwrap());
        assert!(storage.set_flag("../unsafe", true).is_err());
    }
}
