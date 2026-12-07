//! Отправка в системную корзину: freedesktop Trash 1.0 на Unix и Windows Recycle Bin через Shell.
//!
//! На Unix используется свой перенос, а не `trash::delete`: в 5.4.0 отправка сперва заменяет по
//! имени заранее созданную заглушку, а при `EXDEV` копирует файл и только потом снимает исходник.
//! Обе ветки разрывают связь между «что проверили» и «что изменили»: проверенный файл может уехать,
//! а скопированный — остаться без метаданных. Здесь перенос один: `renameat` между двумя
//! закреплёнными каталогами, без копирования вовсе. Windows использует native Shell backend crate
//! `trash`; перед вызовом сверяется сохранённый снимок, но Shell принимает путь, а не дескриптор.
//!
//! Что делается в том же порядке, как у GIO, Dolphin и Windows-оболочки:
//!
//! 1. Том файла сравнивается с томом домашней корзины (`$XDG_DATA_HOME/Trash` или
//!    `$HOME/.local/share/Trash`). Совпал — корзина домашняя.
//! 2. Иначе ищется корень тома (подъём по родителям, пока `st_dev` тот же) и берётся
//!    `$topdir/.Trash/$uid` (если администратор сделал `.Trash` каталогом с sticky-битом) либо
//!    `$topdir/.Trash-$uid`. Оба варианта — из спецификации, а не из головы.
//! 3. Каталог корзины проверяется: не ссылка, каталог, наш по владельцу и приватный (`0700`).
//!    Не прошёл — корзины нет; существующие права не исправляются автоматически.
//! 4. Для записи сначала создаётся `info/<имя>.trashinfo` эксклюзивно (это и резервирует имя),
//!    потом одним `renameat` файл уезжает в `files/<имя>`. Неудача переноса убирает `.trashinfo`
//!    за собой; если уборка не удалась, остаток и исходная ошибка называются явно.
//! 5. `EXDEV` — отказ, а не копия. Копия теряет идентичность, права и время, и её пришлось бы
//!    снимать отдельным проходом, который тоже может не дойти.
//!
//! Корзины нет — это не «удалить безвозвратно»: возвращается `trash-unavailable` с причиной и
//! томом, а операция требует явного подтверждения (`FS-SAFETY.md` §7).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::error::FsError;
use crate::ops::{self, Confirmed, Control, OpReport, Snapshot};

/// `.trashinfo` обычно несколько килобайт; 64 KiB покрывают тройное URL-кодирование максимального
/// практического пути и запас заголовков, но не позволяют раздуть запись до произвольного размера.
#[cfg(unix)]
const TRASHINFO_READ_LIMIT: u64 = 64 * 1024;

/// Где лежит корзина домашнего тома. Тесты и оболочка передают свой корень явно: подменять
/// переменные окружения в тестах нельзя — они общие на весь процесс.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roots {
    pub home: PathBuf,
}

impl Roots {
    /// Домашняя корзина из окружения: `$XDG_DATA_HOME/Trash`, иначе `$HOME/.local/share/Trash`.
    pub fn from_env() -> Result<Self, FsError> {
        Self::from_lookup(|name| std::env::var_os(name))
    }

    /// Правило отбора — отдельно от чтения окружения, чтобы его можно было проверить тестом.
    pub fn from_lookup(env: impl Fn(&str) -> Option<OsString>) -> Result<Self, FsError> {
        // `TN_TRASH_DIR` — только для тестов и протокола (как `TN_CONFIG_DIR` в настройках):
        // прогон не имеет права выбрасывать файлы в настоящую корзину человека.
        if let Some(dir) = env("TN_TRASH_DIR") {
            let dir = PathBuf::from(dir);
            if dir.is_absolute() {
                return Ok(Self { home: dir });
            }
        }
        if let Some(dir) = env("XDG_DATA_HOME") {
            let dir = PathBuf::from(dir);
            // Относительный `XDG_DATA_HOME` спецификация велит игнорировать: иначе корзина
            // оказалась бы относительно текущего каталога.
            if dir.is_absolute() {
                return Ok(Self {
                    home: dir.join("Trash"),
                });
            }
        }
        for name in ["HOME", "USERPROFILE"] {
            if let Some(home) = env(name) {
                let home = PathBuf::from(home);
                if home.is_absolute() {
                    return Ok(Self {
                        home: home.join(".local").join("share").join("Trash"),
                    });
                }
            }
        }
        Err(FsError::TrashUnavailable {
            message: "не найден домашний каталог: домашняя корзина неизвестна".to_string(),
        })
    }

    pub fn at(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }
}

/// Проверить, куда уйдёт каждый путь, ничего не создавая и не перенося. Оболочка спрашивает
/// заранее: если корзины нет, вопрос должен быть про безвозвратное удаление, а не про корзину.
pub fn availability(paths: &[PathBuf]) -> Result<(), FsError> {
    availability_in(&Roots::from_env()?, paths)
}

pub fn availability_in(roots: &Roots, paths: &[PathBuf]) -> Result<(), FsError> {
    #[cfg(unix)]
    {
        for path in paths {
            location(roots, path, false)?;
        }
    }
    #[cfg(windows)]
    {
        // Windows chooses the actual Recycle Bin through the Shell for each volume; there is
        // no stable per-user directory to probe here. Confirm that each source is addressable.
        // Shell failures during `put_exact` are reported as `trash-unavailable`; there is no
        // fallback to permanent deletion.
        let _ = roots;
        for path in paths {
            ops::snapshot(path)?;
            if path.file_name().is_none() {
                return Err(FsError::TrashUnavailable {
                    message: format!("нельзя отправить корень тома в корзину: {}", path.display()),
                });
            }
        }
    }
    Ok(())
}

/// Отправить в корзину по путям (снимок снимается сейчас).
pub fn put(paths: &[PathBuf], control: &dyn Control) -> Result<OpReport, FsError> {
    put_in(&Roots::from_env()?, paths, control)
}

pub fn put_in(
    roots: &Roots,
    paths: &[PathBuf],
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    let mut report = OpReport::default();
    for path in paths {
        if control.is_cancelled() {
            report.canceled = true;
            return Ok(report);
        }
        let shot = ops::snapshot(path)?;
        match move_one(roots, path, &shot, None, control) {
            Ok(destination) => {
                count(&mut report, &shot);
                #[cfg(windows)]
                note_windows_bin(&mut report);
                if let Some(destination) = destination {
                    report.moved.push((path.clone(), destination));
                }
                control.add_file();
                if !shot.is_dir {
                    control.add_bytes(shot.size);
                }
            }
            Err(failure) => return finish(report, path, failure),
        }
    }
    Ok(report)
}

/// Отправить в корзину ровно те элементы, которые человек подтвердил: снимок и дерево сверяются
/// Так же, как при окончательном удалении (`FS-SAFETY.md` §3).
pub fn put_exact(targets: &[Confirmed], control: &dyn Control) -> Result<OpReport, FsError> {
    put_exact_in(&Roots::from_env()?, targets, control)
}

pub fn put_exact_in(
    roots: &Roots,
    targets: &[Confirmed],
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    let mut report = OpReport::default();
    for given in targets {
        if control.is_cancelled() {
            report.canceled = true;
            return Ok(report);
        }
        match move_one(
            roots,
            &given.path,
            &given.shot,
            given.tree.as_deref(),
            control,
        ) {
            Ok(destination) => {
                count(&mut report, &given.shot);
                #[cfg(windows)]
                note_windows_bin(&mut report);
                if let Some(destination) = destination {
                    report.moved.push((given.path.clone(), destination));
                }
                control.add_file();
                // Байты дерева — из снимков подтверждения: у каталога размер свой
                // не несёт веса вложенного.
                let tree_bytes: u64 = given
                    .tree
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .filter(|shot| !shot.is_dir)
                    .map(|shot| shot.size)
                    .sum();
                control.add_bytes(
                    tree_bytes
                        + if given.shot.is_dir {
                            0
                        } else {
                            given.shot.size
                        },
                );
            }
            Err(failure) => return finish(report, &given.path, failure),
        }
    }
    Ok(report)
}

#[cfg(windows)]
fn note_windows_bin(report: &mut OpReport) {
    let note = "Windows Shell отправила элементы в системную Recycle Bin; внутренние имена назначает Проводник";
    if !report.notes.iter().any(|existing| existing == note) {
        report.notes.push(note.to_string());
    }
}

fn count(report: &mut OpReport, shot: &Snapshot) {
    if shot.is_dir {
        report.dirs += 1;
    } else {
        report.files += 1;
        report.bytes += shot.size;
    }
}

struct Failure {
    error: FsError,
    changed: bool,
    notes: Vec<String>,
}

impl From<FsError> for Failure {
    fn from(error: FsError) -> Self {
        Self {
            error,
            changed: false,
            notes: Vec::new(),
        }
    }
}

#[cfg(unix)]
fn cleanup_reserved_info(
    info_fd: &std::fs::File,
    info_name: &std::ffi::OsStr,
    info_path: &Path,
) -> Result<(), FsError> {
    cleanup_reserved_info_with(info_path, || {
        rustix::fs::unlinkat(info_fd, info_name, rustix::fs::AtFlags::empty())
    })
}

#[cfg(unix)]
fn cleanup_reserved_info_with(
    info_path: &Path,
    unlink: impl FnOnce() -> Result<(), rustix::io::Errno>,
) -> Result<(), FsError> {
    match unlink() {
        Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(error) => Err(FsError::from_io(
            &std::io::Error::from_raw_os_error(error.raw_os_error()),
            info_path,
        )),
    }
}

#[cfg(unix)]
fn include_cleanup_failure(primary: FsError, info_path: &Path, cleanup: FsError) -> FsError {
    FsError::WithTemporary {
        cause: Box::new(FsError::Io {
            path: Some(info_path.to_path_buf()),
            message: format!(
                "операция не выполнена: {primary}; не удалось удалить резервную запись .trashinfo: {cleanup}"
            ),
        }),
        temporary: info_path.to_path_buf(),
    }
}

fn finish(mut report: OpReport, path: &Path, failure: Failure) -> Result<OpReport, FsError> {
    if failure.changed {
        report.possibly_changed.push(path.to_path_buf());
    }
    for note in failure.notes {
        if !report.notes.iter().any(|one| one == &note) {
            report.notes.push(note);
        }
    }
    if matches!(failure.error, FsError::Canceled) {
        report.canceled = true;
    }
    // Ничего не сделано и ничего не могло измениться: отдаём ошибку, а не пустой отчёт.
    // Оговорка «файл остался на месте» — не результат операции, а часть объяснения.
    if report.items() == 0 && report.moved.is_empty() && report.possibly_changed.is_empty() {
        return Err(failure.error);
    }
    report.error = Some(failure.error);
    Ok(report)
}

// поиск корзины

/// Куда именно уедет файл: каталог `Trash` (в нём `files/` и `info/`) и, для корзины тома,
/// сам корень тома — по нему считается относительный `Path=` в `.trashinfo`.
///
/// Unix-каталог корзины и корень тома для относительного `Path=`. Windows использует Shell,
/// поэтому эта структура вне Unix не нужна.
#[cfg_attr(not(unix), allow(dead_code))]
struct Location {
    dir: PathBuf,
    topdir: Option<PathBuf>,
}

#[cfg_attr(not(unix), allow(dead_code))]
fn location(roots: &Roots, source: &Path, create: bool) -> Result<Location, FsError> {
    #[cfg(unix)]
    {
        if source.parent().is_none() {
            return Err(no_trash(
                "корень файловой системы в корзину не отправляется",
            ));
        }
        let shot = ops::snapshot(source).map_err(|error| error)?;
        let parent = source
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let parent_dev = device(parent)?;
        // Точка монтирования: содержимое живёт на другом томе, чем её родитель. Такой каталог
        // в корзину не отправляем — ни домашнюю (чужой том), ни свою (перенос не пройдёт).
        if shot.is_dir && !shot.is_symlink && device(source)? != parent_dev {
            return Err(no_trash("это точка монтирования: у неё свой том"));
        }
        if is_inside_trash(source) {
            return Err(no_trash("путь уже внутри корзины"));
        }
        let home_dev = match device_of_path(&roots.home) {
            Some(dev) => dev,
            None => device_of_parent(&roots.home)?,
        };
        if home_dev == parent_dev {
            if create {
                ensure_dir(&roots.home)?;
            } else {
                check_creatable(&roots.home)?;
            }
            return Ok(Location {
                dir: roots.home.clone(),
                topdir: None,
            });
        }
        // Другой том: корзина на его корне, как велит спецификация.
        let topdir = topdir_for(parent, parent_dev)?;
        let shared = topdir.join(".Trash");
        let candidate = match shared_dir(&shared) {
            Some(()) => shared.join(uid().to_string()),
            None => topdir.join(format!(".Trash-{}", uid())),
        };
        if create {
            ensure_dir(&candidate)?;
        } else if check_creatable(&candidate).is_err() {
            return Err(no_trash(&format!(
                "на томе {} нет корзины, а создать её нельзя",
                topdir.display()
            )));
        }
        Ok(Location {
            dir: candidate,
            topdir: Some(topdir),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (roots, source, create);
        Err(FsError::TrashUnavailable {
            message: "корзина пока реализована только на Unix: на Windows нужен Recycle Bin"
                .to_string(),
        })
    }
}

#[cfg(unix)]
fn no_trash(message: &str) -> FsError {
    FsError::TrashUnavailable {
        message: message.to_string(),
    }
}

#[cfg(unix)]
fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

#[cfg(unix)]
fn device(path: &Path) -> Result<u64, FsError> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .map(|meta| meta.dev())
        .map_err(|error| FsError::from_io(&error, path))
}

#[cfg(unix)]
fn device_of_path(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|meta| meta.dev())
}

/// Тома может ещё не быть (корзину создаём мы), но родитель есть — по нему и судим.
#[cfg(unix)]
fn device_of_parent(path: &Path) -> Result<u64, FsError> {
    match path.ancestors().find_map(|one| device_of_path(one)) {
        Some(dev) => Ok(dev),
        None => Err(no_trash("не удалось определить том домашней корзины")),
    }
}

/// Корень тома: поднимаемся, пока `st_dev` совпадает с исходным (так же ищет GIO).
#[cfg(unix)]
fn topdir_for(start: &Path, dev: u64) -> Result<PathBuf, FsError> {
    let mut current = start.to_path_buf();
    loop {
        let Some(parent) = current.parent() else {
            break;
        };
        if parent.as_os_str().is_empty() {
            break;
        }
        match device_of_path(parent) {
            Some(parent_dev) if parent_dev == dev => current = parent.to_path_buf(),
            _ => break,
        }
    }
    Ok(current)
}

/// Общий `.Trash` годится, только если это настоящий каталог со sticky-битом и не ссылка.
#[cfg(unix)]
fn shared_dir(path: &Path) -> Option<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    if meta.permissions().mode() & 0o1000 == 0 {
        return None;
    }
    Some(())
}

/// Каталог корзины: настоящий каталог, без ссылки, свой по владельцу и с приватным режимом `0700`.
#[cfg(unix)]
fn verify_dir(dir: &Path) -> Result<(), FsError> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(dir).map_err(|error| FsError::from_io(&error, dir))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(no_trash(&format!("{} — не каталог корзины", dir.display())));
    }
    if meta.uid() != uid() {
        return Err(no_trash(&format!(
            "{} принадлежит не нам (uid {}): в такую корзину не отправляем",
            dir.display(),
            meta.uid()
        )));
    }
    let mode = meta.mode() & 0o777;
    if mode != 0o700 {
        return Err(no_trash(&format!(
            "{} имеет режим {:04o}, требуется приватный 0700; права не менялись",
            dir.display(),
            mode
        )));
    }
    Ok(())
}

/// Годится ли место под корзину, если её ещё нет: существующий каталог проверяется как есть,
/// а недостающий — по ближайшему существующему предку, которому нужен доступ на запись.
/// Ничего не создаётся: вопрос «есть ли корзина» задают до удаления.
#[cfg(unix)]
fn check_creatable(dir: &Path) -> Result<(), FsError> {
    if std::fs::symlink_metadata(dir).is_ok() {
        return verify_dir(dir);
    }
    let ancestor = dir
        .ancestors()
        .skip(1)
        .find(|one| std::fs::symlink_metadata(one).is_ok())
        .ok_or_else(|| no_trash("у корзины нет существующего родителя"))?;
    let writable = rustix::fs::access(
        ancestor,
        rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK,
    )
    .is_ok();
    if !writable {
        return Err(no_trash(&format!(
            "{} нельзя создать: нет доступа на запись к {}",
            dir.display(),
            ancestor.display()
        )));
    }
    Ok(())
}

/// Создать каталог корзины, если его нет. Новый — с правами `0700`, как требует спецификация.
#[cfg(unix)]
fn ensure_dir(dir: &Path) -> Result<(), FsError> {
    use std::os::unix::fs::DirBuilderExt;
    match verify_dir(dir) {
        Ok(()) => return Ok(()),
        Err(error) => {
            if !matches!(error, FsError::Io { .. } | FsError::NotFound { .. }) {
                return Err(error);
            }
        }
    }
    let parent = dir
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;
    // Set private permissions atomically at creation. Never chmod a path by name:
    // an attacker could replace it between create_dir_all and set_permissions.
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o700);
    match builder.create(dir) {
        Ok(()) => verify_dir(dir),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => verify_dir(dir),
        Err(error) => Err(FsError::from_io(&error, dir)),
    }
}

/// Путь не должен лежать внутри корзины: перенос «корзины в корзину» смысла не имеет.
#[cfg(unix)]
fn is_inside_trash(path: &Path) -> bool {
    let mut previous = OsString::new();
    let mut before_previous = OsString::new();
    for part in path.components() {
        let name = part.as_os_str();
        let text = name.to_string_lossy();
        if text == "Trash"
            && previous.to_string_lossy() == "share"
            && before_previous.to_string_lossy() == ".local"
        {
            return true;
        }
        if let Some(rest) = text.strip_prefix(".Trash-") {
            if rest.chars().all(|ch| ch.is_ascii_digit()) && !rest.is_empty() {
                return true;
            }
        }
        if text == ".Trash" {
            return true;
        }
        before_previous = std::mem::replace(&mut previous, name.to_os_string());
    }
    false
}

// сам перенос

fn move_one(
    roots: &Roots,
    path: &Path,
    shot: &Snapshot,
    tree: Option<&[Snapshot]>,
    control: &dyn Control,
) -> Result<Option<PathBuf>, Failure> {
    #[cfg(unix)]
    {
        move_one_unix(roots, path, shot, tree, control).map(Some)
    }
    #[cfg(windows)]
    {
        let _ = roots;
        move_one_windows(path, shot, tree, control).map(|()| None)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (roots, path, shot, tree, control);
        Err(Failure::from(FsError::TrashUnavailable {
            message: "корзина не реализована на этой платформе".to_string(),
        }))
    }
}

#[cfg(windows)]
fn move_one_windows(
    path: &Path,
    shot: &Snapshot,
    tree: Option<&[Snapshot]>,
    control: &dyn Control,
) -> Result<(), Failure> {
    move_one_windows_with(path, shot, tree, control, |path| {
        trash::delete(path).map_err(|error| error.to_string())
    })
}

#[cfg(windows)]
fn move_one_windows_with(
    path: &Path,
    shot: &Snapshot,
    tree: Option<&[Snapshot]>,
    control: &dyn Control,
    send_to_recycle_bin: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), Failure> {
    if control.is_cancelled() {
        return Err(Failure::from(FsError::Canceled));
    }
    if !shot.still_same() {
        return Err(Failure::from(FsError::ElementChanged {
            path: path.to_path_buf(),
        }));
    }
    if let Some(expected) = tree
        && ops::tree_of(path).map_err(Failure::from)? != expected
    {
        return Err(Failure::from(FsError::ElementChanged {
            path: path.to_path_buf(),
        }));
    }
    if path.file_name().is_none() {
        return Err(Failure::from(FsError::TrashUnavailable {
            message: format!("нельзя отправить корень тома в корзину: {}", path.display()),
        }));
    }
    send_to_recycle_bin(path).map_err(|error| Failure {
        error: FsError::TrashUnavailable {
            message: format!(
                "Windows Shell не подтвердила отправку {} в Recycle Bin: {error}; результат может быть неизвестен, безвозвратного fallback нет",
                path.display()
            ),
        },
        changed: true,
        notes: vec![format!(
            "проверьте состояние {} и Recycle Bin: Shell сообщила об ошибке при попытке отправки",
            path.display()
        )],
    })?;
    Ok(())
}

#[cfg(unix)]
fn move_one_unix(
    roots: &Roots,
    path: &Path,
    shot: &Snapshot,
    tree: Option<&[Snapshot]>,
    control: &dyn Control,
) -> Result<PathBuf, Failure> {
    use rustix::fs::{AtFlags, Mode, OFlags};
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;

    let name = path.file_name().ok_or_else(|| {
        Failure::from(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "у пути нет имени: переносить нечего".to_string(),
        })
    })?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let io_error =
        |error: rustix::io::Errno| std::io::Error::from_raw_os_error(error.raw_os_error());

    // Родитель закрепляем: имя переносится относительно него, а не относительно пути.
    let parent_fd = std::fs::File::from(
        rustix::fs::open(
            parent,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| Failure::from(FsError::from_io(&io_error(error), parent)))?,
    );
    let parent_id = ops::snapshot(parent).map_err(Failure::from)?.id;
    let parent_matches = || {
        std::fs::metadata(parent).ok().is_some_and(|current| {
            current.is_dir() && ops::snapshot_from_metadata(parent, &current).id == parent_id
        })
    };
    if !parent_matches() {
        return Err(Failure::from(FsError::ElementChanged {
            path: parent.to_path_buf(),
        }));
    }
    if let Some(tree) = tree {
        let now = ops::tree_of(path).map_err(Failure::from)?;
        if now != tree {
            return Err(Failure::from(FsError::ElementChanged {
                path: path.to_path_buf(),
            }));
        }
    }
    if !shot.same_element(&ops::snapshot(path).map_err(Failure::from)?) || !shot.still_same() {
        return Err(Failure::from(FsError::ElementChanged {
            path: path.to_path_buf(),
        }));
    }

    // Корзину создаём только после всех проверок: неудачная попытка не должна оставлять
    // после себя пустые `files/` и `info/` там, где человек ничего не удалял.
    // Не создать корзину — это «корзины нет», а не ошибка ввода-вывода: вызывающему важно
    // различие между «не вышло перенести» и «здесь корзины не бывает».
    let unavailable = |error: FsError| match error {
        FsError::TrashUnavailable { .. } => error,
        other => FsError::TrashUnavailable {
            message: format!("корзину не создать: {other}"),
        },
    };
    let location =
        location(roots, path, true).map_err(|error| Failure::from(unavailable(error)))?;
    let files = location.dir.join("files");
    let info = location.dir.join("info");
    ensure_dir(&files).map_err(|error| Failure::from(unavailable(error)))?;
    ensure_dir(&info).map_err(|error| Failure::from(unavailable(error)))?;

    let files_fd = std::fs::File::from(
        rustix::fs::open(
            &files,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| Failure::from(FsError::from_io(&io_error(error), &files)))?,
    );
    let info_fd = std::fs::File::from(
        rustix::fs::open(
            &info,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| Failure::from(FsError::from_io(&io_error(error), &info)))?,
    );

    let stored = match location.topdir.as_deref() {
        Some(topdir) => path.strip_prefix(topdir).unwrap_or(path).to_path_buf(),
        None => path.to_path_buf(),
    };
    let contents = info_contents(&stored);

    let mut last: Option<Failure> = None;
    for attempt in 1..=64u32 {
        if control.is_cancelled() {
            return Err(Failure::from(FsError::Canceled));
        }
        let candidate = if attempt == 1 {
            name.to_os_string()
        } else {
            let mut name = name.to_os_string();
            name.push(format!(".{attempt}"));
            name
        };
        let mut info_name = candidate.clone();
        info_name.push(".trashinfo");
        if info_name.as_bytes().len() > 255 {
            return Err(Failure::from(FsError::Io {
                path: Some(path.to_path_buf()),
                message: "имя с расширением .trashinfo не помещается в предел файловой системы"
                    .to_string(),
            }));
        }
        // Имя резервируется эксклюзивным созданием `.trashinfo`: пока запись не создана,
        // никто другой не займёт это имя в корзине.
        let created = rustix::fs::openat(
            &info_fd,
            info_name.as_os_str(),
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        );
        let descriptor = match created {
            Ok(fd) => fd,
            Err(rustix::io::Errno::EXIST) => continue,
            Err(error) => return Err(Failure::from(FsError::from_io(&io_error(error), &info))),
        };
        let mut file = std::fs::File::from(descriptor);
        let written = file
            .write_all(contents.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = written {
            let primary = FsError::from_io(&error, &info);
            let error = match cleanup_reserved_info(&info_fd, info_name.as_os_str(), &info) {
                Ok(()) => primary,
                Err(cleanup) => include_cleanup_failure(primary, &info, cleanup),
            };
            return Err(Failure::from(error));
        }
        match rustix::fs::renameat_with(
            &parent_fd,
            name,
            &files_fd,
            candidate.as_os_str(),
            rustix::fs::RenameFlags::NOREPLACE,
        ) {
            Ok(()) => {
                // Перенос сделан: имя в `files/` и запись в `info/` должны быть на месте.
                let stored_ok =
                    rustix::fs::statat(&files_fd, candidate.as_os_str(), AtFlags::SYMLINK_NOFOLLOW)
                        .is_ok();
                let info_ok =
                    rustix::fs::statat(&info_fd, info_name.as_os_str(), AtFlags::empty()).is_ok();
                if !stored_ok || !info_ok {
                    return Err(Failure {
                        error: FsError::Io {
                            path: Some(path.to_path_buf()),
                            message: format!(
                                "файл уехал в {}, но корзина неполна: проверьте files/ и info/ вручную",
                                location.dir.display()
                            ),
                        },
                        changed: true,
                        notes: vec![format!("в корзине: {}", location.dir.display())],
                    });
                }
                if !parent_matches() {
                    return Err(Failure {
                        error: FsError::Io {
                            path: Some(path.to_path_buf()),
                            message: "перенос сделан, но родительский каталог сменился; проверьте оба места".to_string(),
                        },
                        changed: true,
                        notes: Vec::new(),
                    });
                }
                return Ok(location.dir.join("files").join(&candidate));
            }
            Err(rustix::io::Errno::EXIST) => {
                // Имя заняли между проверкой и переносом: отзываем запись и пробуем следующее.
                if let Err(cleanup) = cleanup_reserved_info(&info_fd, info_name.as_os_str(), &info)
                {
                    let primary = FsError::AlreadyExists {
                        path: location.dir.join("files").join(&candidate),
                    };
                    return Err(Failure::from(include_cleanup_failure(
                        primary, &info, cleanup,
                    )));
                }
                continue;
            }
            Err(error) => {
                let primary = FsError::from_io(&io_error(error), path);
                let error = match cleanup_reserved_info(&info_fd, info_name.as_os_str(), &info) {
                    Ok(()) => primary,
                    Err(cleanup) => include_cleanup_failure(primary, &info, cleanup),
                };
                last = Some(Failure {
                    error,
                    changed: false,
                    notes: vec![format!(
                        "перенос в {} не выполнен; файл остался на месте",
                        location.dir.display()
                    )],
                });
                break;
            }
        }
    }
    Err(last.unwrap_or_else(|| {
        Failure::from(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "в корзине не нашлось свободного имени: 64 попытки".to_string(),
        })
    }))
}

/// Содержимое `.trashinfo`: путь в форме URI и время удаления.
///
/// Время пишется в UTC без зоны: поле нужно для показа, а возврат идёт по `Path`. Часовой пояс
/// без внешней библиотеки не узнать, а придумывать сдвиг хуже, чем назвать его в документации.
#[cfg(unix)]
fn info_contents(path: &Path) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|one| one.as_secs())
        .unwrap_or(0);
    format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode_path(path),
        deletion_date(now)
    )
}

#[cfg(unix)]
fn encode_path(path: &Path) -> String {
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str());
    let mut text = String::with_capacity(bytes.len());
    for byte in bytes {
        // Разделитель каталогов спецификация оставляет как есть: `Path=/home/user/файл`.
        // Закодировать его в `%2F` значило бы записать путь, который прочитают иначе.
        if *byte == b'/'
            || byte.is_ascii_alphanumeric()
            || matches!(*byte, b'-' | b'_' | b'.' | b'~')
        {
            text.push(char::from(*byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

/// `YYYY-MM-DDThh:mm:ss` по числу секунд от эпохи (UTC).
#[cfg(unix)]
fn deletion_date(seconds: u64) -> String {
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

/// Дни от 1970-01-01 в календарную дату (алгоритм Говарда Хиннанта).
#[cfg(unix)]
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if m <= 2 { y + 1 } else { y },
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

// возврат

/// Вернуть запись корзины на место.
///
/// Тот же перенос, что и при отправке, только в обратную сторону: между двумя закреплёнными
/// каталогами и с отказом при занятом имени. Замена назначения не делается никогда — на месте
/// может быть чужая версия файла, а «вернуть» не значит «затереть».
///
/// До переноса проверяется: запись `.trashinfo` — настоящий файл, её `Path=` называет именно этот
/// путь (иначе вернули бы не туда), файл в `files/` есть, каталог назначения существует.
#[cfg(unix)]
pub(crate) fn restore_one(
    info: &Path,
    target: &Path,
) -> Result<(), crate::trashcan::RestoreProblem> {
    use crate::trashcan::RestoreProblem;
    use rustix::fs::{AtFlags, Mode, OFlags};

    let refuse = |detail: String| RestoreProblem::Refused(detail);
    let info_name = info
        .file_name()
        .ok_or_else(|| refuse("у записи корзины нет имени".to_string()))?;
    let info_dir = info
        .parent()
        .ok_or_else(|| refuse("запись корзины лежит не в каталоге".to_string()))?;
    if info_dir.file_name().and_then(|name| name.to_str()) != Some("info") {
        return Err(refuse("запись корзины лежит не в info/".to_string()));
    }
    let root = info_dir
        .parent()
        .ok_or_else(|| refuse("у каталога info нет корня корзины".to_string()))?;
    let files = root.join("files");
    verify_dir(root).map_err(|error| refuse(error.to_string()))?;
    verify_dir(info_dir).map_err(|error| refuse(error.to_string()))?;
    verify_dir(&files).map_err(|error| refuse(error.to_string()))?;

    // Запись читается без следования ссылкам и с жёстким пределом; усечённый документ не парсим.
    let text = crate::ops::read_regular_text_bounded(info, TRASHINFO_READ_LIMIT)
        .map_err(|error| refuse(format!("запись корзины не читается: {error}")))?;
    let recorded =
        record_path(&text).ok_or_else(|| refuse("в записи корзины нет пути".to_string()))?;
    let expected = if recorded.is_absolute() {
        recorded
    } else {
        // В корзине тома путь записан относительно корня тома — так велит спецификация.
        match root.parent() {
            Some(topdir) => topdir.join(&recorded),
            None => recorded,
        }
    };
    if expected != target {
        return Err(refuse(format!(
            "запись корзины называет {}, а не {}",
            expected.display(),
            target.display()
        )));
    }

    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| refuse("у пути назначения нет каталога".to_string()))?;
    let name = target
        .file_name()
        .ok_or_else(|| refuse("у пути назначения нет имени".to_string()))?;
    match std::fs::symlink_metadata(parent) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Ok(_) => return Err(refuse(format!("{} — не каталог", parent.display()))),
        Err(error) => {
            return Err(refuse(format!(
                "каталога назначения {} нет: {error}",
                parent.display()
            )));
        }
    }
    // Занятое имя — отказ, а не «попробуем заменить»: там может быть чужая версия.
    if std::fs::symlink_metadata(target).is_ok() {
        return Err(RestoreProblem::Occupied);
    }

    let shown = info_name.to_string_lossy().into_owned();
    let stored = match shown.strip_suffix(".trashinfo") {
        Some(prefix) => std::ffi::OsString::from(prefix),
        None => {
            return Err(refuse(
                "имя записи не заканчивается на .trashinfo".to_string(),
            ));
        }
    };
    let io_error =
        |error: rustix::io::Errno| std::io::Error::from_raw_os_error(error.raw_os_error());
    let open_dir = |path: &Path| -> Result<std::fs::File, RestoreProblem> {
        rustix::fs::open(
            path,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(std::fs::File::from)
        .map_err(|error| refuse(format!("{}: {error}", path.display())))
    };
    let files_fd = open_dir(&files)?;
    let info_fd = open_dir(info_dir)?;
    let parent_fd = open_dir(parent)?;
    if rustix::fs::statat(&files_fd, stored.as_os_str(), AtFlags::SYMLINK_NOFOLLOW).is_err() {
        return Err(refuse(format!(
            "в {}/ записи {} нет: корзина неполна",
            files.display(),
            stored.to_string_lossy()
        )));
    }
    match rustix::fs::renameat_with(
        &files_fd,
        stored.as_os_str(),
        &parent_fd,
        name,
        rustix::fs::RenameFlags::NOREPLACE,
    ) {
        Ok(()) => {}
        Err(rustix::io::Errno::EXIST) => return Err(RestoreProblem::Occupied),
        Err(error) => {
            return Err(refuse(format!(
                "перенос из корзины не выполнен ({})",
                io_error(error)
            )));
        }
    }
    // Запись убирается последней: пока она есть, возврат виден в списке как незавершённый.
    match rustix::fs::unlinkat(&info_fd, info_name, AtFlags::empty()) {
        Ok(()) => Ok(()),
        // Файл уже вернулся; сказать «не вернулось» было бы неправдой, поэтому причина названа.
        Err(error) => Err(refuse(format!(
            "файл возвращён на место, но запись корзины убрать не удалось ({}): в списке останется лишняя строка",
            io_error(error)
        ))),
    }
}

/// Путь из `.trashinfo`: строка `Path=` с процентным кодированием (`/` сохраняется).
#[cfg(unix)]
fn record_path(text: &str) -> Option<PathBuf> {
    let value = text.lines().find_map(|line| line.strip_prefix("Path="))?;
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        if first == b'%' && tail.len() >= 2 {
            let hex = std::str::from_utf8(&tail[..2]).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(first);
            rest = tail;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

/// Путь корзины домашнего тома (для протокола и отчёта). `None` — домашней корзины не найти.
pub fn home_dir() -> Option<PathBuf> {
    Roots::from_env().ok().map(|roots| roots.home)
}

#[cfg(all(test, unix))]
mod restore_tests {
    //! Возврат на самодельной корзине тома: настоящая корзина не трогается, `XDG_*` не нужны.
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Trash {
        top: PathBuf,
        root: PathBuf,
    }

    impl Trash {
        fn new(name: &str) -> Self {
            let top =
                std::env::temp_dir().join(format!("tn-restore-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&top);
            let root = top.join(".Trash-1000");
            let files = root.join("files");
            let info = root.join("info");
            std::fs::create_dir_all(&files).expect("files");
            std::fs::create_dir_all(&info).expect("info");
            for dir in [&root, &files, &info] {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                    .expect("private fixture");
            }
            Self { top, root }
        }

        /// Кладёт файл в `files/` и запись с указанным `Path=` — как это сделала бы отправка.
        fn stage(&self, name: &str, record: &str) -> PathBuf {
            std::fs::write(self.root.join("files").join(name), "вернуть меня").expect("файл");
            std::fs::write(
                self.root.join("info").join(format!("{name}.trashinfo")),
                format!("[Trash Info]\nPath={record}\nDeletionDate=2026-12-02T10:00:00\n"),
            )
            .expect("запись");
            self.root.join("info").join(format!("{name}.trashinfo"))
        }

        fn stored(&self, name: &str) -> PathBuf {
            self.root.join("files").join(name)
        }
    }

    impl Drop for Trash {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.top);
        }
    }

    #[test]
    fn trashinfo_read_accepts_exact_limit_and_refuses_limit_plus_one_without_restoring() {
        let trash = Trash::new("trashinfo-limit");
        let target = trash.top.join("report.txt");
        let info = trash.stage("report.txt", "report.txt");
        let prefix = "[Trash Info]\nPath=report.txt\nDeletionDate=2026-12-02T10:00:00\n";
        let padding = "#".repeat(TRASHINFO_READ_LIMIT as usize - prefix.len());
        std::fs::write(&info, format!("{prefix}{padding}")).expect("ровно лимит");
        restore_one(&info, &target).expect("ровно лимит принимается");
        assert!(target.exists(), "файл вернулся");

        let second_target = trash.top.join("another.txt");
        let second_info = trash.stage("another.txt", "another.txt");
        let prefix = "[Trash Info]\nPath=another.txt\nDeletionDate=2026-12-02T10:00:00\n";
        let padding = "#".repeat(TRASHINFO_READ_LIMIT as usize + 1 - prefix.len());
        std::fs::write(&second_info, format!("{prefix}{padding}")).expect("предел плюс один");
        match restore_one(&second_info, &second_target) {
            Err(crate::trashcan::RestoreProblem::Refused(detail)) => {
                assert!(detail.contains("предел чтения"), "{detail}");
            }
            other => panic!("сверх лимита ожидался отказ, получено {other:?}"),
        }
        assert!(
            trash.stored("another.txt").exists(),
            "файл остался в корзине"
        );
        assert!(!second_target.exists(), "не было частичного восстановления");
    }

    #[test]
    fn home_trash_path_is_recognized_without_matching_lookalikes() {
        assert!(is_inside_trash(Path::new(
            "/home/alice/.local/share/Trash/files/note.txt"
        )));
        assert!(!is_inside_trash(Path::new(
            "/home/alice/.local/share/Trash-copy/files/note.txt"
        )));
        assert!(!is_inside_trash(Path::new(
            "/home/alice/share/Trash/note.txt"
        )));
        assert!(is_inside_trash(Path::new(
            "/volume/.Trash-1000/files/note.txt"
        )));
    }

    /// Что записано в `Path=`, то и прочитано: кодирование и разбор — одна пара.
    #[test]
    fn the_recorded_path_survives_encoding() {
        for path in [
            "/home/user/отчёт 2026.txt",
            "/tmp/a%b/100%/файл",
            "/mnt/том/папка/файл.tar.gz",
        ] {
            let original = Path::new(path);
            let encoded = encode_path(original);
            assert!(
                encoded.starts_with('/'),
                "разделители каталогов на месте: {encoded}"
            );
            assert!(!encoded.contains("%2F"), "слэш не закодирован: {encoded}");
            let record =
                format!("[Trash Info]\nPath={encoded}\nDeletionDate=2026-12-02T10:00:00\n");
            assert_eq!(
                record_path(&record),
                Some(original.to_path_buf()),
                "{encoded}"
            );
        }
    }

    #[test]
    fn relative_record_returns_the_file_to_the_volume_root() {
        let trash = Trash::new("relative");
        // В корзине тома путь записан относительно корня тома — так велит спецификация.
        let target = trash.top.join("fake dir").join("weird.txt");
        std::fs::create_dir_all(target.parent().expect("каталог")).expect("каталог");
        let info = trash.stage("weird.txt", "fake%20dir/weird.txt");

        restore_one(&info, &target).expect("возврат");

        assert_eq!(
            std::fs::read_to_string(&target).expect("на месте"),
            "вернуть меня"
        );
        assert!(!trash.stored("weird.txt").exists(), "из files/ убрано");
        assert!(!info.exists(), "запись убрана последней");
    }

    #[test]
    fn record_naming_another_path_is_refused_and_nothing_moves() {
        let trash = Trash::new("forged");
        let target = trash.top.join("wanted.txt");
        let info = trash.stage("wanted.txt", "other.txt");

        match restore_one(&info, &target) {
            Err(crate::trashcan::RestoreProblem::Refused(detail)) => {
                assert!(detail.contains("называет"), "причина названа: {detail}");
            }
            other => panic!("ожидался отказ, получено {other:?}"),
        }
        assert!(
            trash.stored("wanted.txt").exists(),
            "из корзины ничего не ушло"
        );
        assert!(!target.exists(), "и на место ничего не встало");
    }

    #[test]
    fn restore_refuses_a_non_private_info_directory_without_moving_the_item() {
        let trash = Trash::new("non-private-info");
        let target = trash.top.join("report.txt");
        let info = trash.stage("report.txt", "report.txt");
        let info_dir = info.parent().expect("info directory");
        std::fs::set_permissions(info_dir, std::fs::Permissions::from_mode(0o750))
            .expect("chmod fixture");

        match restore_one(&info, &target) {
            Err(crate::trashcan::RestoreProblem::Refused(detail)) => {
                assert!(detail.contains("требуется приватный 0700"), "{detail}");
            }
            other => panic!("ожидался отказ, получено {other:?}"),
        }
        assert!(
            trash.stored("report.txt").exists(),
            "файл остался в корзине"
        );
        assert!(!target.exists(), "назначение не изменено");
        assert!(info.exists(), "запись корзины осталась");
        assert_eq!(
            std::fs::metadata(info_dir)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o750,
            "чужой режим не исправлялся"
        );
    }

    #[test]
    fn occupied_target_is_not_replaced() {
        let trash = Trash::new("occupied");
        let target = trash.top.join("report.txt");
        std::fs::write(&target, "новая версия").expect("чужой файл");
        let info = trash.stage("report.txt", "report.txt");

        assert_eq!(
            restore_one(&info, &target),
            Err(crate::trashcan::RestoreProblem::Occupied)
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("цел"),
            "новая версия"
        );
        assert!(
            trash.stored("report.txt").exists(),
            "запись в корзине осталась"
        );
    }

    #[test]
    fn a_record_outside_info_is_refused() {
        let trash = Trash::new("outside");
        let stray = trash.stored("loose.txt");
        std::fs::write(&stray, "[Trash Info]\nPath=loose.txt\n").expect("файл");
        match restore_one(&stray, &trash.top.join("loose.txt")) {
            Err(crate::trashcan::RestoreProblem::Refused(detail)) => {
                assert!(detail.contains("info"), "причина названа: {detail}");
            }
            other => panic!("ожидался отказ, получено {other:?}"),
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::{Failure, move_one_windows_with};
    use crate::FsError;
    use crate::ops::{self, CancelToken};
    use std::path::PathBuf;

    fn fresh_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "tn-recycle-bin-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ))
    }

    #[test]
    fn confirmed_source_is_sent_to_the_windows_shell_and_shell_failure_is_not_a_delete_fallback() {
        let dir = fresh_dir();
        std::fs::create_dir(&dir).expect("temp dir");
        let file = dir.join("chosen.txt");
        std::fs::write(&file, b"chosen data").expect("fixture");
        let shot = ops::snapshot(&file).expect("snapshot");
        let control = CancelToken::new();
        let mut called = false;

        let sent = move_one_windows_with(&file, &shot, None, &control, |given| {
            called = true;
            assert_eq!(given, file);
            Ok(())
        });
        assert!(sent.is_ok(), "confirmed path should reach Shell");
        assert!(called, "Windows backend must receive the source");
        assert!(file.exists(), "mock backend does not alter fixture");

        let failed: Result<(), Failure> =
            move_one_windows_with(&file, &shot, None, &control, |_| {
                Err("Recycle Bin unavailable".to_string())
            });
        let failure = failed.expect_err("shell error is returned");
        assert!(matches!(failure.error, FsError::TrashUnavailable { .. }));
        assert!(
            failure.changed,
            "shell failure is conservatively reported as possibly changed"
        );
        assert!(file.exists(), "no permanent-delete fallback");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stale_selection_is_refused_before_calling_the_shell() {
        let dir = fresh_dir();
        std::fs::create_dir(&dir).expect("temp dir");
        let file = dir.join("chosen.txt");
        std::fs::write(&file, b"selected").expect("fixture");
        let shot = ops::snapshot(&file).expect("snapshot");
        std::fs::write(&file, b"replacement with different length").expect("replacement");
        let mut called = false;

        let failed = move_one_windows_with(&file, &shot, None, &CancelToken::new(), |_| {
            called = true;
            Ok(())
        });
        assert!(matches!(
            failed,
            Err(Failure {
                error: FsError::ElementChanged { .. },
                ..
            })
        ));
        assert!(!called, "stale source must not reach Shell");
        assert_eq!(
            std::fs::read(&file).expect("replacement remains"),
            b"replacement with different length"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(all(test, unix))]
mod cleanup_tests {
    use super::{cleanup_reserved_info_with, include_cleanup_failure};
    use crate::FsError;
    use std::path::Path;

    #[test]
    fn missing_reservation_is_already_cleaned() {
        let path = Path::new("/trash/info/item.trashinfo");
        assert!(cleanup_reserved_info_with(path, || Err(rustix::io::Errno::NOENT)).is_ok());
    }

    #[test]
    fn cleanup_failure_names_the_leftover_and_preserves_the_primary_error() {
        let path = Path::new("/trash/info/item.trashinfo");
        let cleanup = cleanup_reserved_info_with(path, || Err(rustix::io::Errno::ACCESS))
            .expect_err("ошибка уборки должна быть видна");
        let combined = include_cleanup_failure(
            FsError::Io {
                path: None,
                message: "ошибка записи исходного .trashinfo".to_string(),
            },
            path,
            cleanup,
        );
        let detail = combined.to_string();
        assert_eq!(combined.temporary_path(), Some(path));
        assert!(
            detail.contains("ошибка записи исходного .trashinfo"),
            "{detail}"
        );
        assert!(
            detail.contains("не удалось удалить резервную запись .trashinfo"),
            "{detail}"
        );
        assert!(detail.contains(path.to_str().unwrap()), "{detail}");
    }
}

#[cfg(all(test, unix))]
mod ensure_dir_tests {
    use super::ensure_dir;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;

    fn fresh_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "tn-trash-ensure-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ))
    }

    #[test]
    fn new_trash_directory_is_private_at_creation() {
        let dir = fresh_dir("new");
        ensure_dir(&dir).expect("private directory");
        let mode = std::fs::metadata(&dir).expect("metadata").mode() & 0o777;
        assert_eq!(mode, 0o700);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_private_existing_directory_is_accepted_unchanged() {
        let dir = fresh_dir("private-existing");
        std::fs::create_dir(&dir).expect("create");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .expect("chmod fixture");
        let before = std::fs::metadata(&dir).expect("metadata").ino();
        ensure_dir(&dir).expect("existing private directory");
        let metadata = std::fs::metadata(&dir).expect("metadata after ensure");
        assert_eq!(metadata.mode() & 0o777, 0o700);
        assert_eq!(metadata.ino(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_existing_non_private_directory_is_refused_without_chmod() {
        let dir = fresh_dir("non-private-existing");
        std::fs::create_dir(&dir).expect("create");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750))
            .expect("chmod fixture");
        let before = std::fs::metadata(&dir).expect("metadata").ino();
        let error = ensure_dir(&dir).expect_err("режим 0750 не приватный");
        assert!(error.to_string().contains("требуется приватный 0700"));
        let metadata = std::fs::metadata(&dir).expect("metadata after refusal");
        assert_eq!(
            metadata.mode() & 0o777,
            0o750,
            "режим не исправлялся автоматически"
        );
        assert_eq!(metadata.ino(), before);
        let _ = std::fs::remove_dir_all(dir);
    }
}
