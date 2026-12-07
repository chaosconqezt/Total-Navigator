//! Системная корзина: список и возврат.
//!
//! Список читается через `trash`, а возврат сделан свой (`trashbin::restore_one`): перенос между
//! закреплёнными каталогами корзины и назначения, отказ при занятом имени, сверка `.trashinfo` с
//! тем путём, куда возвращаем. Платформенный `trash::restore` не используется: он создаёт
//! заглушку и заменяет её обычным `rename`, а конкурент может подставить на её место чужой файл.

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

/// Способ выбрать запись корзины. По исходному пути неоднозначные дубли отвергаются; по ID
/// выбирается конкретный `.trashinfo` из результата [`list`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreTarget {
    /// Исходный путь; неоднозначные записи не угадываются.
    Path(PathBuf),
    /// Стабильный ID из `TrashedItem::id`.
    Id(String),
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
    /// Возврат на этой платформе ещё не сделан (не-Unix).
    Unavailable,
    /// Не удалось проверить путь: текст причины передаётся как есть.
    Refused(String),
}

impl RestoreProblem {
    pub fn id(&self) -> &'static str {
        match self {
            RestoreProblem::Occupied => "occupied",
            RestoreProblem::Missing => "missing",
            RestoreProblem::Twice => "twice",
            RestoreProblem::Unavailable => "unavailable",
            RestoreProblem::Refused(_) => "refused",
        }
    }

    pub fn text(&self) -> String {
        match self {
            RestoreProblem::Occupied => "на исходном месте уже есть файл — не заменяю".to_string(),
            RestoreProblem::Missing => "в корзине такой записи нет".to_string(),
            RestoreProblem::Twice => "с этим путём в корзине несколько записей — выбери конкретную по ID из списка корзины".to_string(),
            RestoreProblem::Unavailable => "возврат пока только на Unix: на Windows своя корзина ещё не сделана".to_string(),
            RestoreProblem::Refused(detail) => format!("проверка не удалась: {detail}"),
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
    /// Итог одним словом — по тем же правилам, что у `OpReport`: успех не выдаётся за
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

/// Вернуть записи, названные исходными путями. На Unix каждая запись сверяется с `.trashinfo` и
/// переносится собственным `restore_one`; занятое имя и неоднозначность дают явный отказ. На
/// платформах без проверенной реализации (сейчас Windows) содержимое корзины не изменяется.
pub fn restore(targets: &[PathBuf], control: &dyn Control) -> Result<RestoreReport, FsError> {
    let targets = targets
        .iter()
        .cloned()
        .map(RestoreTarget::Path)
        .collect::<Vec<_>>();
    restore_selected(&targets, control)
}

/// Вернуть точно названные записи корзины. `Path` сохраняет прежнее поведение, `Id` позволяет
/// выбрать одну из нескольких записей, у которых совпадает исходный путь.
pub fn restore_selected(
    targets: &[RestoreTarget],
    control: &dyn Control,
) -> Result<RestoreReport, FsError> {
    let items = raw_list()?;
    Ok(restore_selected_using(targets, control, &items))
}

#[cfg(test)]
fn restore_using(
    targets: &[PathBuf],
    control: &dyn Control,
    items: &[trash::TrashItem],
) -> RestoreReport {
    let targets = targets
        .iter()
        .cloned()
        .map(RestoreTarget::Path)
        .collect::<Vec<_>>();
    restore_selected_using(&targets, control, items)
}

fn restore_selected_using(
    targets: &[RestoreTarget],
    control: &dyn Control,
    items: &[trash::TrashItem],
) -> RestoreReport {
    let mut report = RestoreReport::default();
    for (index, selector) in targets.iter().enumerate() {
        if control.is_cancelled() {
            report.canceled = true;
            report.left.extend(
                targets[index..]
                    .iter()
                    .map(|remaining| selected_path(remaining, items)),
            );
            break;
        }
        let target = selected_path(selector, items);
        let matches: Vec<&trash::TrashItem> = items
            .iter()
            .filter(|item| match selector {
                RestoreTarget::Path(path) => item.original_path() == *path,
                RestoreTarget::Id(id) => item.id.to_string_lossy() == id.as_str(),
            })
            .collect();
        if matches.len() == 1 {
            control.start_file(&target, 0);
        }
        let outcome = match matches.len() {
            0 => Err(RestoreProblem::Missing),
            _ if matches.len() > 1 => Err(RestoreProblem::Twice),
            // `exists()` следует по ссылке и считает висящую ссылку свободным именем.
            _ => match occupied(&target) {
                Ok(true) => Err(RestoreProblem::Occupied),
                Err(error) => Err(RestoreProblem::Refused(format!(
                    "не удалось проверить назначение: {error}"
                ))),
                Ok(false) => restore_item(&matches[0], &target),
            },
        };
        match outcome {
            Ok(()) => {
                control.add_file();
                report.restored.push(target.clone())
            }
            Err(problem) => report.failed.push(RestoreFailure {
                path: target,
                problem,
            }),
        }
    }
    report
}

fn selected_path(selector: &RestoreTarget, items: &[trash::TrashItem]) -> PathBuf {
    match selector {
        RestoreTarget::Path(path) => path.clone(),
        RestoreTarget::Id(id) => items
            .iter()
            .find(|item| item.id.to_string_lossy() == id.as_str())
            .map(trash::TrashItem::original_path)
            .unwrap_or_else(|| PathBuf::from(id)),
    }
}

/// Вернуть одну запись: на Unix — своим переносом по закреплённым каталогам.
fn restore_item(item: &trash::TrashItem, target: &std::path::Path) -> Result<(), RestoreProblem> {
    #[cfg(unix)]
    {
        crate::trashbin::restore_one(std::path::Path::new(&item.id), target)
    }
    #[cfg(not(unix))]
    {
        let _ = (item, target);
        Err(RestoreProblem::Unavailable)
    }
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
        assert!(
            occupied(&target).expect("проверка"),
            "имя занято самой ссылкой"
        );
        assert!(
            std::fs::symlink_metadata(&target)
                .expect("ссылка на месте")
                .file_type()
                .is_symlink()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Занятое место, две записи и отсутствие — три разных слова, а не одно «ошибка».
    #[test]
    fn three_problems_are_three_words() {
        assert_eq!(RestoreProblem::Occupied.id(), "occupied");
        assert_eq!(RestoreProblem::Missing.id(), "missing");
        assert_eq!(RestoreProblem::Twice.id(), "twice");
        assert_eq!(RestoreProblem::Unavailable.id(), "unavailable");
        for problem in [
            RestoreProblem::Occupied,
            RestoreProblem::Missing,
            RestoreProblem::Twice,
            RestoreProblem::Unavailable,
            RestoreProblem::Refused("нет прав".to_string()),
        ] {
            assert!(
                !problem.text().is_empty(),
                "у причины есть текст: {problem:?}"
            );
        }
    }

    /// Запись без настоящей `.trashinfo` ничего не возвращает: сверять путь не с чем.
    #[test]
    fn an_entry_without_a_real_record_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("tn-trash-refuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let target = dir.join("original");
        let item = trash::TrashItem {
            id: "record.trashinfo".into(),
            name: "original".into(),
            original_parent: dir.clone(),
            time_deleted: 1,
        };
        let report = restore_using(
            &[target.clone()],
            &crate::ops::CancelToken::new(),
            &[item.clone()],
        );
        assert!(report.restored.is_empty());
        #[cfg(unix)]
        assert!(
            matches!(report.failed[0].problem, RestoreProblem::Refused(_)),
            "причина названа: {:?}",
            report.failed[0].problem
        );
        #[cfg(not(unix))]
        assert_eq!(report.failed[0].problem, RestoreProblem::Unavailable);
        assert_eq!(report.state(), OpState::Failed);
        assert!(!target.exists(), "даже заглушка не создана");
        std::fs::write(&target, b"foreign").unwrap();
        let report = restore_using(&[target.clone()], &crate::ops::CancelToken::new(), &[item]);
        assert_eq!(report.failed[0].problem, RestoreProblem::Occupied);
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign");
        let _ = std::fs::remove_dir_all(dir);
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
        assert_eq!(
            report.state(),
            OpState::Partial,
            "часть вернулась, часть нет"
        );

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
