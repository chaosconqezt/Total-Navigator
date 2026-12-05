// Модуль собран и покрыт тестами, но двери у него нет: удаление дубликатов ждёт безопасной корзины
// (`FM-061`, `docs/GAPS.md`). Всё, что здесь лежит, достижимо только из тестов, поэтому
// `dead_code` молчит осознанно: это не забытый код, а подготовленный механизм с известным сроком.
#![allow(dead_code)]
//! Проверка двух выбранных записей перед будущим удалением дубликатов.
//!
//! План строится без файлового ввода-вывода из снимков поиска; выполнение повторно сравнивает
//! файлы перед каждым шагом в тестовом стенде. Реальное выполнение и дверь оболочки отключены
//! до безопасной корзины и интеграции очереди. Linux удерживает O_PATH-дескриптор и открывает именно его
//! через проверенный procfs. На остальных платформах проверка отказывает.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::FsError;
use crate::ops::{self, Confirmed, Control, FileId, OpReport, Snapshot};

const CHUNK: usize = 64 * 1024;
// Защищает планы в разных очередях одного процесса. Другие процессы и обычные удаления
// не участвуют в блокировке, поэтому это не заменяет повторную проверку каждой пары.
static REMOVAL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Неизменяемый план: для каждой выбранной записи — своя оставляемая физическая копия.
/// Пути в отчёте не считаются доказательством: во время выполнения идёт новая сверка.
#[derive(Clone, Debug)]
pub struct RemovalPlan {
    pairs: Vec<(Snapshot, Snapshot)>,
}

impl RemovalPlan {
    /// Только работа с памятью, без повторного снятия метаданных и чтения файлов.
    /// Весь набор проверяется заранее: нельзя оставить копию, чей inode выбран где-то ещё.
    pub fn new(report: &crate::dupes::DupeReport, targets: &[PathBuf]) -> Result<Self, FsError> {
        if targets.is_empty() {
            return Err(FsError::Unsupported {
                what: "не выбраны дубликаты",
            });
        }
        let mut index = HashMap::new();
        for (group_id, group) in report.groups.iter().enumerate() {
            for member in &group.members {
                if index
                    .insert(member.path.as_path(), (group_id, member))
                    .is_some()
                {
                    return Err(FsError::Unsupported {
                        what: "неоднозначный путь в отчёте дубликатов",
                    });
                }
            }
        }
        let mut selected_paths = HashSet::new();
        let mut selected_ids = HashSet::new();
        let mut selected = Vec::with_capacity(targets.len());
        for path in targets {
            if !selected_paths.insert(path.as_path()) {
                return Err(FsError::Unsupported {
                    what: "путь выбран больше одного раза",
                });
            }
            let (group_id, member) = index
                .get(path.as_path())
                .ok_or_else(|| FsError::NotFound { path: path.clone() })?;
            if member.same_link {
                return Err(FsError::Unsupported {
                    what: "выбрано повторное имя той же записи",
                });
            }
            let shot = report
                .snapshots
                .get(path)
                .filter(|shot| shot.path == *path)
                .ok_or_else(|| changed(path))?;
            if shot.is_dir
                || shot.is_symlink
                || !matches!(shot.id, FileId::Inode { .. })
                || shot.modified.is_none()
            {
                return Err(FsError::Unsupported {
                    what: "нет надёжного снимка выбранного файла",
                });
            }
            if !selected_ids.insert(shot.id.clone()) {
                return Err(FsError::Unsupported {
                    what: "выбрано несколько имён одной записи",
                });
            }
            selected.push((shot, *group_id));
        }
        // Для каждой группы ищем копию только раз: даже полный отчёт на 10 000 файлов
        // не должен превращать обработчик команды в квадратичное сравнение путей.
        let mut keepers: HashMap<usize, &Snapshot> = HashMap::new();
        let mut pairs = Vec::with_capacity(selected.len());
        for (target, group_id) in selected {
            let keeper = if let Some(keeper) = keepers.get(&group_id) {
                *keeper
            } else {
                let keeper = report.groups[group_id]
                    .members
                    .iter()
                    .filter(|member| !selected_paths.contains(member.path.as_path()))
                    .filter_map(|member| {
                        report
                            .snapshots
                            .get(&member.path)
                            .filter(|shot| shot.path == member.path)
                    })
                    .find(|shot| {
                        !shot.is_dir
                            && !shot.is_symlink
                            && shot.modified.is_some()
                            && matches!(shot.id, FileId::Inode { .. })
                            && !selected_ids.contains(&shot.id)
                    })
                    .ok_or(FsError::Unsupported {
                        what: "нет отдельной оставляемой копии",
                    })?;
                keepers.insert(group_id, keeper);
                keeper
            };
            pairs.push((target.clone(), keeper.clone()));
        }
        Ok(Self { pairs })
    }

    /// Пока корзина отключена, выполнение отказывает до чтения и до изменений диска.
    /// Подготовительный механизм перепроверки остаётся недоступным для реального удаления.
    pub fn execute(&self, _control: &dyn Control) -> Result<OpReport, FsError> {
        // Корзина отключена; план не должен запускать дорогую проверку или удалять без неё.
        Err(ops::trash_removal_unavailable())
    }

    fn execute_with(
        &self,
        control: &dyn Control,
        mut remove: impl FnMut(&Confirmed, &dyn Control) -> Result<OpReport, FsError>,
    ) -> Result<OpReport, FsError> {
        let _guard = loop {
            if control.is_cancelled() {
                return Ok(OpReport {
                    canceled: true,
                    ..OpReport::default()
                });
            }
            match REMOVAL_LOCK.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(FsError::Io {
                        path: None,
                        message: "блокировка проверки дубликатов повреждена".to_string(),
                    });
                }
            }
        };
        let mut total = OpReport::default();
        for (target, keeper) in &self.pairs {
            let result = (|| {
                if control.is_cancelled() {
                    return Err(FsError::Canceled);
                }
                if !verify_pair(target, keeper, control)? {
                    return Err(FsError::ChangedOnDisk {
                        path: target.path.clone(),
                    });
                }
                // Последняя проверка оставляемой копии перед корзиной; она не атомарна с ней.
                if !keeper.still_same() {
                    return Err(changed(&keeper.path));
                }
                if control.is_cancelled() {
                    return Err(FsError::Canceled);
                }
                let confirmed = Confirmed {
                    path: target.path.clone(),
                    shot: target.clone(),
                    tree: None,
                };
                remove(&confirmed, control)
            })();
            match result {
                Err(FsError::Canceled) => {
                    total.canceled = true;
                    return Ok(total);
                }
                Err(error) if total.items() > 0 => {
                    total.error = Some(error);
                    return Ok(total);
                }
                Err(error) => return Err(error),
                Ok(mut one) => {
                    total.files += one.files;
                    total.dirs += one.dirs;
                    total.bytes += one.bytes;
                    total.removed.append(&mut one.removed);
                    total.possibly_changed.append(&mut one.possibly_changed);
                    total.notes.append(&mut one.notes);
                    if one.canceled {
                        total.canceled = true;
                        return Ok(total);
                    }
                    if let Some(error) = one.error {
                        total.error = Some(error);
                        return Ok(total);
                    }
                    // remove_exact для одного файла не должен вернуть пустой успех или конфликт.
                    if one.pending.is_some()
                        || one.files != 1
                        || total.removed.last() != Some(&target.path)
                    {
                        let error = FsError::Io {
                            path: Some(target.path.clone()),
                            message: "неполный ответ корзины".to_string(),
                        };
                        if total.items() == 0 {
                            return Err(error);
                        }
                        total.error = Some(error);
                        return Ok(total);
                    }
                }
            }
        }
        Ok(total)
    }
}

/// Сравнить две *ранее выбранные* записи по байтам. `false` — содержимое не совпало;
/// ошибка — объект изменился, не читается, отменён или безопасное открытие недоступно.
/// Возвращаемый успех не делает последующее удаление атомарным с этой проверкой.
pub(crate) fn verify_pair(
    target: &Snapshot,
    keeper: &Snapshot,
    control: &dyn Control,
) -> Result<bool, FsError> {
    if control.is_cancelled() {
        return Err(FsError::Canceled);
    }
    if target.path == keeper.path || target.id == keeper.id {
        return Err(FsError::Unsupported {
            what: "одна запись не может быть оставляемой копией самой себя",
        });
    }
    // Без inode и времени изменения снимок слишком слаб для подтверждения удаления.
    if !matches!(target.id, FileId::Inode { .. })
        || !matches!(keeper.id, FileId::Inode { .. })
        || target.modified.is_none()
        || keeper.modified.is_none()
    {
        return Err(FsError::Unsupported {
            what: "нет проверяемой идентичности или времени изменения файла",
        });
    }
    let mut a = open_snapshot(target)?;
    let mut b = open_snapshot(keeper)?;
    let mut left = vec![0u8; CHUNK];
    let mut right = vec![0u8; CHUNK];
    let mut total = 0u64;
    let mut same = true;
    loop {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let read_a = fill(&mut a, &mut left, &target.path, control)?;
        let read_b = fill(&mut b, &mut right, &keeper.path, control)?;
        total += read_a as u64;
        control.add_bytes((read_a + read_b) as u64);
        if read_a != read_b || left[..read_a] != right[..read_b] {
            same = false;
            break;
        }
        if read_a == 0 {
            break;
        }
    }
    if control.is_cancelled() {
        return Err(FsError::Canceled);
    }
    check_opened(&a, target)?;
    check_opened(&b, keeper)?;
    if !target.still_same() {
        return Err(changed(&target.path));
    }
    if !keeper.still_same() {
        return Err(changed(&keeper.path));
    }
    if same && (total != target.size || total != keeper.size) {
        return Err(changed(&target.path));
    }
    Ok(same)
}

fn changed(path: &Path) -> FsError {
    FsError::ElementChanged {
        path: path.to_path_buf(),
    }
}

fn fill(
    file: &mut std::fs::File,
    buffer: &mut [u8],
    path: &Path,
    control: &dyn Control,
) -> Result<usize, FsError> {
    let mut total = 0;
    while total < buffer.len() {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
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
    let metadata = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, &expected.path))?;
    if !metadata.file_type().is_file() {
        return Err(changed(&expected.path));
    }
    let actual = ops::snapshot_from_metadata(&expected.path, &metadata);
    if !expected.same_element(&actual) {
        return Err(changed(&expected.path));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn open_snapshot(expected: &Snapshot) -> Result<std::fs::File, FsError> {
    open_snapshot_with(expected, || {})
}

#[cfg(target_os = "linux")]
fn open_snapshot_with(
    expected: &Snapshot,
    before_open: impl FnOnce(),
) -> Result<std::fs::File, FsError> {
    use rustix::fs::{self, Mode, OFlags};
    use std::os::fd::AsRawFd;

    let path = &expected.path;
    if expected.is_dir || expected.is_symlink || !expected.still_same() {
        return Err(changed(path));
    }
    before_open();
    let err = |error: rustix::io::Errno| {
        FsError::from_io(
            &std::io::Error::from_raw_os_error(error.raw_os_error()),
            path,
        )
    };
    // O_PATH не открывает устройство и не ждёт FIFO. NOFOLLOW не разворачивает последнюю ссылку.
    let fd = fs::open(
        path,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(err)?;
    let handle = std::fs::File::from(fd);
    check_opened(&handle, expected)?;
    // Якорим каталог /proc/self/fd и проверяем, что это действительно procfs, а не подмена пути.
    let dir = fs::open(
        "/proc/self/fd",
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(err)?;
    let stat = fs::fstatfs(&dir).map_err(err)?;
    const PROC_SUPER_MAGIC: u64 = 0x9fa0;
    if stat.f_type as u64 != PROC_SUPER_MAGIC {
        return Err(FsError::Unsupported {
            what: "нет проверенного procfs для чтения дескриптора",
        });
    }
    let name = handle.as_raw_fd().to_string();
    let fd = fs::openat(
        &dir,
        name.as_str(),
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(err)?;
    let file = std::fs::File::from(fd);
    check_opened(&file, expected)?;
    Ok(file)
}

#[cfg(not(target_os = "linux"))]
fn open_snapshot(_expected: &Snapshot) -> Result<std::fs::File, FsError> {
    Err(FsError::Unsupported {
        what: "безопасное открытие для проверки дубликатов на этой ОС пока недоступно",
    })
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
            let path = std::env::temp_dir().join(format!(
                "tn-dupe-verify-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn file(&self, name: &str, body: &[u8]) -> Snapshot {
            let path = self.0.join(name);
            fs::write(&path, body).unwrap();
            ops::snapshot(&path).unwrap()
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn report(shots: &[Snapshot]) -> crate::dupes::DupeReport {
        let mut report = crate::dupes::DupeReport::default();
        let mut seen = HashSet::new();
        let members = shots
            .iter()
            .map(|shot| {
                report.snapshots.insert(shot.path.clone(), shot.clone());
                crate::dupes::DupeMember {
                    path: shot.path.clone(),
                    same_link: !seen.insert(shot.id.clone()),
                }
            })
            .collect();
        report.groups.push(crate::dupes::DupeGroup {
            size: shots[0].size,
            sha256: String::new(),
            empty: false,
            members,
        });
        report
    }

    fn simulated_trash(target: &Confirmed, _: &dyn Control) -> Result<OpReport, FsError> {
        // Только тестовая подмена: настоящее выполнение сейчас отключено.
        if !target.shot.still_same() {
            return Err(changed(&target.path));
        }
        fs::remove_file(&target.path).map_err(|error| FsError::from_io(&error, &target.path))?;
        Ok(OpReport {
            files: 1,
            bytes: target.shot.size,
            removed: vec![target.path.clone()],
            ..OpReport::default()
        })
    }

    #[test]
    fn plan_refuses_aliases_and_selecting_all_physical_copies() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let hard = dir.0.join("hard");
        fs::hard_link(&a.path, &hard).unwrap();
        let hard = ops::snapshot(&hard).unwrap();
        let report = report(&[a.clone(), hard.clone(), b.clone()]);
        assert!(
            RemovalPlan::new(&report, &[a.path.clone(), b.path.clone()]).is_err(),
            "не оставить за копию alias выбранной записи"
        );
        assert!(
            RemovalPlan::new(&report, &[hard.path.clone()]).is_err(),
            "same_link нельзя выбирать"
        );
        assert!(RemovalPlan::new(&report, &[a.path.clone(), a.path.clone()]).is_err());
        assert!(RemovalPlan::new(&report, &[dir.0.join("unknown")]).is_err());
        assert!(RemovalPlan::new(&report, &[a.path.clone()]).is_ok());
        let mut broken = report.clone();
        broken.snapshots.remove(&b.path);
        assert!(
            RemovalPlan::new(&broken, &[a.path.clone()]).is_err(),
            "нет снимка независимой копии"
        );
    }

    #[test]
    fn plan_excludes_selected_inode_even_if_it_appears_in_another_group() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let c = dir.file("c", b"abc");
        let alias = dir.0.join("alias");
        fs::hard_link(&b.path, &alias).unwrap();
        let alias = ops::snapshot(&alias).unwrap();
        let mut r = report(&[a.clone(), alias.clone()]);
        let r2 = report(&[b.clone(), c.clone()]);
        r.groups.extend(r2.groups);
        r.snapshots.extend(r2.snapshots);
        assert!(RemovalPlan::new(&r, &[a.path.clone(), b.path.clone()]).is_err());
    }

    #[test]
    fn real_plan_refuses_before_deleting_while_trash_is_disabled() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let plan = RemovalPlan::new(&report(&[a.clone(), b.clone()]), &[a.path.clone()]).unwrap();
        assert_eq!(
            plan.execute(&ops::CancelToken::new()).unwrap_err().code(),
            "unsupported"
        );
        assert_eq!(fs::read(a.path).unwrap(), b"abc");
        assert_eq!(fs::read(b.path).unwrap(), b"abc");
    }

    #[test]
    fn plan_verifies_every_pair_and_reports_successful_steps() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let c = dir.file("c", b"abc");
        let plan = RemovalPlan::new(
            &report(&[a.clone(), b.clone(), c.clone()]),
            &[a.path.clone(), b.path.clone()],
        )
        .unwrap();
        let result = plan
            .execute_with(&ops::CancelToken::new(), simulated_trash)
            .unwrap();
        assert_eq!(result.removed, vec![a.path.clone(), b.path.clone()]);
        assert_eq!(result.files, 2);
        assert_eq!(result.state(), ops::OpState::Done);
        assert_eq!(fs::read(&c.path).unwrap(), b"abc");
    }

    #[test]
    fn mismatch_and_disappearing_keeper_are_fail_closed() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abd");
        let plan = RemovalPlan::new(&report(&[a.clone(), b.clone()]), &[a.path.clone()]).unwrap();
        assert!(matches!(
            plan.execute_with(&ops::CancelToken::new(), simulated_trash),
            Err(FsError::ChangedOnDisk { .. })
        ));
        assert!(a.path.exists());
        fs::remove_file(&b.path).unwrap();
        assert!(
            plan.execute_with(&ops::CancelToken::new(), simulated_trash)
                .is_err()
        );
        assert!(a.path.exists());
    }

    #[test]
    fn keeper_change_after_first_step_reports_partial_and_stops() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let c = dir.file("c", b"abc");
        let plan = RemovalPlan::new(
            &report(&[a.clone(), b.clone(), c.clone()]),
            &[a.path.clone(), b.path.clone()],
        )
        .unwrap();
        let result = plan
            .execute_with(&ops::CancelToken::new(), |target, control| {
                let result = simulated_trash(target, control);
                fs::write(&c.path, b"changed").unwrap();
                result
            })
            .unwrap();
        assert_eq!(result.removed, vec![a.path.clone()]);
        assert_eq!(result.state(), ops::OpState::Partial);
        assert!(result.error.is_some());
        assert!(b.path.exists());
    }

    #[test]
    fn uncertain_removal_path_is_not_lost_by_plan_aggregation() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let plan = RemovalPlan::new(&report(&[a.clone(), b.clone()]), &[a.path.clone()]).unwrap();
        let result = plan
            .execute_with(&ops::CancelToken::new(), |target, _| {
                Ok(OpReport {
                    error: Some(FsError::Io {
                        path: Some(target.path.clone()),
                        message: "результат неизвестен".to_string(),
                    }),
                    possibly_changed: vec![target.path.clone()],
                    ..OpReport::default()
                })
            })
            .unwrap();
        assert_eq!(result.state(), ops::OpState::Partial);
        assert_eq!(result.possibly_changed, vec![a.path.clone()]);
        assert!(result.removed.is_empty());
        assert!(a.path.exists() && b.path.exists());
    }

    #[test]
    fn cancellation_after_first_step_preserves_partial_removal_list() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let c = dir.file("c", b"abc");
        let plan = RemovalPlan::new(
            &report(&[a.clone(), b.clone(), c.clone()]),
            &[a.path.clone(), b.path.clone()],
        )
        .unwrap();
        let token = ops::CancelToken::new();
        let result = plan
            .execute_with(&token, |target, control| {
                let result = simulated_trash(target, control);
                token.cancel();
                result
            })
            .unwrap();
        assert_eq!(result.removed, vec![a.path.clone()]);
        assert!(result.canceled);
        assert!(b.path.exists() && c.path.exists());
    }

    #[test]
    fn concurrent_plans_in_the_same_process_are_serialized() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let report = report(&[a.clone(), b.clone()]);
        let first = RemovalPlan::new(&report, &[a.path.clone()]).unwrap();
        let second = RemovalPlan::new(&report, &[b.path.clone()]).unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (second_tx, second_rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let thread = scope.spawn(move || {
                first.execute_with(&ops::CancelToken::new(), |target, control| {
                    entered_tx.send(()).unwrap();
                    release_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    simulated_trash(target, control)
                })
            });
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let other = scope.spawn(|| {
                let outcome = second.execute_with(&ops::CancelToken::new(), simulated_trash);
                second_tx.send(()).unwrap();
                outcome
            });
            assert!(
                second_rx
                    .recv_timeout(std::time::Duration::from_millis(100))
                    .is_err()
            );
            release_tx.send(()).unwrap();
            assert!(thread.join().unwrap().is_ok());
            assert!(other.join().unwrap().is_err());
        });
        assert_eq!(fs::read(&b.path).unwrap(), b"abc");
    }

    #[test]
    fn waiting_for_another_plan_can_be_canceled() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let report = report(&[a.clone(), b.clone()]);
        let first = RemovalPlan::new(&report, &[a.path.clone()]).unwrap();
        let second = RemovalPlan::new(&report, &[b.path.clone()]).unwrap();
        let token = ops::CancelToken::new();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let owner = scope.spawn(move || {
                first.execute_with(&ops::CancelToken::new(), |target, control| {
                    entered_tx.send(()).unwrap();
                    release_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    simulated_trash(target, control)
                })
            });
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let waiter = scope.spawn(|| second.execute_with(&token, simulated_trash));
            token.cancel();
            let result = waiter.join().unwrap().unwrap();
            assert!(result.canceled && result.removed.is_empty());
            release_tx.send(()).unwrap();
            assert!(owner.join().unwrap().is_ok());
        });
        assert!(b.path.exists());
    }

    #[test]
    fn trash_failure_after_success_reports_partial() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let c = dir.file("c", b"abc");
        let plan = RemovalPlan::new(
            &report(&[a.clone(), b.clone(), c.clone()]),
            &[a.path.clone(), b.path.clone()],
        )
        .unwrap();
        let mut calls = 0;
        let result = plan
            .execute_with(&ops::CancelToken::new(), |target, control| {
                calls += 1;
                if calls == 1 {
                    simulated_trash(target, control)
                } else {
                    Err(FsError::TrashUnavailable {
                        message: "test".to_string(),
                    })
                }
            })
            .unwrap();
        assert_eq!(result.removed, vec![a.path.clone()]);
        assert_eq!(result.state(), ops::OpState::Partial);
        assert!(matches!(
            result.error,
            Some(FsError::TrashUnavailable { .. })
        ));
        assert!(b.path.exists() && c.path.exists());
    }

    #[test]
    fn queued_plans_cannot_both_remove_the_last_copies() {
        let dir = Temp::new();
        let a = dir.file("a", b"abc");
        let b = dir.file("b", b"abc");
        let report = report(&[a.clone(), b.clone()]);
        let first = RemovalPlan::new(&report, &[a.path.clone()]).unwrap();
        let second = RemovalPlan::new(&report, &[b.path.clone()]).unwrap();
        first
            .execute_with(&ops::CancelToken::new(), simulated_trash)
            .unwrap();
        assert!(
            second
                .execute_with(&ops::CancelToken::new(), simulated_trash)
                .is_err()
        );
        assert_eq!(fs::read(&b.path).unwrap(), b"abc");
    }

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
            rustix::fs::mkfifoat(
                rustix::fs::CWD,
                &original.path,
                rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            )
            .unwrap();
        });
        assert!(
            result.is_err(),
            "FIFO не открыт для чтения и не блокирует поток"
        );
    }

    struct ChangeDuringRead {
        path: PathBuf,
        done: AtomicBool,
    }
    impl Control for ChangeDuringRead {
        fn is_cancelled(&self) -> bool {
            false
        }
        fn add_bytes(&self, _: u64) {
            if !self.done.swap(true, Ordering::SeqCst) {
                fs::write(&self.path, b"new contents").unwrap();
            }
        }
    }
    #[test]
    fn change_during_read_is_not_an_equal_pair() {
        let dir = Temp::new();
        let a = dir.file("a", &vec![1; CHUNK * 2]);
        let b = dir.file("b", &vec![1; CHUNK * 2]);
        let control = ChangeDuringRead {
            path: b.path.clone(),
            done: AtomicBool::new(false),
        };
        assert!(matches!(
            verify_pair(&a, &b, &control),
            Err(FsError::ElementChanged { .. })
        ));
    }

    struct CancelDuringRead(AtomicBool);
    impl Control for CancelDuringRead {
        fn is_cancelled(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
        fn add_bytes(&self, _: u64) {
            self.0.store(true, Ordering::SeqCst);
        }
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
