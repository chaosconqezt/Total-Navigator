//! Поиск файлов по маске и по содержимому — задача очереди, а не кадра.
//!
//! Как `Alt+F7` в TC: маска (`*.rs;*.toml`), необязательный текст в содержимом, «с
//! подкаталогами». Обход — свой стек, а не `scan_branch`: поиск ограничен явными бюджетами
//! записей, каталогов, диагностик и удерживаемого результата. Симлинки не разворачиваются
//! (`symlink_metadata`) — не уводят в чужое дерево и не дают цикл; отмена проверяется каждые
//! [`CANCEL_EVERY`] записей и между чанками содержимого. `truncated` означает только предел
//! попаданий, а `budget_exhausted` — отдельную неполноту обхода. Содержимое читается только
//! по запросу и не больше [`CONTENT_LIMIT`].

use std::path::{Path, PathBuf};

use crate::error::FsError;
use crate::ops::Control;

/// Сколько попаданий считается пределом одного поиска.
pub const LIMIT: usize = 10_000;
/// Сколько байт файла просматривается при поиске по содержимому.
pub const CONTENT_LIMIT: u64 = 1 << 20;
/// Через сколько записей спрашивать «не отменено ли».
pub const CANCEL_EVERY: usize = 128;
/// Бюджеты общего обхода, очереди каталогов, диагностик и удерживаемого результата.
pub const MAX_SEARCH_SCANNED: usize = 100_000;
pub const MAX_SEARCH_DIRECTORIES: usize = 10_000;
pub const MAX_SEARCH_FAILURES: usize = 1_000;
pub const MAX_SEARCH_RESULT_BYTES: usize = 16 * 1024 * 1024;

/// Что искать.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchQuery {
    /// Каталог, с которого начинается обход.
    pub root: PathBuf,
    /// Маска имени: `*.rs`, `*.rs;*.toml`, `?e*`. Пустая — любые файлы.
    pub mask: String,
    /// Заходить ли в подкаталоги.
    pub subdirs: bool,
    /// Текст, который должен встретиться в строке файла.
    pub content: Option<String>,
    /// Искать `content` как регулярное выражение. Отдельным полем, а не `Option<Pattern>`:
    /// `SearchQuery` обязан оставаться `Eq` — он живёт в состоянии и сравнивается тестами,
    /// а скомпилированное выражение сравнивать нечем. Разбор — один раз, в `search`.
    pub regex: bool,
    /// Предел попаданий.
    pub limit: usize,
    /// Пропускать ли скрытые (имя с точки).
    pub skip_hidden: bool,
}

impl SearchQuery {
    /// Поиск по маске в каталоге, с подкаталогами, без скрытых файлов.
    pub fn new(root: impl Into<PathBuf>, mask: &str) -> Self {
        Self {
            root: root.into(),
            mask: mask.to_string(),
            subdirs: true,
            content: None,
            regex: false,
            limit: LIMIT,
            skip_hidden: true,
        }
    }

    /// То же, но с поиском по содержимому (подстрока).
    pub fn with_content(mut self, text: &str) -> Self {
        let text = text.trim().to_string();
        self.content = (!text.is_empty()).then_some(text);
        self.regex = false;
        self
    }

    /// То же, но `content` — регулярное выражение.
    ///
    /// Шаблон **не разбирается здесь**: `with_*` — про то, что искать, а не про то, получилось ли
    /// его разобрать. Разбор и ошибка — в [`search`], где есть куда её положить (`SearchReport`).
    pub fn with_regex(mut self, text: &str) -> Self {
        let text = text.trim().to_string();
        self.content = (!text.is_empty()).then_some(text);
        self.regex = self.content.is_some();
        self
    }

    /// Шаблон по содержимому как он живёт в состоянии: строка плюс режим.
    pub fn pattern(&self) -> Option<tn_core::pattern::PatternText> {
        self.content.as_ref().map(|text| {
            if self.regex {
                tn_core::pattern::PatternText::regex(text.clone())
            } else {
                tn_core::pattern::PatternText::plain(text.clone())
            }
        })
    }

    /// Только этот каталог, без подкаталогов.
    pub fn shallow(mut self) -> Self {
        self.subdirs = false;
        self
    }
}

/// Одно попадание: путь и, если искали по содержимому, номер строки и сама строка.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub path: PathBuf,
    pub size: u64,
    /// Время изменения из того же чтения метаданных, что дало `size`: показ
    /// результатов не делает второй `stat` на каждое попадание.
    pub modified: Option<std::time::SystemTime>,
    /// Номер строки с единицы — только при поиске по содержимому.
    pub line: Option<usize>,
    /// Строка файла — только при поиске по содержимому.
    pub text: Option<String>,
}

impl SearchHit {
    /// Строка отчёта: путь, а при поиске по содержимому — `путь:12: текст`.
    pub fn line_text(&self) -> String {
        match (self.line, self.text.as_ref()) {
            (Some(line), Some(text)) => format!("{}:{line}: {text}", self.path.display()),
            _ => self.path.display().to_string(),
        }
    }
}

/// Итог поиска: попадания и то, что случилось по дороге.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchReport {
    pub hits: Vec<SearchHit>,
    /// Сколько записей каталогов просмотрено (включая каталоги и неподходящие файлы).
    pub scanned: usize,
    /// Эффективный предел этого запроса, сохранённый для точного отчёта.
    pub limit: usize,
    /// Обход остановлен лимитом совпадений.
    pub truncated: bool,
    /// Обход остановлен бюджетом записей/каталогов/результата: он неполон независимо от совпадений.
    pub budget_exhausted: bool,
    /// Каталоги, не добавленные в очередь из-за общего предела.
    pub directories_omitted: usize,
    /// Подробности ошибок сверх лимита, не удержанные в `failed`.
    pub failed_omitted: usize,
    /// Обход остановлен человеком (`Esc`).
    pub cancelled: bool,
    /// Пути или записи, которые не удалось прочитать: результат поиска неполон.
    pub failed: Vec<(PathBuf, String)>,
    /// Шаблон не разобрался — искать было нечем. Отдельное поле, чтобы пустой список попаданий
    /// не читался как «ничего нет»: выражение битое, а не поиск пустой.
    pub pattern_error: Option<String>,
}

impl SearchReport {
    pub fn count(&self) -> usize {
        self.hits.len()
    }

    /// Все ошибки, включая те, чьи подробности опущены ради ограниченного результата.
    pub fn failed_count(&self) -> usize {
        self.failed.len().saturating_add(self.failed_omitted)
    }

    /// Итоговая строка — для диалога и `status`.
    pub fn summary(&self) -> String {
        if let Some(error) = self.pattern_error.as_deref() {
            return format!("поиск не выполнен: {error}");
        }
        let mut text = format!("найдено: {}", self.hits.len());
        if self.truncated {
            if self.limit == 0 {
                text.push_str(" (предел 0: поиск не запускался)");
            } else {
                text.push_str(&format!(" (предел {}, показано начало)", self.limit));
            }
        }
        if self.budget_exhausted {
            text.push_str(" · исчерпан бюджет обхода, результат неполон");
        }
        if self.directories_omitted > 0 {
            text.push_str(&format!(
                " · каталогов пропущено по пределу: {}",
                self.directories_omitted
            ));
        }
        if self.cancelled {
            text.push_str(" · поиск прерван");
        }
        if self.failed_count() > 0 {
            text.push_str(&format!(
                " · не прочитано путей или записей: {}",
                self.failed_count()
            ));
            if self.failed_omitted > 0 {
                text.push_str(&format!(" (подробностей показано {})", self.failed.len()));
            }
        }
        text.push_str(&format!(" · просмотрено записей: {}", self.scanned));
        text
    }

    /// Строки отчёта: попадания, затем итог.
    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.hits.iter().map(SearchHit::line_text).collect();
        for (path, message) in &self.failed {
            lines.push(format!("{}: {message}", path.display()));
        }
        if let Some(error) = self.pattern_error.as_deref() {
            lines.push(format!("поиск не выполнен: {error}"));
            return lines;
        }
        if lines.is_empty() {
            lines.push("ничего не найдено".to_string());
        }
        lines.push(self.summary());
        lines
    }
}

/// Сколько сохранённых запросов держим.
pub const SAVED_LIMIT: usize = 100;

/// Где искать сохранённому запросу: в панели на момент запуска или в названном каталоге.
///
/// «Текущая панель» — умолчание: запрос через месяц должен искать там, где человек стоит сейчас,
/// а не там, где стоял он. Названный путь живёт сам по себе и обязан быть назван, если исчез.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Root {
    Panel,
    Path(PathBuf),
}

impl Root {
    /// Каталог обхода: для панели — её каталог на момент запуска.
    pub fn dir(&self, panel: &Path) -> PathBuf {
        match self {
            Root::Panel => panel.to_path_buf(),
            Root::Path(path) => path.clone(),
        }
    }

    /// Строкой — для списка и `state`: `текущая панель` или путь.
    pub fn text(&self) -> String {
        match self {
            Root::Panel => "текущая панель".to_string(),
            Root::Path(path) => path.display().to_string(),
        }
    }
}

/// Сохранённый запрос: имя и условия. Результатов здесь нет и быть не может — поиск остаётся
/// поиском, а файл настроек не превращается в индекс.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedQuery {
    pub name: String,
    pub mask: String,
    /// Текст в содержимом; `None` — искать только по имени.
    pub content: Option<String>,
    /// `content` — регулярное выражение. Без этого поля сохранённый запрос
    /// через неделю искал бы выражение как подстроку — тихо и не там.
    pub regex: bool,
    /// Только этот каталог, без подкаталогов (у `SearchQuery` это `subdirs: false`).
    pub shallow: bool,
    pub root: Root,
}

impl SavedQuery {
    /// Сохранить текущие условия. Корень становится «текущая панель», если искали ровно в ней:
    /// тогда запрос следует за человеком. Искали в другом каталоге — сохраняется путь, иначе
    /// запрос молча начал бы искать не там.
    pub fn from_query(name: &str, query: &SearchQuery, panel: &Path) -> Self {
        let root = if query.root == panel {
            Root::Panel
        } else {
            Root::Path(query.root.clone())
        };
        Self {
            name: name.trim().to_string(),
            mask: query.mask.clone(),
            content: query.content.clone(),
            regex: query.regex,
            shallow: !query.subdirs,
            root,
        }
    }

    /// Условия поиска на момент запуска: `panel` — каталог активной панели.
    pub fn to_query(&self, panel: &Path) -> SearchQuery {
        let mut query = SearchQuery::new(self.root.dir(panel), &self.mask);
        if self.shallow {
            query = query.shallow();
        }
        if let Some(content) = self.content.as_deref() {
            query = if self.regex {
                query.with_regex(content)
            } else {
                query.with_content(content)
            };
        }
        query
    }

    /// Строка списка: `имя — маска @ корень` (и «в содержимом», если искали в нём).
    pub fn line(&self) -> String {
        let content = match self.content.as_deref() {
            Some(text) if self.regex => format!(" · выражение «{text}»"),
            Some(text) => format!(" · в тексте «{text}»"),
            None => String::new(),
        };
        let shallow = if self.shallow {
            " · без подкаталогов"
        } else {
            ""
        };
        format!(
            "{} — {} @ {}{content}{shallow}",
            self.name,
            self.mask,
            self.root.text()
        )
    }
}

/// Имя файла сохранённых запросов рядом с настройками: тот же каталог и защищённая публикация.
pub fn queries_path() -> Result<PathBuf, FsError> {
    Ok(crate::config::dir()?.join("queries.json"))
}

/// Что прочиталось из файла запросов: сами запросы и — если файл битый — причина.
///
/// Битый файл не роняет старт: пустой список плюс строка «файл запросов не прочитан» — как
/// `keys_note` у настроек клавиш. Молча стереть чужой файл было бы хуже: человек узнает,
/// что его запросы не прочитаны, а не решит, что их не было.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedQueries {
    pub queries: Vec<SavedQuery>,
    pub note: Option<String>,
}

/// Прочитать файл запросов. Нет файла — пустой список без причины: это «ещё не сохраняли».
pub fn load_queries(path: &Path) -> SavedQueries {
    match crate::config::read(path) {
        Ok(None) => SavedQueries::default(),
        Ok(Some(text)) => match parse_queries(&text) {
            Ok(queries) => SavedQueries {
                queries,
                note: None,
            },
            Err(why) => SavedQueries {
                queries: Vec::new(),
                note: Some(format!("файл запросов не прочитан: {why}")),
            },
        },
        Err(error) => SavedQueries {
            queries: Vec::new(),
            note: Some(format!("файл запросов не прочитан: {error}")),
        },
    }
}

/// Записать запросы без замены внезапно занятого имени; возвратить предупреждения о резерве.
pub fn save_queries(path: &Path, queries: &[SavedQuery]) -> Result<Vec<String>, FsError> {
    crate::config::write(path, &queries_text(queries))
}

/// Текст файла: версия и список. Версия — чтобы формат можно было менять, не угадывая по форме.
pub fn queries_text(queries: &[SavedQuery]) -> String {
    use serde_json::json;
    let list: Vec<serde_json::Value> = queries
        .iter()
        .map(|query| {
            json!({
                "name": query.name,
                "mask": query.mask,
                "content": query.content,
                "regex": query.regex,
                "shallow": query.shallow,
                "root": match &query.root {
                    Root::Panel => json!({ "kind": "panel" }),
                    Root::Path(path) => json!({ "kind": "path", "path": path.display().to_string() }),
                },
            })
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&json!({ "version": 1, "queries": list }))
        .unwrap_or_else(|_| "{\"version\":1,\"queries\":[]}".to_string());
    text.push('\n');
    text
}

/// Разобрать текст файла. Ошибка — строкой: она поедет в `state.search.note` целиком.
pub fn parse_queries(text: &str) -> Result<Vec<SavedQuery>, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let list = value
        .get("queries")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "нет списка queries".to_string())?;
    let mut out = Vec::with_capacity(list.len());
    for (index, item) in list.iter().enumerate() {
        let name = item
            .get("name")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("запись {index}: нет имени"))?;
        let mask = item
            .get("mask")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("запись {index}: нет маски"))?;
        let root = match item.get("root") {
            Some(root) if root.get("kind").and_then(serde_json::Value::as_str) == Some("panel") => {
                Root::Panel
            }
            Some(root) => {
                let path = root
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| format!("запись {index}: корень без пути"))?;
                Root::Path(PathBuf::from(path))
            }
            None => return Err(format!("запись {index}: нет корня")),
        };
        out.push(SavedQuery {
            name: name.to_string(),
            mask: mask.to_string(),
            content: item
                .get("content")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            // Файл, сохранённый раньше, поля не имеет: там всегда была подстрока.
            // Отсутствие — не ошибка, оно значит «как раньше».
            regex: item
                .get("regex")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            shallow: item
                .get("shallow")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            root,
        });
    }
    Ok(out)
}

/// Найти файлы. Работа идёт до конца или до отмены — вызывается из очереди задач.
#[derive(Clone, Copy)]
struct SearchBudgets {
    scanned: usize,
    directories: usize,
    failures: usize,
    result_bytes: usize,
}

impl Default for SearchBudgets {
    fn default() -> Self {
        Self {
            scanned: MAX_SEARCH_SCANNED,
            directories: MAX_SEARCH_DIRECTORIES,
            failures: MAX_SEARCH_FAILURES,
            result_bytes: MAX_SEARCH_RESULT_BYTES,
        }
    }
}

pub fn search(query: &SearchQuery, control: &dyn Control) -> SearchReport {
    search_with_budgets(query, control, SearchBudgets::default())
}

fn search_with_budgets(
    query: &SearchQuery,
    control: &dyn Control,
    budgets: SearchBudgets,
) -> SearchReport {
    let hit_limit = query.limit.min(LIMIT);
    let mut report = SearchReport {
        limit: hit_limit,
        ..SearchReport::default()
    };
    if hit_limit == 0 {
        report.truncated = true;
        return report;
    }
    let pattern = match query.pattern() {
        Some(text) => match text.compile() {
            Ok(pattern) => Some(pattern),
            Err(error) => {
                report.pattern_error = Some(error.to_string());
                return report;
            }
        },
        None => None,
    };

    let mut stack: Vec<PathBuf> = vec![query.root.clone()];
    let mut directories_queued = 1usize;
    let mut since_check = 0usize;
    let mut result_bytes = 0usize;
    // Лимит набран: следующее совпадение (если есть) доказывает усечение,
    // без него «ровно лимит» — полный результат, а не «показано начало».
    let mut limit_reached = false;

    while let Some(directory) = stack.pop() {
        if control.is_cancelled() {
            report.cancelled = true;
            return report;
        }
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) => {
                let error = FsError::from_io(&error, &directory);
                record_search_failure(&mut report, directory, format!("{error}"), budgets.failures);
                continue;
            }
        };

        let mut children: Vec<PathBuf> = Vec::new();
        for entry in entries {
            if report.scanned >= budgets.scanned {
                report.budget_exhausted = true;
                return report;
            }
            report.scanned += 1;
            since_check += 1;
            if since_check >= CANCEL_EVERY {
                since_check = 0;
                if control.is_cancelled() {
                    report.cancelled = true;
                    return report;
                }
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    record_search_failure(
                        &mut report,
                        directory.clone(),
                        format!("ошибка чтения записи: {error}"),
                        budgets.failures,
                    );
                    continue;
                }
            };
            let path = entry.path();
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) => {
                    record_search_failure(
                        &mut report,
                        path,
                        format!("ошибка чтения типа: {error}"),
                        budgets.failures,
                    );
                    continue;
                }
            };
            let is_dir = kind.is_dir();
            let is_link = kind.is_symlink();
            if !is_dir {
                // Посещённый файл — в счётчик: знаменатель прогресса (пред-замер корня)
                // считает те же файлы, включая пропущенные фильтром.
                control.add_file();
            }
            let hidden = path
                .file_name()
                .map(|name| name.to_string_lossy().starts_with('.'))
                .unwrap_or(false);
            if hidden && query.skip_hidden {
                continue;
            }

            if is_dir {
                if query.subdirs {
                    if directories_queued < budgets.directories {
                        directories_queued += 1;
                        children.push(path);
                    } else {
                        report.directories_omitted = report.directories_omitted.saturating_add(1);
                        report.budget_exhausted = true;
                    }
                }
                continue;
            }

            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !tn_core::filter::matches(&name, &query.mask) {
                continue;
            }
            let (size, modified) = match entry.metadata() {
                Ok(meta) => (meta.len(), meta.modified().ok()),
                Err(error) => {
                    record_search_failure(
                        &mut report,
                        path,
                        format!("ошибка чтения метаданных: {error}"),
                        budgets.failures,
                    );
                    continue;
                }
            };

            control.start_file(&path, size);
            let hit = match pattern.as_ref() {
                None => Some(SearchHit {
                    path,
                    size,
                    modified,
                    line: None,
                    text: None,
                }),
                Some(pattern) => {
                    if is_link || !kind.is_file() {
                        continue;
                    }
                    match first_line_with(&path, pattern, control) {
                        Ok(Some((line, source))) => Some(SearchHit {
                            path,
                            size,
                            modified,
                            line: Some(line),
                            text: Some(source),
                        }),
                        Ok(None) => continue,
                        Err(FsError::Canceled) => {
                            report.cancelled = true;
                            return report;
                        }
                        Err(error) => {
                            record_search_failure(
                                &mut report,
                                path,
                                error.wire(),
                                budgets.failures,
                            );
                            continue;
                        }
                    }
                }
            };
            if let Some(hit) = hit {
                if limit_reached {
                    report.truncated = true;
                    return report;
                }
                let size = hit
                    .path
                    .to_string_lossy()
                    .len()
                    .saturating_add(hit.text.as_ref().map_or(0, String::len));
                if result_bytes.saturating_add(size) > budgets.result_bytes {
                    report.budget_exhausted = true;
                    return report;
                }
                result_bytes += size;
                report.hits.push(hit);
                if report.hits.len() >= hit_limit {
                    limit_reached = true;
                }
            }
        }

        children.sort();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    report
}

fn record_search_failure(report: &mut SearchReport, path: PathBuf, message: String, limit: usize) {
    if report.failed.len() < limit {
        report.failed.push((path, message));
    } else {
        report.failed_omitted = report.failed_omitted.saturating_add(1);
    }
}

/// Первая строка файла с искомым текстом (подстрока — без учёта регистра, выражение — как задано).
/// Читается не больше [`CONTENT_LIMIT`] байт: искать в гигабайтном логе целиком — это уже другая
/// задача, и обещать её нельзя.
fn first_line_with(
    path: &Path,
    pattern: &tn_core::pattern::Pattern,
    control: &dyn Control,
) -> Result<Option<(usize, String)>, FsError> {
    first_line_with_hook_control(path, pattern, || {}, Some(control))
}

#[cfg(all(test, target_os = "linux"))]
fn first_line_with_hook(
    path: &Path,
    pattern: &tn_core::pattern::Pattern,
    before_open: impl FnOnce(),
) -> Result<Option<(usize, String)>, FsError> {
    first_line_with_hook_control(path, pattern, before_open, None)
}

fn first_line_with_hook_control(
    path: &Path,
    pattern: &tn_core::pattern::Pattern,
    before_open: impl FnOnce(),
    control: Option<&dyn Control>,
) -> Result<Option<(usize, String)>, FsError> {
    use std::io::Read as _;

    // Поиск не следует ссылкам и не открывает спецфайлы. На Linux связываем снимок
    // с O_PATH и проверенным procfs, чтобы подменённый FIFO не заблокировал очередь.
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if !metadata.file_type().is_file() {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    let shot = crate::ops::snapshot_from_metadata(path, &metadata);
    before_open();
    #[cfg(target_os = "linux")]
    let file = crate::ops::open_regular_snapshot_read(&shot)?;
    #[cfg(not(target_os = "linux"))]
    let file = std::fs::File::open(path).map_err(|error| FsError::from_io(&error, path))?;
    let opened = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    if !opened.is_file()
        || !shot.same_element(&crate::ops::snapshot_from_metadata(path, &opened))
        || !shot.still_same()
    {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    let mut probe = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        if control.is_some_and(|control| control.is_cancelled()) {
            return Err(FsError::Canceled);
        }
        let remaining = (CONTENT_LIMIT as usize).saturating_sub(probe.len());
        if remaining == 0 {
            break;
        }
        let take = remaining.min(buffer.len());
        let read = (&file)
            .take(take as u64)
            .read(&mut buffer[..take])
            .map_err(|error| FsError::from_io(&error, path))?;
        if read == 0 {
            break;
        }
        probe.extend_from_slice(&buffer[..read]);
    }
    let after = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    if !shot.same_element(&crate::ops::snapshot_from_metadata(path, &after)) || !shot.still_same() {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    // Обрезанный на середине UTF-8 символ не должен ломать сравнение.
    let text = String::from_utf8_lossy(&probe);
    for (index, line) in text.lines().enumerate() {
        if pattern.is_match(line) {
            return Ok(Some((index + 1, line.trim_end().to_string())));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::Control;

    struct NeverCancel;
    impl Control for NeverCancel {
        fn is_cancelled(&self) -> bool {
            false
        }
    }

    struct CancelAfter(std::sync::atomic::AtomicUsize);
    impl Control for CancelAfter {
        fn is_cancelled(&self) -> bool {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0
        }
    }

    fn work_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tn-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        dir
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("каталог");
        }
        std::fs::write(path, text).expect("файл");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn content_search_does_not_follow_a_substituted_symlink() {
        use std::os::unix::fs::symlink;
        let dir = work_dir("content-substitution");
        let source = dir.join("selected.txt");
        let saved = dir.join("saved.txt");
        let foreign = dir.join("foreign.txt");
        write(&source, "chosen");
        write(&foreign, "secret needle");
        let needle = tn_core::pattern::Pattern::parse("needle", false).expect("подстрока");
        let found = first_line_with_hook(&source, &needle, || {
            std::fs::rename(&source, &saved).unwrap();
            symlink(&foreign, &source).unwrap();
        });
        assert!(
            matches!(found, Err(FsError::ElementChanged { .. })),
            "{found:?}"
        );
        assert_eq!(std::fs::read(&saved).unwrap(), b"chosen");
        assert_eq!(std::fs::read(&foreign).unwrap(), b"secret needle");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn content_search_does_not_open_a_substituted_fifo() {
        let dir = work_dir("content-fifo");
        let source = dir.join("selected.txt");
        let saved = dir.join("saved.txt");
        write(&source, "chosen");
        let chosen = tn_core::pattern::Pattern::parse("chosen", false).expect("подстрока");
        let found = first_line_with_hook(&source, &chosen, || {
            std::fs::rename(&source, &saved).unwrap();
            rustix::fs::mkfifoat(
                rustix::fs::CWD,
                &source,
                rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            )
            .unwrap();
        });
        assert!(
            matches!(found, Err(FsError::ElementChanged { .. })),
            "{found:?}"
        );
        assert_eq!(std::fs::read(&saved).unwrap(), b"chosen");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_mask_finds_files_in_subdirectories() {
        let dir = work_dir("mask");
        write(&dir.join("main.rs"), "fn main() {}\n");
        write(&dir.join("notes.md"), "# заметки\n");
        write(&dir.join("sub").join("build.rs"), "fn main() {}\n");
        write(
            &dir.join("sub").join("deep").join("Cargo.toml"),
            "[package]\n",
        );

        let report = search(&SearchQuery::new(&dir, "*.rs;*.toml"), &NeverCancel);
        let mut names: Vec<String> = report
            .hits
            .iter()
            .map(|hit| {
                hit.path
                    .strip_prefix(&dir)
                    .expect("внутри каталога")
                    .display()
                    .to_string()
            })
            .collect();
        names.sort();
        let expect = [
            "main.rs".to_string(),
            format!("sub{sep}build.rs", sep = std::path::MAIN_SEPARATOR),
            format!(
                "sub{sep}deep{sep}Cargo.toml",
                sep = std::path::MAIN_SEPARATOR
            ),
        ];
        let mut expect: Vec<String> = expect.to_vec();
        expect.sort();
        assert_eq!(names, expect, "обе маски и оба уровня");
        assert!(!report.truncated && !report.cancelled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_subdirectories_only_the_root_is_searched() {
        let dir = work_dir("shallow");
        write(&dir.join("top.rs"), "fn main() {}\n");
        write(&dir.join("sub").join("inner.rs"), "fn main() {}\n");

        let report = search(&SearchQuery::new(&dir, "*.rs").shallow(), &NeverCancel);
        assert_eq!(report.count(), 1, "{:?}", report.hits);
        assert!(report.hits[0].path.ends_with("top.rs"), "{:?}", report.hits);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_regex_search_finds_by_pattern_and_the_mask_stays_a_mask() {
        let dir = work_dir("regex");
        write(&dir.join("a.log"), "код 123-45\nкод 12-345\n");
        write(&dir.join("b.txt"), "код 678-90\n");

        // Маска `*.log` — глоб, а выражение — только по содержимому.
        let query = SearchQuery::new(&dir, "*.log").with_regex(r"\d{3}-\d{2}");
        let report = search(&query, &NeverCancel);
        assert_eq!(report.count(), 1, "маска отсекла .txt: {:?}", report.hits);
        assert_eq!(report.hits[0].line, Some(1), "123-45, а не 12-345");
        assert!(report.pattern_error.is_none());

        // Тот же шаблон подстрокой — это буквы `\d`, а не цифры: попаданий нет,
        // и это доказывает, что режим действительно переключается, а не игнорируется.
        let plain = SearchQuery::new(&dir, "*.log").with_content(r"\d{3}-\d{2}");
        assert_eq!(search(&plain, &NeverCancel).count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_regex_stops_the_search_with_a_reason_not_an_empty_list() {
        let dir = work_dir("regex-broken");
        write(&dir.join("a.log"), "что угодно\n");
        let query = SearchQuery::new(&dir, "*.log").with_regex("(незакрытая");
        let report = search(&query, &NeverCancel);
        assert_eq!(report.count(), 0);
        assert!(
            report.pattern_error.is_some(),
            "пустой список без причины читался бы как «ничего нет»"
        );
        assert!(
            report.summary().contains("поиск не выполнен"),
            "итог говорит, что поиск не выполнялся: {}",
            report.summary()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_query_keeps_the_regex_mode_and_old_files_read_as_substring() {
        let dir = work_dir("regex-saved");
        let query = SearchQuery::new(&dir, "*.log").with_regex(r"\d+");
        let saved = SavedQuery::from_query("номера", &query, &dir);
        assert!(saved.regex, "режим сохранён");
        assert_eq!(saved.to_query(&dir).regex, true, "и восстановлен");

        // Файл, сохранённый до: поля `regex` нет — значит подстрока, и это не ошибка.
        let old = r#"{"version":1,"queries":[{"name":"старый","mask":"*.rs","content":"fn","shallow":false,"root":{"kind":"panel"}}]}"#;
        let parsed = parse_queries(old).expect("старый файл читается");
        assert_eq!(parsed.len(), 1);
        assert!(!parsed[0].regex, "без поля — подстрока, как было");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_search_reports_the_line_and_its_text() {
        let dir = work_dir("content");
        write(
            &dir.join("a.log"),
            "строка раз\nОШИБКА: сломалось\nстрока три\n",
        );
        write(&dir.join("b.log"), "всё хорошо\n");

        let query = SearchQuery::new(&dir, "*.log").with_content("ошибка");
        let report = search(&query, &NeverCancel);
        assert_eq!(report.count(), 1, "{:?}", report.hits);
        let hit = &report.hits[0];
        assert_eq!(hit.line, Some(2), "номер строки с единицы");
        assert_eq!(hit.text.as_deref(), Some("ОШИБКА: сломалось"));
        assert!(hit.line_text().contains(":2: "), "{}", hit.line_text());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_limit_stops_the_walk_and_says_so() {
        let dir = work_dir("limit");
        for index in 0..20 {
            write(&dir.join(format!("file{index}.txt")), "x");
        }
        let mut query = SearchQuery::new(&dir, "*.txt");
        query.limit = 5;
        let report = search(&query, &NeverCancel);
        assert_eq!(report.count(), 5);
        assert_eq!(report.limit, 5);
        assert!(report.truncated, "предел виден в отчёте");
        assert!(
            report.summary().contains("предел 5"),
            "{}",
            report.summary()
        );
        assert!(!report.summary().contains(&format!("предел {LIMIT}")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zero_limit_is_reported_without_claiming_a_search_ran() {
        let dir = work_dir("zero-limit");
        write(&dir.join("a.txt"), "x");
        let mut query = SearchQuery::new(&dir, "*.txt");
        query.limit = 0;
        let report = search(&query, &NeverCancel);
        assert_eq!(report.limit, 0);
        assert!(report.hits.is_empty());
        assert!(report.truncated);
        assert!(report.summary().contains("предел 0: поиск не запускался"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_walk_returns_what_it_managed_to_see() {
        let dir = work_dir("cancel");
        for index in 0..300 {
            write(&dir.join(format!("f{index}.txt")), "x");
        }
        // Отмена после первой проверки: часть обхода уже случилась.
        let control = CancelAfter(std::sync::atomic::AtomicUsize::new(0));
        let report = search(&SearchQuery::new(&dir, "*.txt"), &control);
        assert!(report.cancelled, "отмена видна в отчёте");
        assert!(report.count() < 300, "обход не дошёл до конца");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_stops_at_the_walk_budget_and_distinguishes_it_from_hit_limit() {
        let dir = work_dir("walk-budget");
        for index in 0..8 {
            write(&dir.join(format!("f{index}.bin")), "x");
        }
        let budgets = SearchBudgets {
            scanned: 3,
            ..SearchBudgets::default()
        };
        let report = search_with_budgets(&SearchQuery::new(&dir, "*.txt"), &NeverCancel, budgets);
        assert_eq!(report.scanned, 3);
        assert!(report.budget_exhausted);
        assert!(!report.truncated, "это не предел совпадений");
        assert!(report.summary().contains("бюджет обхода"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_at_exactly_the_hit_limit_is_not_truncated() {
        // Ровно `limit` совпадений — результат полный: усечение доказывает
        // только следующее совпадение, которого здесь нет.
        let dir = work_dir("exact-limit");
        for index in 0..3 {
            write(&dir.join(format!("f{index}.txt")), "needle\n");
        }
        let mut query = SearchQuery::new(&dir, "*.txt");
        query.limit = 3;
        let report = search_with_budgets(&query, &NeverCancel, SearchBudgets::default());
        assert_eq!(report.hits.len(), 3);
        assert!(!report.truncated, "ровно лимит — не усечение: {report:?}");
        assert!(!report.budget_exhausted);

        // limit+1 совпадения: следующее существует — усечение честное.
        write(&dir.join("f3.txt"), "needle\n");
        let report = search_with_budgets(&query, &NeverCancel, SearchBudgets::default());
        assert_eq!(report.hits.len(), 3);
        assert!(report.truncated, "есть следующее совпадение: {report:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_limits_directory_queue_and_reports_omitted_subtrees() {
        let dir = work_dir("directory-budget");
        for index in 0..4 {
            std::fs::create_dir(dir.join(format!("d{index}"))).expect("subdirectory");
        }
        let budgets = SearchBudgets {
            directories: 2,
            ..SearchBudgets::default()
        };
        let report = search_with_budgets(&SearchQuery::new(&dir, "*.txt"), &NeverCancel, budgets);
        assert_eq!(report.directories_omitted, 3);
        assert!(report.budget_exhausted);
        assert!(report.count() == 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_caps_diagnostic_details_but_counts_omitted_errors() {
        let mut report = SearchReport::default();
        for index in 0..4 {
            record_search_failure(
                &mut report,
                PathBuf::from(format!("p{index}")),
                "bad".into(),
                1,
            );
        }
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed_omitted, 3);
        assert_eq!(report.failed_count(), 4);
        assert!(report.summary().contains("подробностей показано 1"));
    }

    #[test]
    fn search_bounds_the_retained_result_bytes() {
        let dir = work_dir("result-budget");
        write(&dir.join("a.txt"), "x");
        let budgets = SearchBudgets {
            result_bytes: 1,
            ..SearchBudgets::default()
        };
        let report = search_with_budgets(&SearchQuery::new(&dir, "*.txt"), &NeverCancel, budgets);
        assert!(report.hits.is_empty());
        assert!(report.budget_exhausted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_search_checks_cancellation_between_read_chunks() {
        let dir = work_dir("content-cancel-chunks");
        write(&dir.join("big.txt"), &"x".repeat(200_000));
        let query = SearchQuery::new(&dir, "*.txt").with_content("needle");
        let control = CancelAfter(std::sync::atomic::AtomicUsize::new(0));
        let report = search(&query, &control);
        assert!(report.cancelled);
        assert!(report.hits.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hidden_entries_are_skipped_unless_asked() {
        let dir = work_dir("hidden");
        write(&dir.join(".secret.txt"), "x");
        write(&dir.join("open.txt"), "x");
        write(&dir.join(".git").join("config.txt"), "x");

        let report = search(&SearchQuery::new(&dir, "*.txt"), &NeverCancel);
        assert_eq!(report.count(), 1, "{:?}", report.hits);

        let mut query = SearchQuery::new(&dir, "*.txt");
        query.skip_hidden = false;
        let report = search(&query, &NeverCancel);
        assert_eq!(report.count(), 3, "{:?}", report.hits);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_directory_is_not_followed() {
        let dir = work_dir("symlink");
        write(&dir.join("real").join("inside.txt"), "x");
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).expect("симлинк");

        // Ссылка не уводит обход: файл находится один раз — через настоящий каталог.
        let report = search(&SearchQuery::new(&dir, "*.txt"), &NeverCancel);
        assert_eq!(report.count(), 1, "{:?}", report.hits);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_that_cannot_be_read_is_reported_not_hidden() {
        let dir = work_dir("missing-root");
        let report = search(&SearchQuery::new(dir.join("nope"), "*.txt"), &NeverCancel);
        assert_eq!(report.count(), 0);
        assert_eq!(report.failed.len(), 1, "отказ каталога виден: {report:?}");
        assert!(
            report
                .lines()
                .iter()
                .any(|line| line.contains("не найдено") || line.contains("нет доступа"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
