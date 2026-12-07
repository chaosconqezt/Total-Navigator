//! Двери снимка каталога: снять, сравнить, посмотреть.
//!
//! Работа идёт в очереди задач, а не здесь: обход дерева в потоке окна — ввод-вывод не на
//! своём месте (I24), а снимок большого каталога это ровно такой обход. Двери только ставят
//! задачу и отдают готовые данные — те же правила, что у сравнения каталогов и дубликатов.
//!
//! ## Имя снимка
//!
//! Имя задаёт человек. Пустое — «снять под ближайшим свободным»: `снимок`, `снимок-2`…
//! Отдельная команда «переименовать» не нужна: снимков немного, и они живут в одном каталоге.

use std::path::{Path, PathBuf};

use tn_fs::dirsnapshot;

use crate::jobs::ReportWork;
use crate::{Outcome, Shell};

impl Shell {
    /// Каталог для снимка: каталог активной панели.
    fn dirsnapshot_root(&self) -> PathBuf {
        self.pane(self.active).location().to_path_buf()
    }

    /// Ближайшее свободное имя: `снимок`, `снимок-2`, … Имя каталога — только для читаемости.
    ///
    /// Проверка «свободно ли» смотрит на файл: гонки здесь быть не может, потому что съёмка
    /// идёт в очереди, а имя выбирает поток интерфейса до постановки задачи.
    pub fn dirsnapshot_free_name(&self, base: &str) -> Result<String, tn_fs::error::FsError> {
        let base = if base.trim().is_empty() {
            self.dirsnapshot_base_name()
        } else {
            base.trim().to_string()
        };
        if !dirsnapshot::snapshot_path(&base)?.exists() {
            return Ok(base);
        }
        for index in 2..1000 {
            let candidate = format!("{base}-{index}");
            if !dirsnapshot::snapshot_path(&candidate)?.exists() {
                return Ok(candidate);
            }
        }
        Err(tn_fs::error::FsError::Io {
            path: None,
            message: format!("свободных имён снимков для «{base}» больше нет"),
        })
    }

    /// Имя по умолчанию — имя каталога: «снимок Downloads» читается, «снимок» — нет.
    fn dirsnapshot_base_name(&self) -> String {
        self.dirsnapshot_root()
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "снимок".to_string())
    }

    /// Снять снимок каталога активной панели и записать его.
    ///
    /// `name` пустое — имя по умолчанию с ближайшим свободным номером. Существующий снимок
    /// **не перезаписывается молча**: это отдельное действие (`dirsnapshot_save_as`), потому что
    /// перезапись стирает ту самую точку отсчёта, ради которой снимок и снимали.
    pub fn dirsnapshot_take(&mut self, name: &str) -> Outcome {
        let root = self.dirsnapshot_root();
        let name = match self.dirsnapshot_free_name(name) {
            Ok(name) => name,
            Err(error) => return Outcome::Error(format!("каталог снимков недоступен: {error}")),
        };
        let id = self.jobs.enqueue_report(
            "snapshot-take",
            vec![root.clone()],
            ReportWork::Snapshot {
                root,
                name,
                compare: false,
                verify_content: false,
                save: true,
                overwrite: false,
            },
        );
        Outcome::Queued(id)
    }

    /// Перезаписать названный снимок — явное действие, не побочный эффект съёмки.
    pub fn dirsnapshot_overwrite(&mut self, name: &str) -> Outcome {
        if name.trim().is_empty() {
            return Outcome::Error("need-name: dirsnapshot overwrite <имя>".to_string());
        }
        let root = self.dirsnapshot_root();
        let id = self.jobs.enqueue_report(
            "snapshot-take",
            vec![root.clone()],
            ReportWork::Snapshot {
                root,
                name: name.trim().to_string(),
                compare: false,
                verify_content: false,
                save: true,
                overwrite: true,
            },
        );
        Outcome::Queued(id)
    }

    /// Сравнить каталог активной панели с сохранённым снимком.
    ///
    /// `verify` — сверять содержимое у файлов, совпавших по размеру и времени. Опция, а не
    /// умолчание: по содержимому сравнение читает оба дерева целиком.
    pub fn dirsnapshot_compare(&mut self, name: &str, verify: bool) -> Outcome {
        let name = match self.dirsnapshot_pick_name(name) {
            Some(name) => name,
            None => {
                return Outcome::Error("no-snapshot: сначала снимите снимок".to_string());
            }
        };
        let root = self.dirsnapshot_root();
        let id = self.jobs.enqueue_report(
            "snapshot-compare",
            vec![root.clone()],
            ReportWork::Snapshot {
                root,
                name,
                compare: true,
                verify_content: verify,
                save: false,
                overwrite: false,
            },
        );
        Outcome::Queued(id)
    }

    /// Пустое имя при сравнении — последний снимок **этого каталога**, если он есть, иначе
    /// единственный снимок, иначе отказ: угадывать между двумя снимками нельзя.
    fn dirsnapshot_pick_name(&self, name: &str) -> Option<String> {
        let name = name.trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
        let root = self.dirsnapshot_root();
        if let Some(last) = &self.dirsnapshot_last
            && last.root == root
        {
            return Some(last.name.clone());
        }
        // Неполный список угадывать нельзя: при ошибке чтения каталога выбора нет.
        let names = self.dirsnapshot_names().ok()?;
        match names.len() {
            0 => None,
            1 => Some(names[0].clone()),
            _ => None,
        }
    }

    /// Имена сохранённых снимков — по файлам в каталоге снимков. Ошибка чтения
    /// каталога или отдельной записи — `Err`, а не частичный список под видом полного.
    pub fn dirsnapshot_names(&self) -> Result<Vec<String>, String> {
        let dir = dirsnapshot::snapshots_dir().map_err(|error| error.to_string())?;
        let reader = std::fs::read_dir(&dir).map_err(|error| error.to_string())?;
        let mut names: Vec<String> = Vec::new();
        for entry in reader {
            let entry = entry.map_err(|error| {
                format!("список снимков неполон: часть каталога не прочиталась ({error})")
            })?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "json")
                && let Some(stem) = path.file_stem()
            {
                names.push(stem.to_string_lossy().into_owned());
            }
        }
        names.sort();
        Ok(names)
    }

    /// Список снимков строкой — для `state` и двери без аргумента.
    pub fn dirsnapshot_list(&self) -> String {
        match self.dirsnapshot_names() {
            Ok(names) if names.is_empty() => match dirsnapshot::snapshots_dir() {
                Ok(dir) => format!("снимков нет (каталог: {})", dir.display()),
                Err(error) => format!("каталог снимков недоступен: {error}"),
            },
            Ok(names) => names.join(", "),
            Err(error) => error,
        }
    }

    /// Последний отчёт сравнения — для окна и `state`. `None` — сравнивать ещё не пробовали.
    pub fn dirsnapshot_report(&self) -> Option<(String, &tn_fs::dirsnapshot::DiffReport)> {
        self.dirsnapshot_diff
            .as_ref()
            .map(|(name, diff)| (name.clone(), diff))
    }

    /// Последний снятый снимок — имя, каталог, записан ли.
    pub fn dirsnapshot_last_taken(&self) -> Option<&crate::jobs::DirSnapshotDone> {
        self.dirsnapshot_last.as_ref()
    }

    /// Закрыть отчёт сравнения: он жил до этого вызова.
    pub fn dirsnapshot_report_close(&mut self) -> Outcome {
        self.dirsnapshot_diff = None;
        Outcome::Done
    }

    /// Удалить сохранённый снимок. Файл в каталоге настроек, не данные человека, поэтому
    /// без подтверждения — как удаление сохранённого запроса.
    pub fn dirsnapshot_delete(&mut self, name: &str) -> Outcome {
        let name = name.trim();
        if name.is_empty() {
            return Outcome::Error("need-name: dirsnapshot delete <имя>".to_string());
        }
        let path = match dirsnapshot::snapshot_path(name) {
            Ok(path) => path,
            Err(error) => {
                return Outcome::Error(format!("каталог снимков недоступен: {error}"));
            }
        };
        match std::fs::remove_file(&path) {
            Ok(()) => Outcome::Done,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Outcome::Error(format!("no-snapshot: {name}"))
            }
            Err(error) => Outcome::Error(format!("снимок не удалён: {error}")),
        }
    }

    /// Каталог снимков — дверь `state` показывает, где они лежат.
    pub fn dirsnapshot_dir_text(&self) -> String {
        match dirsnapshot::snapshots_dir() {
            Ok(dir) => dir.display().to_string(),
            Err(error) => format!("недоступно: {error}"),
        }
    }

    /// Есть ли снимок с таким именем.
    pub fn dirsnapshot_exists(&self, name: &str) -> Result<bool, tn_fs::error::FsError> {
        Ok(dirsnapshot::snapshot_path(name)?.exists())
    }

    /// Сравнить **названный** каталог с названным снимком — дверь для агента.
    pub fn dirsnapshot_compare_at(&mut self, root: &Path, name: &str, verify: bool) -> Outcome {
        if name.trim().is_empty() {
            return Outcome::Error("need-name: dirsnapshot compare <имя>".to_string());
        }
        let id = self.jobs.enqueue_report(
            "snapshot-compare",
            vec![root.to_path_buf()],
            ReportWork::Snapshot {
                root: root.to_path_buf(),
                name: name.trim().to_string(),
                compare: true,
                verify_content: verify,
                save: false,
                overwrite: false,
            },
        );
        Outcome::Queued(id)
    }

    /// Снять снимок названного каталога под названным именем — дверь для агента.
    pub fn dirsnapshot_take_at(&mut self, root: &Path, name: &str) -> Outcome {
        let name = name.trim();
        if name.is_empty() {
            return Outcome::Error("need-name: snapshot at <каталог> <имя>".to_string());
        }
        if dirsnapshot::snapshot_path(name).is_ok_and(|path| path.exists()) {
            return Outcome::Error(format!("snapshot-exists: {name}"));
        }
        let id = self.jobs.enqueue_report(
            "snapshot-take",
            vec![root.to_path_buf()],
            ReportWork::Snapshot {
                root: root.to_path_buf(),
                name: name.to_string(),
                compare: false,
                verify_content: false,
                save: true,
                overwrite: false,
            },
        );
        Outcome::Queued(id)
    }

    /// **Вход из окна**: снять снимок и сравнить с прошлым — одна клавиша.
    ///
    /// Девять дверей `snapshot` были первыми (I16), а из окна не было ни одной: отчёт
    /// рисовался, но открыть его было нечем. Правило у клавиши простое и без меню настроек:
    ///
    /// * снимка этого каталога ещё нет — каталог снимается (имя выбирается свободное);
    /// * снимок есть — просходит сравнение с последним, и его отчёт открывается окном.
    ///
    /// Поэтому первое нажатие запоминает, второе показывает изменения, третье — изменения
    /// с момента второго. Это тот же путь, что у дверей `snapshot take` и `snapshot
    /// compare`: `search_run`-подобного второго механизма нет, только постановка задачи.
    pub fn dir_snapshot(&mut self) -> Outcome {
        let root = self.dirsnapshot_root();
        let known = self
            .dirsnapshot_last
            .as_ref()
            .is_some_and(|last| last.root == root);
        if known {
            return self.dirsnapshot_compare("", false);
        }
        // Имя есть в каталоге снимков, но последнего снятого в этой сессии нет: сравнение
        // с чужим снимком — это дверь `snapshot compare <имя>`, а не клавиша «снять/сравнить».
        self.dirsnapshot_take("")
    }

    /// Подпись клавиши для окна и меню: что сделает нажатие прямо сейчас.
    ///
    /// Меню окна берёт подпись отсюда, чтобы пункт не обещал «снять», когда нажмёт «сравнить»:
    /// одно состояние, без второй копии.
    pub fn dir_snapshot_title(&self) -> &'static str {
        let root = self.dirsnapshot_root();
        if self
            .dirsnapshot_last
            .as_ref()
            .is_some_and(|last| last.root == root)
        {
            "Сравнить со снимком"
        } else {
            "Снять снимок каталога"
        }
    }

    /// Есть ли снимок этого каталога — для подписи с `✓`, как у переключателей меню окна.
    pub fn dir_snapshot_ready(&self) -> bool {
        let root = self.dirsnapshot_root();
        self.dirsnapshot_last
            .as_ref()
            .is_some_and(|last| last.root == root)
    }
}
