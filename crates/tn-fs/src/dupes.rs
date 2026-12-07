//! Поиск одинаковых файлов по содержимому — **отчёт**, а не удаление.
//!
//! Движок один и тот же на всё приложение: снимок элемента идёт из `ops`, свёртка — из `digest`
//! (тот же SHA-256 потоком, что проверяет копии после записи), побайтовое подтверждение — из
//! `compare`. Нового движка здесь нет, поэтому и «одинаковость» означает то же, что везде.
//!
//! Порядок дешевизны: **размер** (единственное бесплатное сито) → **SHA-256** по группам →
//! **побайтово** (по желанию: снимает спор о коллизии, стоит второго чтения).
//!
//! Отчёт **ничего не меняет на диске**: только `metadata`, чтение и снимки. Удаление — отдельная
//! дверь и только по выбору человека, в корзину обычным `ops::remove`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::digest;
use crate::error::FsError;
use crate::ops::{self, Control, FileId, OpState, Snapshot};

/// Предел кандидатов: дальше — остановка с честной строкой, а не «искали-искали».
/// То же число, что у поиска по содержимому, — один предел на все обходы.
pub const LIMIT: usize = 10_000;

/// Предел записей кэша свёрток сессии. Кэш живёт в памяти оболочки и сам
/// записи исчезнувших путей не удалял: поиски по разным каталогам копили его
/// без предела. При переполнении сначала уходят записи путей, которых уже
/// нет, живые не трогаются (см. `HashCache::put`).
pub const MAX_CACHE_ENTRIES: usize = 100_000;

/// Предел хранимых пропусков в отчёте. `LIMIT` ограничивал только кандидатов:
/// пропуски (ссылки, недоступное, спецфайлы) встречаются в цикле раньше него
/// и копились без предела, раздувая отчёт и его текстовую копию (`lines()`).
/// Дальше предела пропуски только считаются — сводка говорит полное число.
pub const MAX_SKIPPED: usize = 10_000;

/// Один элемент группы.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DupeMember {
    pub path: PathBuf,
    /// Это **та же запись**, что и раньше в группе: `dev`+`ino` совпали (жёсткая ссылка или два
    /// имени одного файла). Не дубликат: удалять по одному из двух имён бессмысленно — файл жив,
    /// пока живо хоть одно имя, и «освобождённого места» не появится.
    pub same_link: bool,
}

/// Группа одинаковых файлов: один размер, одна свёртка.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DupeGroup {
    pub size: u64,
    pub sha256: String,
    /// Все файлы пусты. Они равны по содержимому, но находкой это не является — пометка нужна,
    /// чтобы отчёт не выглядел открытием.
    pub empty: bool,
    pub members: Vec<DupeMember>,
}

impl DupeGroup {
    /// Сколько в группе **настоящих** дубликатов: без повторов одной и той же записи.
    pub fn copies(&self) -> usize {
        self.members
            .iter()
            .filter(|member| !member.same_link)
            .count()
    }

    /// Строка отчёта для человека: размер, число файлов, пути и пометки.
    pub fn line(&self) -> String {
        let mut lines = vec![format!(
            "{} · файлов: {} · повторов одной записи: {}",
            tn_core::units::size_text(self.size),
            self.members.len(),
            self.members.len() - self.copies()
        )];
        if self.empty {
            lines[0].push_str(" · пустые файлы — все равны, это не находка");
        }
        for member in &self.members {
            lines.push(format!(
                "  {}{}",
                member.path.display(),
                if member.same_link {
                    "  (та же ссылка)"
                } else {
                    ""
                }
            ));
        }
        lines.join("\n")
    }
}

/// Почему файл не попал в отчёт. Причина называется, а не замалчивается.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkipWhy {
    /// Файл менялся, пока мы его читали: снимок до и после разошёлся. Считать его «уникальным»
    /// нельзя — мы просто не знаем, что в нём.
    Changing,
    /// Не прочитался: нет прав, том отвалился, файл исчез.
    Unreadable,
    /// Символическая ссылка: она — запись, а не цель, и разворачивать её молча нельзя.
    Link,
    /// Не обычный файл: FIFO, сокет, устройство.
    Special,
    /// Свёртка совпала, а байты — нет: коллизия. Группа без этого элемента.
    Collision,
}

impl SkipWhy {
    pub fn id(&self) -> &'static str {
        match self {
            SkipWhy::Changing => "changing",
            SkipWhy::Unreadable => "unreadable",
            SkipWhy::Link => "link",
            SkipWhy::Special => "special",
            SkipWhy::Collision => "collision",
        }
    }

    pub fn text(&self) -> &'static str {
        match self {
            SkipWhy::Changing => "пропущен: менялся во время чтения",
            SkipWhy::Unreadable => "пропущен: не читается",
            SkipWhy::Link => "пропущен: символическая ссылка не разворачивается",
            SkipWhy::Special => "пропущен: не обычный файл",
            SkipWhy::Collision => "пропущен: свёртка совпала, байты — нет",
        }
    }
}

/// Пропущенный элемент с причиной и подробностью (код ошибки — как есть).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skip {
    pub path: PathBuf,
    pub why: SkipWhy,
    pub detail: String,
}

/// Итог поиска.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DupeReport {
    pub groups: Vec<DupeGroup>,
    /// Снимки участников на момент поиска. Это не гарантия актуальности: перед удалением
    /// выбранные и оставляемые копии нужно заново сверить, в том числе по байтам.
    pub snapshots: HashMap<PathBuf, Snapshot>,
    pub skipped: Vec<Skip>,
    /// Всего пропусков встретилось. Когда их больше `MAX_SKIPPED`, в `skipped`
    /// лежат первые `MAX_SKIPPED`, а это число говорит правду целиком.
    pub skipped_total: usize,
    /// Сколько файлов реально прочитано (жёсткие ссылки на одну запись читаются один раз).
    pub read_files: usize,
    /// Сколько байт прочитано — цена отчёта числом.
    pub read_bytes: u64,
    /// Сколько размеров оказались уникальными и **не** читались вовсе: работа сита числом.
    pub unique: usize,
    /// Кандидатов было больше предела: отчёт неполон, и это сказано.
    pub limited: bool,
    pub canceled: bool,
}

impl DupeReport {
    /// Итог одним словом — по общим правилам.
    pub fn state(&self) -> OpState {
        if self.canceled {
            return if self.groups.is_empty() {
                OpState::Canceled
            } else {
                OpState::Partial
            };
        }
        OpState::Done
    }

    /// Запомнить пропуск: храним до `MAX_SKIPPED`, остальные только считаем.
    fn skip(&mut self, skip: Skip) {
        self.skipped_total += 1;
        if self.skipped.len() < MAX_SKIPPED {
            self.skipped.push(skip);
        }
    }

    /// Сколько пропусков было всего, с обрезанным хвостом.
    fn skipped_count(&self) -> usize {
        self.skipped_total.max(self.skipped.len())
    }

    /// Строка для строки статуса и протокола: сколько групп, сколько прочитано, что не так.
    pub fn summary(&self) -> String {
        let mut text = format!(
            "групп одинаковых: {} · прочитано файлов: {} ({}) · уникальных размеров: {}",
            self.groups.len(),
            self.read_files,
            tn_core::units::size_text(self.read_bytes),
            self.unique
        );
        let skipped = self.skipped_count();
        if skipped > 0 {
            text.push_str(&format!(" · пропущено: {skipped}"));
        }
        if self.limited {
            text.push_str(&format!(" · предел {LIMIT}: отчёт неполон"));
        }
        if self.canceled {
            text.push_str(" · отменено");
        }
        text
    }

    /// Строки отчёта: группа за группой, затем пропуски с причинами.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![self.summary()];
        for (index, group) in self.groups.iter().enumerate() {
            lines.push(format!("группа {}:", index + 1));
            lines.extend(group.line().lines().map(|line| format!("  {line}")));
        }
        if !self.skipped.is_empty() {
            lines.push("пропущено:".to_string());
            for skip in &self.skipped {
                lines.push(format!(
                    "  {} — {}{}",
                    skip.path.display(),
                    skip.why.text(),
                    if skip.detail.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", skip.detail)
                    }
                ));
            }
            let total = self.skipped_count();
            if total > self.skipped.len() {
                lines.push(format!(
                    "  …и ещё {} пропущено (список обрезан)",
                    total - self.skipped.len()
                ));
            }
        }
        lines
    }
}

/// Слепок записи: то, по чему кэш узнаёт «тот же файл, не перечитывая».
/// Размер и время — уже есть в снимке; `dev`+`ino` отличают подмену по тому же пути.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imprint {
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
    pub id: FileId,
}

impl Imprint {
    fn of(shot: &Snapshot) -> Self {
        Imprint {
            size: shot.size,
            modified: shot.modified,
            id: shot.id.clone(),
        }
    }
}

/// Кэш свёрток в памяти сессии: `(путь, размер, слепок) → SHA-256`. На диск не пишется — индекс
/// это отдельная история. Живёт, пока живёт оболочка, но не бездонно: предел — `MAX_CACHE_ENTRIES`.
#[derive(Clone, Debug, Default)]
pub struct HashCache {
    entries: HashMap<PathBuf, (Imprint, String)>,
}

impl HashCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    fn get(&self, path: &Path, imprint: &Imprint) -> Option<String> {
        self.entries
            .get(path)
            .filter(|(was, _)| was == imprint)
            .map(|(_, sha)| sha.clone())
    }

    fn put(&mut self, path: &Path, imprint: Imprint, sha: String) {
        if !self.entries.contains_key(path) && self.entries.len() >= MAX_CACHE_ENTRIES {
            // Переполнение: сперва выбрасываем записи путей, которых уже нет
            // (удалены/переименованы с прошлых поисков), живые свёртки целы.
            // Если и после этого тесно — каталоги разные и все живые, — кэш
            // начинается заново: перечитать дешевле, чем расти без предела.
            self.entries.retain(|candidate, _| candidate.exists());
            if self.entries.len() >= MAX_CACHE_ENTRIES {
                self.entries.clear();
            }
        }
        self.entries.insert(path.to_path_buf(), (imprint, sha));
    }
}

/// Режим подтверждения: свёртки хватает или нужны байты.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Confirm {
    /// Только размер и SHA-256: дешевле, спор о коллизии остаётся теоретическим.
    #[default]
    Hash,
    /// Плюс побайтовое сравнение внутри группы: второе чтение, зато «одинаковые» доказано.
    Bytes,
}

impl Confirm {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "" | "hash" | "sha256" => Some(Confirm::Hash),
            "bytes" | "byte" | "compare" => Some(Confirm::Bytes),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Confirm::Hash => "hash",
            Confirm::Bytes => "bytes",
        }
    }
}

/// Найти одинаковые файлы среди кандидатов. Ни один каталог не обходится: кандидатов даёт панель
/// (`Entry`), это её список и её размеры.
pub fn find(
    paths: &[PathBuf],
    control: &dyn Control,
    cache: &mut HashCache,
    confirm: Confirm,
) -> DupeReport {
    let mut report = DupeReport::default();
    let mut candidates: Vec<(PathBuf, Snapshot)> = Vec::new();
    for path in paths {
        if control.is_cancelled() {
            report.canceled = true;
            return report;
        }
        // `symlink_metadata`: ссылка остаётся ссылкой, а не превращается в цель.
        let meta = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) => {
                report.skip(Skip {
                    path: path.clone(),
                    why: SkipWhy::Unreadable,
                    detail: FsError::from_io(&error, path).code().to_string(),
                });
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            report.skip(Skip {
                path: path.clone(),
                why: SkipWhy::Link,
                detail: String::new(),
            });
            continue;
        }
        if meta.is_dir() {
            // Каталог — не кандидат: одинаковыми бывают файлы, а вес каталога считается отдельно.
            continue;
        }
        if !meta.file_type().is_file() {
            report.skip(Skip {
                path: path.clone(),
                why: SkipWhy::Special,
                detail: String::new(),
            });
            continue;
        }
        if candidates.len() >= LIMIT {
            report.limited = true;
            break;
        }
        match ops::snapshot(path) {
            Ok(shot) => candidates.push((path.clone(), shot)),
            Err(error) => report.skip(Skip {
                path: path.clone(),
                why: SkipWhy::Unreadable,
                detail: error.code().to_string(),
            }),
        }
    }

    // сито по размеру: единственное, что не читает файл
    let mut by_size: HashMap<u64, Vec<usize>> = HashMap::new();
    for (index, (_, shot)) in candidates.iter().enumerate() {
        by_size.entry(shot.size).or_default().push(index);
    }
    let mut sized: Vec<(u64, Vec<usize>)> = by_size.into_iter().collect();
    sized.sort_by_key(|(size, _)| *size);

    // SHA-256 по группам одного размера
    // Одна запись — одна свёртка, даже если имён у неё два (жёсткие ссылки).
    let mut by_hash: HashMap<(u64, String), Vec<usize>> = HashMap::new();
    for (size, members) in sized {
        if members.len() < 2 {
            report.unique += members.len();
            continue;
        }
        if size == 0 {
            // Пустые файлы: свёртку знаем заранее, читать нечего и незачем.
            by_hash.insert((0, empty_sha256()), members);
            continue;
        }
        let mut hashed: HashMap<FileId, String> = HashMap::new();
        for index in members {
            if control.is_cancelled() {
                report.canceled = true;
                break;
            }
            let (path, shot) = &candidates[index];
            let imprint = Imprint::of(shot);
            // Та же запись уже посчитана в этой группе — второй раз не читаем.
            if let Some(sha) = hashed.get(&imprint.id).cloned() {
                by_hash.entry((size, sha)).or_default().push(index);
                continue;
            }
            let sha = match cache.get(path, &imprint) {
                Some(sha) => sha,
                // Только SHA-256: CRC-32 и MD5 дублям не нужны, а MD5 в этой связке самый
                // медленный из трёх — один проход за три (замер в `tests/measure.rs`).
                None => match digest::sha256_with(path, control) {
                    Ok(sha) => {
                        report.read_files += 1;
                        report.read_bytes += size;
                        cache.put(path, imprint.clone(), sha.clone());
                        sha
                    }
                    Err(FsError::Canceled) => {
                        report.canceled = true;
                        break;
                    }
                    Err(error) => {
                        report.skip(Skip {
                            path: path.clone(),
                            why: SkipWhy::Unreadable,
                            detail: error.code().to_string(),
                        });
                        continue;
                    }
                },
            };
            // Файл мог измениться, пока мы его читали: тогда «одинаковый» — догадка.
            match ops::snapshot(path) {
                Ok(after) if after.same_element(shot) => {}
                _ => {
                    let skip = Skip {
                        path: path.clone(),
                        why: SkipWhy::Changing,
                        detail: String::new(),
                    };
                    if !report.skipped.contains(&skip) {
                        report.skip(skip);
                    }
                    cache.entries.remove(path);
                    continue;
                }
            }
            hashed.insert(imprint.id.clone(), sha.clone());
            by_hash.entry((size, sha)).or_default().push(index);
        }
        if report.canceled {
            break;
        }
    }
    if report.canceled {
        return report;
    }

    // группы: одинаковый размер и одна свёртка
    let mut groups: Vec<(u64, String, Vec<usize>)> = by_hash
        .into_iter()
        .filter(|(_, members)| members.len() > 1)
        .map(|((size, sha), members)| (size, sha, members))
        .collect();
    groups.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

    for (size, sha, members) in groups {
        let mut seen: Vec<FileId> = Vec::new();
        let mut kept: Vec<DupeMember> = Vec::new();
        for index in &members {
            let (path, shot) = &candidates[*index];
            let id = shot.id.clone();
            let same_link = seen.contains(&id);
            if !same_link {
                seen.push(id);
            }
            kept.push(DupeMember {
                path: path.clone(),
                same_link,
            });
        }
        if kept.iter().filter(|member| !member.same_link).count() < 2 {
            // Одна запись под двумя именами — это не дубликат и не находка.
            continue;
        }
        if confirm == Confirm::Bytes {
            // Свёртка совпала — сверяем байты: коллизия перестаёт быть спором.
            kept = confirm_bytes(kept, control, &mut report);
            if report.canceled {
                // Группа не подтверждена до конца — в отчёт не попадает и дальше не идём.
                break;
            }
            if kept.iter().filter(|member| !member.same_link).count() < 2 {
                continue;
            }
        }
        // Запоминаем именно исходные снимки участников готовой группы, не переснимая путь:
        // позже он мог указывать на чужой файл. Для отброшенных кандидатов снимки не нужны.
        let kept_paths: std::collections::HashSet<&Path> =
            kept.iter().map(|member| member.path.as_path()).collect();
        for index in &members {
            let (path, shot) = &candidates[*index];
            if kept_paths.contains(path.as_path()) {
                report.snapshots.insert(path.clone(), shot.clone());
            }
        }
        report.groups.push(DupeGroup {
            size,
            sha256: sha,
            empty: size == 0,
            members: kept,
        });
    }
    report
}

/// Побайтовое подтверждение внутри группы: каждый следующий элемент сверяется с первым.
fn confirm_bytes(
    members: Vec<DupeMember>,
    control: &dyn Control,
    report: &mut DupeReport,
) -> Vec<DupeMember> {
    let mut kept: Vec<DupeMember> = Vec::new();
    for member in members {
        if member.same_link {
            kept.push(member);
            continue;
        }
        let Some(first) = kept.iter().find(|one| !one.same_link) else {
            kept.push(member);
            continue;
        };
        match crate::compare::compare_files_with(&first.path, &member.path, control) {
            Ok(result) if result.same => kept.push(member),
            Ok(_) => report.skip(Skip {
                path: member.path,
                why: SkipWhy::Collision,
                detail: String::new(),
            }),
            // Отмена — не непрочитанный файл: останавливаем подтверждение целиком,
            // а вызывающий ставит отчёту `canceled` и дальше не идёт.
            Err(FsError::Canceled) => {
                report.canceled = true;
                break;
            }
            Err(error) => report.skip(Skip {
                path: member.path,
                why: SkipWhy::Unreadable,
                detail: error.code().to_string(),
            }),
        }
    }
    kept
}

/// SHA-256 пустого файла — известен заранее: читать пустоту незачем.
fn empty_sha256() -> String {
    "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_words_not_silence() {
        for why in [
            SkipWhy::Changing,
            SkipWhy::Unreadable,
            SkipWhy::Link,
            SkipWhy::Special,
            SkipWhy::Collision,
        ] {
            assert!(!why.text().is_empty(), "{why:?}");
            assert!(!why.id().is_empty(), "{why:?}");
        }
    }

    #[test]
    fn skipped_beyond_the_cap_are_counted_not_stored() {
        let mut report = DupeReport::default();
        for _ in 0..MAX_SKIPPED + 2 {
            report.skip(Skip {
                path: PathBuf::from("x"),
                why: SkipWhy::Link,
                detail: String::new(),
            });
        }
        assert_eq!(report.skipped.len(), MAX_SKIPPED);
        assert_eq!(report.skipped_count(), MAX_SKIPPED + 2);
        let summary = report.summary();
        assert!(
            summary.contains(&format!("пропущено: {}", MAX_SKIPPED + 2)),
            "{summary}"
        );
        let lines = report.lines();
        assert!(
            lines.iter().any(|line| line.contains("список обрезан")),
            "{:?}",
            lines.last()
        );
    }

    #[test]
    fn cache_drops_dead_paths_at_the_cap_instead_of_growing_forever() {
        let mut cache = HashCache::new();
        let imprint = Imprint {
            size: 1,
            modified: None,
            id: FileId::Fallback {
                created: None,
                size: 1,
                modified: None,
            },
        };
        for index in 0..MAX_CACHE_ENTRIES + 5 {
            cache.put(
                &PathBuf::from(format!("/definitely/not/here/{index}")),
                imprint.clone(),
                "0".to_string(),
            );
        }
        assert!(
            cache.len() <= MAX_CACHE_ENTRIES,
            "кэш ограничен пределом, а не числом поисков: {}",
            cache.len()
        );
        assert!(cache.len() < 100, "мёртвые пути вычищены sweep-ом: {}", cache.len());
    }

    #[test]
    fn a_group_counts_real_copies_and_spells_them_out() {
        let group = DupeGroup {
            size: 3,
            sha256: "X".to_string(),
            empty: false,
            members: vec![
                DupeMember {
                    path: PathBuf::from("/a"),
                    same_link: false,
                },
                DupeMember {
                    path: PathBuf::from("/b"),
                    same_link: true,
                },
                DupeMember {
                    path: PathBuf::from("/c"),
                    same_link: false,
                },
            ],
        };
        assert_eq!(group.copies(), 2, "два имени одной записи — один файл");
        let line = group.line();
        assert!(line.contains("та же ссылка"), "{line}");
        assert!(line.contains("повторов одной записи: 1"), "{line}");
    }

    #[test]
    fn cancelling_byte_confirmation_is_a_cancel_not_an_unreadable_file() {
        let dir = std::env::temp_dir().join(format!("tn-dupes-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        let a = dir.join("a.bin");
        let b = dir.join("b.bin");
        std::fs::write(&a, b"same").expect("первый");
        std::fs::write(&b, b"same").expect("второй");
        let token = crate::ops::CancelToken::new();
        token.cancel();
        let mut report = DupeReport::default();
        let kept = confirm_bytes(
            vec![
                DupeMember {
                    path: a.clone(),
                    same_link: false,
                },
                DupeMember {
                    path: b,
                    same_link: false,
                },
            ],
            &token,
            &mut report,
        );
        assert!(report.canceled, "отмена названа отменой");
        assert!(report.skipped.is_empty(), "непрочитанных файлов нет: {report:?}");
        assert_eq!(kept.len(), 1, "первый удержан, второй не подтверждён");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_empty_hash_is_the_hash_of_nothing() {
        let mut hasher = sha2::Sha256::new();
        use sha2::Digest as _;
        let sha = {
            hasher.update(Vec::<u8>::new());
            hasher
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect::<String>()
        };
        assert_eq!(sha, empty_sha256(), "константа не выдумана");
    }
}
