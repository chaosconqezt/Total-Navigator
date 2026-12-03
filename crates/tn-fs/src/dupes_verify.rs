//! Проверка двух выбранных записей перед будущим удалением дубликатов.
//!
//! Это только чтение: сама очередь удаления пока отключена. Linux удерживает O_PATH-дескриптор,
//! проверяет тип и личность и открывает именно его через проверенный procfs. Остальные платформы
//! отказывают, пока для них нет столь же проверенного способа.

use std::io::Read;
use std::path::Path;

use crate::error::FsError;
use crate::ops::{self, Control, FileId, Snapshot};

const CHUNK: usize = 64 * 1024;

/// Сравнить две *ранее выбранные* записи по байтам. `false` — содержимое не совпало;
/// ошибка — объект изменился, не читается, отменён или безопасное открытие недоступно.
/// Возвращаемый успех не делает последующее удаление атомарным с этой проверкой.
pub(crate) fn verify_pair(
    target: &Snapshot,
    keeper: &Snapshot,
    control: &dyn Control,
) -> Result<bool, FsError> {
    if control.is_cancelled() { return Err(FsError::Canceled); }
    if target.path == keeper.path || target.id == keeper.id {
        return Err(FsError::Unsupported { what: "одна запись не может быть оставляемой копией самой себя" });
    }
    // Без inode и времени изменения снимок слишком слаб для подтверждения удаления.
    if !matches!(target.id, FileId::Inode { .. }) || !matches!(keeper.id, FileId::Inode { .. })
        || target.modified.is_none() || keeper.modified.is_none()
    {
        return Err(FsError::Unsupported { what: "нет проверяемой идентичности или времени изменения файла" });
    }
    let mut a = open_snapshot(target)?;
    let mut b = open_snapshot(keeper)?;
    let mut left = vec![0u8; CHUNK];
    let mut right = vec![0u8; CHUNK];
    let mut total = 0u64;
    let mut same = true;
    loop {
        if control.is_cancelled() { return Err(FsError::Canceled); }
        let read_a = fill(&mut a, &mut left, &target.path, control)?;
        let read_b = fill(&mut b, &mut right, &keeper.path, control)?;
        total += read_a as u64;
        control.add_bytes((read_a + read_b) as u64);
        if read_a != read_b || left[..read_a] != right[..read_b] {
            same = false;
            break;
        }
        if read_a == 0 { break; }
    }
    if control.is_cancelled() { return Err(FsError::Canceled); }
    check_opened(&a, target)?;
    check_opened(&b, keeper)?;
    if !target.still_same() { return Err(changed(&target.path)); }
    if !keeper.still_same() { return Err(changed(&keeper.path)); }
    if same && (total != target.size || total != keeper.size) {
        return Err(changed(&target.path));
    }
    Ok(same)
}

fn changed(path: &Path) -> FsError {
    FsError::ElementChanged { path: path.to_path_buf() }
}

fn fill(file: &mut std::fs::File, buffer: &mut [u8], path: &Path, control: &dyn Control) -> Result<usize, FsError> {
    let mut total = 0;
    while total < buffer.len() {
        if control.is_cancelled() { return Err(FsError::Canceled); }
        match file.read(&mut buffer[total..]) {
            Ok(0) => break,
            Ok(size) => total += size,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(FsError::from_io(&error, path)),
        }
    }
    Ok(total)
}

fn check_opened(file: &std::fs::File, expected: &Snapshot) -> Result<(), FsError> {
    let metadata = file.metadata().map_err(|error| FsError::from_io(&error, &expected.path))?;
    if !metadata.file_type().is_file() { return Err(changed(&expected.path)); }
    let actual = ops::snapshot_from_metadata(&expected.path, &metadata);
    if !expected.same_element(&actual) { return Err(changed(&expected.path)); }
    Ok(())
}

#[cfg(target_os = "linux")]
fn open_snapshot(expected: &Snapshot) -> Result<std::fs::File, FsError> {
    open_snapshot_with(expected, || {})
}

#[cfg(target_os = "linux")]
fn open_snapshot_with(expected: &Snapshot, before_open: impl FnOnce()) -> Result<std::fs::File, FsError> {
    use std::os::fd::AsRawFd;
    use rustix::fs::{self, Mode, OFlags};

    let path = &expected.path;
    if expected.is_dir || expected.is_symlink || !expected.still_same() { return Err(changed(path)); }
    before_open();
    let err = |error: rustix::io::Errno| FsError::from_io(&std::io::Error::from_raw_os_error(error.raw_os_error()), path);
    // O_PATH не открывает устройство и не ждёт FIFO. NOFOLLOW не разворачивает последнюю ссылку.
    let fd = fs::open(path, OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()).map_err(err)?;
    let handle = std::fs::File::from(fd);
    check_opened(&handle, expected)?;
    // Якорим каталог /proc/self/fd и проверяем, что это действительно procfs, а не подмена пути.
    let dir = fs::open("/proc/self/fd", OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).map_err(err)?;
    let stat = fs::fstatfs(&dir).map_err(err)?;
    const PROC_SUPER_MAGIC: u64 = 0x9fa0;
    if stat.f_type as u64 != PROC_SUPER_MAGIC {
        return Err(FsError::Unsupported { what: "нет проверенного procfs для чтения дескриптора" });
    }
    let name = handle.as_raw_fd().to_string();
    let fd = fs::openat(&dir, name.as_str(), OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty()).map_err(err)?;
    let file = std::fs::File::from(fd);
    check_opened(&file, expected)?;
    Ok(file)
}

#[cfg(not(target_os = "linux"))]
fn open_snapshot(_expected: &Snapshot) -> Result<std::fs::File, FsError> {
    Err(FsError::Unsupported { what: "безопасное открытие для проверки дубликатов на этой ОС пока недоступно" })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!("tn-dupe-verify-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn file(&self, name: &str, body: &[u8]) -> Snapshot {
            let path = self.0.join(name);
            fs::write(&path, body).unwrap();
            ops::snapshot(&path).unwrap()
        }
    }
    impl Drop for Temp { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

    #[test]
    fn bytes_and_distinct_identities_are_required() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let c = dir.file("c", b"abd");
        let token = ops::CancelToken::new();
        assert_eq!(verify_pair(&a, &b, &token), Ok(true));
        assert_eq!(verify_pair(&a, &c, &token), Ok(false));
        assert!(verify_pair(&a, &a, &token).is_err());
        let link = dir.0.join("hard");
        fs::hard_link(&a.path, &link).unwrap();
        assert!(verify_pair(&a, &ops::snapshot(&link).unwrap(), &token).is_err());
    }

    #[test]
    fn stale_or_missing_entries_are_refused() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        fs::write(&b.path, b"changed").unwrap();
        assert!(verify_pair(&a, &b, &ops::CancelToken::new()).is_err());
        fs::remove_file(&a.path).unwrap();
        assert!(verify_pair(&a, &b, &ops::CancelToken::new()).is_err());
        // Та же длина и байты, но другая запись: старая выборка не даёт права её удалять.
        fs::rename(&b.path, dir.0.join("old-b")).unwrap();
        fs::write(&b.path, b"abc").unwrap();
        let fresh_a = dir.file("fresh", b"abc");
        assert!(verify_pair(&fresh_a, &b, &ops::CancelToken::new()).is_err());
    }

    #[test]
    fn replacement_by_symlink_or_fifo_during_open_is_not_followed() {
        let dir = Temp::new();
        let original = dir.file("original", b"abc");
        let secret = dir.file("secret", b"abc");
        let saved = dir.0.join("saved");
        let result = open_snapshot_with(&original, || {
            fs::rename(&original.path, &saved).unwrap();
            std::os::unix::fs::symlink(&secret.path, &original.path).unwrap();
        });
        assert!(result.is_err());
        fs::remove_file(&original.path).unwrap();
        fs::rename(&saved, &original.path).unwrap();
        let result = open_snapshot_with(&original, || {
            fs::rename(&original.path, &saved).unwrap();
            rustix::fs::mkfifoat(rustix::fs::CWD, &original.path, rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR).unwrap();
        });
        assert!(result.is_err(), "FIFO не открыт для чтения и не блокирует поток");
    }

    struct ChangeDuringRead { path: PathBuf, done: AtomicBool }
    impl Control for ChangeDuringRead {
        fn is_cancelled(&self) -> bool { false }
        fn add_bytes(&self, _: u64) {
            if !self.done.swap(true, Ordering::SeqCst) { fs::write(&self.path, b"new contents").unwrap(); }
        }
    }
    #[test]
    fn change_during_read_is_not_an_equal_pair() {
        let dir = Temp::new();
        let a = dir.file("a", &vec![1; CHUNK * 2]);
        let b = dir.file("b", &vec![1; CHUNK * 2]);
        let control = ChangeDuringRead { path: b.path.clone(), done: AtomicBool::new(false) };
        assert!(matches!(verify_pair(&a, &b, &control), Err(FsError::ElementChanged { .. })));
    }

    struct CancelDuringRead(AtomicBool);
    impl Control for CancelDuringRead {
        fn is_cancelled(&self) -> bool { self.0.load(Ordering::SeqCst) }
        fn add_bytes(&self, _: u64) { self.0.store(true, Ordering::SeqCst); }
    }
    #[test]
    fn cancellation_during_comparison_is_propagated() {
        let dir = Temp::new();
        let a = dir.file("a", &vec![1; CHUNK * 2]);
        let b = dir.file("b", &vec![1; CHUNK * 2]);
        let control = CancelDuringRead(AtomicBool::new(false));
        assert_eq!(verify_pair(&a, &b, &control), Err(FsError::Canceled));
    }

    #[test]
    fn cancellation_is_propagated() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let token = ops::CancelToken::new();
        token.cancel();
        assert_eq!(verify_pair(&a, &b, &token), Err(FsError::Canceled));
    }
}
