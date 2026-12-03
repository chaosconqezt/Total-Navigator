//! Корзина: что в ней лежит и как взять обратно (`FM-77`).
//!
//! Отправка в корзину была (`DeleteMode::Trash`), возврата не было вовсе: пока файловую отмену
//! выпиливали (`FM-76`), корзина осталась дверью в одну сторону. Здесь — вторая половина, и только
//! она: **список** и **возврат**. Ни истории операций, ни «вернуть всё», ни выбора «заменить»:
//! занятый путь — отказ; защита от гонки при восстановлении зависит от платформенной корзины
//! (`FS-SAFETY.md` §3, §7).
//!
//! Порядок один и тот же на все случаи: сначала читаем корзину (недоступна — отказ с причиной, а не
//! пустой список), потом сверяем каждый путь, и только потом отдаём команду системе. Отмена на любом
//! шаге называет и то, что уже вернулось, и то, до чего не дошли.

use std::path::PathBuf;

use crate::error::FsError;
use crate::ops::{Control, OpState};

/// Запись корзины — как её видит человек: где лежало, когда удалено, сколько весило.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashedItem {
    /// Системный идентификатор записи (на freedesktop — путь к `.trashinfo`). Нужен, чтобы
    /// отличить две записи с одним и тем же исходным путём.
    pub id: String,
    /// Где элемент лежал до удаления: именно этот путь человек и увидит.
    pub original: PathBuf,
    /// Секунды от `UNIX_EPOCH`; `0` — время неизвестно, и мы это не выдумываем.
    pub deleted_at: u64,
    /// Размер файла в байтах, если это файл.
    pub size: Option<u64>,
    /// Сколько записей внутри, если это каталог.
    pub entries: Option<usize>,
}

impl TrashedItem {
    /// Имя элемента: последняя часть исходного пути.
    pub fn name(&self) -> String {
        self.original
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.original.display().to_string())
    }
}

/// Почему запись не вернулась. Причина называется словом, а не «ошибка»: человеку решать.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreProblem {
    /// На исходном месте уже что-то есть. Заменять нельзя: это чужие данные.
    Occupied,
    /// Записи с таким путём в корзине нет — её вернули раньше или удалили окончательно.
    Missing,
    /// С этим путём в корзине **две** записи: какую вернуть — не догадываемся.
    Twice,
    /// Система отказала: текст отказа передаётся как есть, без пересказа.
    Refused(String),
}

impl RestoreProblem {
    pub fn id(&self) -> &'static str {
        match self {
            RestoreProblem::Occupied => "occupied",
            RestoreProblem::Missing => "missing",
            RestoreProblem::Twice => "twice",
            RestoreProblem::Refused(_) => "refused",
        }
    }

    pub fn text(&self) -> String {
        match self {
            RestoreProblem::Occupied => "на исходном месте уже есть файл — не заменяю".to_string(),
            RestoreProblem::Missing => "в корзине такой записи нет".to_string(),
            RestoreProblem::Twice => "с этим путём в корзине две записи — скажи, какая".to_string(),
            RestoreProblem::Refused(detail) => format!("корзина отказала: {detail}"),
        }
    }
}

/// Одна неудача: путь и причина.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreFailure {
    pub path: PathBuf,
    pub problem: RestoreProblem,
}

/// Итог возврата. `restored` и `failed` — про то, что пробовали; `left` — до чего не дошли
/// (отмена посреди). Пустой `left` при `canceled` значит «успели всё, что собирались».
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub restored: Vec<PathBuf>,
    pub failed: Vec<RestoreFailure>,
    pub left: Vec<PathBuf>,
    pub canceled: bool,
}

impl RestoreReport {
    /// Итог одним словом — по тем же правилам, что у `OpReport` (`FM-84`): успех не выдаётся за
    /// успех, если что-то не вернулось, а «ничего не сделано» не выдаётся за «частично».
    pub fn state(&self) -> OpState {
        if !self.failed.is_empty() {
            return if self.restored.is_empty() {
                OpState::Failed
            } else {
                OpState::Partial
            };
        }
        if self.canceled {
            return if self.restored.is_empty() {
                OpState::Canceled
            } else {
                OpState::Partial
            };
        }
        OpState::Done
    }
}

/// Всё, что лежит в системной корзине. Недоступная корзина — отказ с причиной: пустой список
/// человек прочитал бы как «там ничего нет» и не понял бы, почему вернуть нельзя.
pub fn list() -> Result<Vec<TrashedItem>, FsError> {
    let items = raw_list()?;
    let mut found = Vec::with_capacity(items.len());
    for item in items {
        // Размер — приятное дополнение, а не условие: не спросили — так и говорим (`None`).
        let (size, entries) = match trash::os_limited::metadata(&item) {
            Ok(metadata) => (metadata.size.size(), metadata.size.entries()),
            Err(_) => (None, None),
        };
        found.push(TrashedItem {
            id: item.id.to_string_lossy().into_owned(),
            original: item.original_path(),
            deleted_at: u64::try_from(item.time_deleted).unwrap_or(0),
            size,
            entries,
        });
    }
    found.sort_by(|left, right| {
        right
            .deleted_at
            .cmp(&left.deleted_at)
            .then_with(|| left.original.cmp(&right.original))
    });
    Ok(found)
}

/// Вернуть записи корзины на их исходные места.
///
/// Один путь — одна запись. Путь занят, записи нет, записей две, система отказала — это строки
/// отчёта, а не повод заменить чужой файл или «взять хоть что-нибудь». Отмена останавливает работу
/// и называет, что уже вернулось и до чего не дошли.
pub fn restore(targets: &[PathBuf], control: &dyn Control) -> Result<RestoreReport, FsError> {
    let items = raw_list()?;
    let mut report = RestoreReport::default();
    for (index, target) in targets.iter().enumerate() {
        if control.is_cancelled() {
            report.canceled = true;
            report.left.extend(targets[index..].iter().cloned());
            break;
        }
        let mut matches: Vec<&trash::TrashItem> = items
            .iter()
            .filter(|item| item.original_path() == *target)
            .collect();
        matches.sort_by_key(|item| std::cmp::Reverse(item.time_deleted));
        let failure = match matches.len() {
            0 => Some(RestoreProblem::Missing),
            _ if matches.len() > 1 => Some(RestoreProblem::Twice),
            // exists() следует по ссылке и считает висящую ссылку свободным именем.
            _ => match occupied(target) {
                Ok(true) => Some(RestoreProblem::Occupied),
                Err(error) => Some(RestoreProblem::Refused(format!("не удалось проверить назначение: {error}"))),
                Ok(false) => {
                    // Библиотека отвечает за свою проверку коллизии; отдельной атомарной защиты
                    // между этой сверкой и системным восстановлением здесь нет.
                    match trash::os_limited::restore_all([matches[0].clone()]) {
                        Ok(()) => {
                            report.restored.push(target.clone());
                            None
                        }
                        Err(trash::Error::RestoreCollision { .. }) => Some(RestoreProblem::Occupied),
                        Err(trash::Error::RestoreTwins { .. }) => Some(RestoreProblem::Twice),
                        Err(error) => Some(RestoreProblem::Refused(error.to_string())),
                    }
                }
            }
        };
        if let Some(problem) = failure {
            report.failed.push(RestoreFailure {
                path: target.clone(),
                problem,
            });
        }
    }
    Ok(report)
}

fn occupied(path: &std::path::Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Сырые записи системы: одно место, где `trash` знает про платформу, и один перевод отказа.
fn raw_list() -> Result<Vec<trash::TrashItem>, FsError> {
    trash::os_limited::list().map_err(|error| FsError::TrashUnavailable {
        message: error.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_occupies_a_restore_destination() {
        let dir = std::env::temp_dir().join(format!("tn-trash-dangling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        let target = dir.join("target");
        std::os::unix::fs::symlink(dir.join("missing"), &target).expect("висящая ссылка");
        assert!(!target.exists(), "обычная exists не видит ссылку");
        assert!(occupied(&target).expect("проверка"), "имя занято самой ссылкой");
        assert!(std::fs::symlink_metadata(&target).expect("ссылка на месте").file_type().is_symlink());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Занятое место, две записи и отсутствие — три разных слова, а не одно «ошибка».
    #[test]
    fn three_problems_are_three_words() {
        assert_eq!(RestoreProblem::Occupied.id(), "occupied");
        assert_eq!(RestoreProblem::Missing.id(), "missing");
        assert_eq!(RestoreProblem::Twice.id(), "twice");
        for problem in [
            RestoreProblem::Occupied,
            RestoreProblem::Missing,
            RestoreProblem::Twice,
            RestoreProblem::Refused("нет прав".to_string()),
        ] {
            assert!(!problem.text().is_empty(), "у причины есть текст: {problem:?}");
        }
    }

    /// Итог возврата считается здесь, а не каждой дверью по-своему.
    #[test]
    fn the_state_of_a_restore_is_counted_once() {
        let mut report = RestoreReport::default();
        assert_eq!(report.state(), OpState::Done);

        report.restored.push(PathBuf::from("/a"));
        assert_eq!(report.state(), OpState::Done, "всё вернулось");

        report.failed.push(RestoreFailure {
            path: PathBuf::from("/b"),
            problem: RestoreProblem::Occupied,
        });
        assert_eq!(report.state(), OpState::Partial, "часть вернулась, часть нет");

        let only_failed = RestoreReport {
            failed: report.failed.clone(),
            ..RestoreReport::default()
        };
        assert_eq!(only_failed.state(), OpState::Failed, "ни одна не вернулась");

        let stopped = RestoreReport {
            canceled: true,
            left: vec![PathBuf::from("/c")],
            ..RestoreReport::default()
        };
        assert_eq!(stopped.state(), OpState::Canceled, "отменили до первой");
    }
}
