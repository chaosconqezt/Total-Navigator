//! Диски и точки монтирования: список, подпись, корень пути.
//! «Диск» — то, куда можно перейти целиком: в Windows буквы `C:\`, на Unix точки монтирования
//! из `/proc/mounts` (плюс `/`). Список нужен и меню выбора (`Alt+F1`/`Alt+F2`), и переходам
//! «следующий/предыдущий»: правило «какой диск у этого пути» должно быть одно, а не два.

use std::path::{Path, PathBuf};

/// Все диски по порядку: `/` первым, дальше по возрастанию пути. Порядок важен: по нему идут
/// «следующий»/«предыдущий», и он не должен прыгать от запуска к запуску.
pub fn drives() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    #[cfg(unix)]
    {
        if let Ok(text) = std::fs::read_to_string("/proc/mounts") {
            for line in text.lines() {
                let mut fields = line.split_whitespace();
                let (Some(device), Some(mountpoint), Some(kind)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                if !is_user_drive(device, mountpoint, kind) {
                    continue;
                }
                // Ядро экранирует в `/proc/mounts` четыре знака: пробел, табуляцию,
                // перевод строки и обратный слэш. Флешка «My Disk» приходит как
                // `/media/My\040Disk` — путь с четырьмя лишними знаками, которого нет.
                let path = PathBuf::from(unescape_mount(mountpoint));
                if !found.contains(&path) {
                    found.push(path);
                }
            }
        }
    }
    #[cfg(windows)]
    {
        // Без `unsafe` и без WinAPI: буквы дисков — это те, что отвечают.
        // Отсутствующий диск на `exists()` не отвечает и в список не попадает.
        for letter in b'A'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            if root.exists() {
                found.push(root);
            }
        }
    }
    if found.is_empty() {
        found.push(PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }));
    }
    // Корень — всегда первым: это место, откуда видно всё остальное.
    let root = PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" });
    found.sort();
    if let Some(index) = found.iter().position(|path| *path == root) {
        let first = found.remove(index);
        found.insert(0, first);
    }
    found
}

/// Раскодировать восьмеричные коды вида `\040` из `/proc/mounts`: ядро пишет их для пробела,
/// табуляции, перевода строки и самого слэша. Всё остальное остаётся как есть (`\041` — не наш
/// случай), обрывок кода (`/media/хвост\`) — тоже, без паники.
#[cfg(target_os = "linux")]
fn unescape_mount(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        // Код — ровно четыре знака, и за ними должно быть что-то ещё: обрывок
        // (`/media/хвост\`) остаётся как есть.
        if bytes[index] == b'\\'
            && let Some(code) = text.get(index + 1..index + 4)
            && let Ok(value) = u8::from_str_radix(code, 8)
            && matches!(value, b' ' | b'\t' | b'\n' | b'\\')
        {
            out.push(char::from(value));
            index += 4;
            continue;
        }
        let ch = match text.get(index..).and_then(|rest| rest.chars().next()) {
            Some(ch) => ch,
            None => break,
        };
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

/// Считать ли точку монтирования «диском» — местом, куда человек ходит.
/// В `/proc/mounts` десятки строк, но настоящих мест единицы: `/proc`, `/sys`, `/dev`, `tmpfs` в
/// `/run` — внутренности системы. Правило по устройству и типу, а не по списку путей-исключений:
/// так оно одинаково работает на сервере и в WSL, где `C:` приходит как `drvfs`.
pub fn is_user_drive(device: &str, mountpoint: &str, kind: &str) -> bool {
    if !mountpoint.starts_with('/') {
        return false;
    }
    // Корень показывается всегда: даже если это `overlay` в контейнере.
    if mountpoint == "/" {
        return true;
    }
    match kind {
        // Служебные файловые системы: это не места для файлов.
        "proc" | "sysfs" | "devtmpfs" | "devpts" | "tmpfs" | "ramfs" | "cgroup" | "cgroup2"
        | "pstore" | "bpf" | "debugfs" | "tracefs" | "securityfs" | "autofs" | "hugetlbfs"
        | "mqueue" | "fusectl" | "rpc_pipefs" | "binfmt_misc" | "configfs" | "efivarfs"
        | "nsfs" | "squashfs" => return false,
        _ => {}
    }
    // Настоящий раздел или устройство: `/dev/sda1`, `/dev/root`, `/dev/sdd`.
    if device.starts_with("/dev/") {
        return true;
    }
    // Сеть и Windows-разделы: `//server/share`, `C:\`, `drvfs`, `9p` в WSL.
    matches!(
        kind,
        "cifs" | "smb3" | "nfs" | "nfs4" | "fuse.sshfs" | "drvfs" | "9p" | "virtiofs"
    ) || device.starts_with("//")
        || (device.len() == 2 && device.ends_with(':'))
        // Съёмные носители и ручные точки монтирования: туда ходят именно как на диск.
        || mountpoint.starts_with("/media/")
        || mountpoint.starts_with("/mnt/")
}

/// Подпись диска: `C:` для `C:\`, путь как есть для Unix.
pub fn drive_label(path: &Path) -> String {
    let text = path.display().to_string();
    // `C:\` → `C:` — так диск называют, когда говорят о нём, а не о пути.
    match text.strip_suffix("\\") {
        Some(letter) if letter.len() == 2 && letter.ends_with(':') => letter.to_string(),
        _ => text,
    }
}

/// Корень пути: индекс самого длинного диска, который является его предком. Самый длинный, а не
/// первый: `/mnt/data` внутри `/`, и путь `/mnt/data/x` принадлежит диску `/mnt/data`, а не корню.
pub fn root_of(path: &Path, drives: &[PathBuf]) -> Option<usize> {
    drives
        .iter()
        .enumerate()
        .filter(|(_, drive)| path.starts_with(drive))
        .max_by_key(|(_, drive)| drive.as_os_str().len())
        .map(|(index, _)| index)
}

/// Корень тома, которому принадлежит путь: `/mnt/data` для `/mnt/data/photos`.
/// Одна дверь к правилу «какой диск у этого пути» для навигации. Свободное место по этому
/// приближению не спрашивают: корень обязан быть настоящим томом пути, а список дисков
/// приближён (см. `same_volume`). Если ни один диск не подошёл, возвращается сам путь —
/// подставлять `/`
/// нельзя, это был бы чужой том.
pub fn volume_root(path: &Path) -> PathBuf {
    let all = drives();
    match root_of(path, &all) {
        Some(index) => all[index].clone(),
        None => path.to_path_buf(),
    }
}

/// Ближайший существующий предок пути (сам путь, если он существует).
/// По нему спрашивают свободное место и устройство тома: `statvfs`
/// несуществующего пути отвечает ошибкой, а ближайший существующий предок уже
/// на том томе, куда путь собирается лечь, — точка монтирования не бывает
/// несуществующей.
pub fn existing_ancestor(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    loop {
        if current.exists() {
            return current;
        }
        match current.parent() {
            Some(parent) => current = parent.to_path_buf(),
            None => return path.to_path_buf(),
        }
    }
}

/// Префикс тома в нижнем регистре: `c:` у локального диска, `\\server\share` у сети.
#[cfg(windows)]
fn volume_key(path: &Path) -> Option<String> {
    use std::path::Component;
    match path.components().next()? {
        Component::Prefix(prefix) => {
            Some(prefix.as_os_str().to_string_lossy().to_lowercase())
        }
        _ => None,
    }
}

/// Серийный номер тома ближайшего существующего предка. Открытие по пути
/// проходит junction и симлинки до цели, поэтому номер — целевого тома:
/// буква диска в пути про настоящий том врёт.
#[cfg(windows)]
fn volume_serial(path: &Path) -> Option<u64> {
    match file_id::get_file_id(existing_ancestor(path)) {
        Ok(file_id::FileId::HighRes {
            volume_serial_number,
            ..
        }) => Some(volume_serial_number),
        Ok(file_id::FileId::LowRes {
            volume_serial_number,
            ..
        }) => Some(u64::from(volume_serial_number)),
        Ok(file_id::FileId::Inode { device_id, .. }) => Some(device_id),
        Err(_) => None,
    }
}

/// Один ли это том у двух путей. Сравнение — по устройству (Unix) или серийному
/// номеру тома (Windows), а не по списку дисков: список — приближение для меню, а здесь
/// ошибка означает неверную оценку свободного места. Узнать не удалось —
/// откат к равенству корней из списка.
pub fn same_volume(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let device = |path: &Path| {
            std::fs::metadata(existing_ancestor(path))
                .ok()
                .map(|meta| meta.dev())
        };
        if let (Some(left), Some(right)) = (device(a), device(b)) {
            return left == right;
        }
    }
    #[cfg(windows)]
    {
        if let (Some(left), Some(right)) = (volume_serial(a), volume_serial(b)) {
            return left == right;
        }
        if let (Some(left), Some(right)) = (volume_key(a), volume_key(b)) {
            return left == right;
        }
    }
    volume_root(a) == volume_root(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_never_empty_and_has_the_root() {
        let drives = drives();
        assert!(!drives.is_empty(), "хотя бы один диск есть всегда");
        // Корень в списке: без него «перейти на диск» некуда.
        let root = PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" });
        assert!(drives.contains(&root), "{drives:?}");
        // Порядок устойчив: список отсортирован.
        let mut sorted = drives.clone();
        sorted.sort();
        assert_eq!(drives, sorted);
    }

    #[test]
    fn service_mounts_are_not_drives() {
        // Внутренности системы — не места, куда ходят за файлами.
        for (device, point, kind) in [
            ("proc", "/proc", "proc"),
            ("sysfs", "/sys", "sysfs"),
            ("tmpfs", "/run", "tmpfs"),
            ("tmpfs", "/etc/ssl/certs", "tmpfs"),
            ("ramfs", "/run/credentials/x.service", "ramfs"),
            ("cgroup2", "/sys/fs/cgroup", "cgroup2"),
        ] {
            assert!(!is_user_drive(device, point, kind), "{point}");
        }
    }

    #[test]
    fn real_and_network_mounts_are_drives() {
        // Раздел, корень, сеть и Windows-разделы в WSL — это диски.
        assert!(is_user_drive("/dev/sda1", "/", "ext4"));
        assert!(is_user_drive("/dev/root", "/", "ext4"));
        assert!(is_user_drive("/dev/sdb1", "/mnt/data", "ext4"));
        assert!(is_user_drive("//server/share", "/mnt/share", "cifs"));
        assert!(is_user_drive("C:\\", "/mnt/c", "drvfs"));
        assert!(
            is_user_drive("none", "/media/usb", "vfat"),
            "съёмный носитель"
        );
        // А это — нет: путь не абсолютный или это docker-слой.
        assert!(!is_user_drive("overlay", "none", "overlay"));
        assert!(!is_user_drive("overlay", "/var/lib/docker/x", "overlay"));
    }

    #[test]
    fn the_volume_root_is_a_drive_and_a_prefix_of_the_path() {
        // Корень есть в списке всегда, поэтому путь из временного каталога
        // обязан попасть внутрь диска, а не остаться сам собой.
        let dir = std::env::temp_dir();
        let root = volume_root(&dir);
        let all = drives();
        assert!(all.contains(&root), "корень {root:?} не из списка {all:?}");
        assert!(dir.starts_with(&root), "{dir:?} не внутри {root:?}");
        // Путь, которого нет, — всё равно внутри какого-то тома: корень не
        // выдумывается, а берётся из списка. На Windows путь без буквы диска —
        // не том, а путь относительно текущего диска; такого корня в списке нет.
        #[cfg(unix)]
        {
            let odd = Path::new("/nonexistent-tn-volume/x");
            assert!(drives().contains(&volume_root(odd)));
        }
    }

    #[test]
    fn the_longest_root_wins() {
        let drives = vec![PathBuf::from("/"), PathBuf::from("/mnt/data")];
        let deep = Path::new("/mnt/data/photos/a.png");
        assert_eq!(root_of(deep, &drives), Some(1), "внутри /mnt/data");
        let root = Path::new("/etc/hosts");
        assert_eq!(root_of(root, &drives), Some(0), "внутри /");
        assert_eq!(
            root_of(Path::new("/nope"), &[]),
            None,
            "списка нет — нет корня"
        );
    }

    #[test]
    fn an_existing_ancestor_is_the_path_or_an_existing_parent() {
        let dir = std::env::temp_dir();
        assert_eq!(existing_ancestor(&dir), dir);
        let missing = dir.join("tn-no-such-directory-xyz").join("deep");
        assert_eq!(existing_ancestor(&missing), dir);
    }

    #[test]
    fn the_same_volume_agrees_with_itself_and_its_children() {
        let dir = std::env::temp_dir();
        assert!(same_volume(&dir, &dir.join("sub")));
    }

    #[cfg(windows)]
    #[test]
    fn volume_keys_compare_drives_and_shares_case_insensitively() {
        assert_eq!(
            volume_key(Path::new(r"C:\a")),
            volume_key(Path::new(r"c:\b"))
        );
        assert_ne!(
            volume_key(Path::new(r"C:\a")),
            volume_key(Path::new(r"D:\a"))
        );
        assert_eq!(
            volume_key(Path::new(r"\\Srv\Share\a")),
            volume_key(Path::new(r"\\srv\share\b"))
        );
    }

    #[test]
    fn a_letter_drive_is_labelled_without_the_slash() {
        assert_eq!(drive_label(Path::new("C:\\")), "C:");
        assert_eq!(drive_label(Path::new("/mnt/data")), "/mnt/data");
        assert_eq!(drive_label(Path::new("/")), "/");
    }

    /// Разбор `/proc/mounts` — только Linux: на других ОС этого файла нет и раскодировать нечего.
    #[cfg(target_os = "linux")]
    #[test]
    fn octal_escapes_from_proc_mounts_are_decoded() {
        // Флешка с меткой «My Disk»: без раскодирования путь в меню дисков и в
        // переходах указывал в никуда.
        assert_eq!(unescape_mount("/media/My\\040Disk"), "/media/My Disk");
        assert_eq!(unescape_mount("/mnt/a\\134b"), "/mnt/a\\b", "обратный слэш");
        assert_eq!(
            unescape_mount("/media/plain"),
            "/media/plain",
            "нечего раскодировать"
        );
        assert_eq!(unescape_mount("/media/\\040\\040"), "/media/  ");
        assert_eq!(
            unescape_mount("/a\\041b"),
            "/a\\041b",
            "чужие коды не трогаем"
        );
        assert_eq!(
            unescape_mount("/хвост\\"),
            "/хвост\\",
            "обрывок кода не паникует"
        );
    }
}
