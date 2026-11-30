# Задание по решённым долгам (после согласования с пользователем)

Решения зафиксированы:

| Вопрос | Решение |
|---|---|
| Системный буфер | **трейт + `arboard`** под фичей; для тестов — пустая реализация |
| pty / терминал | **pty не делать**; добавить «Открыть терминал здесь» (системный терминал в каталоге панели) |
| Поиск файлов `Alt+F7` | **делать**: маска + подкаталоги + опция «искать в содержимом» |
| Синхронизация каталогов | **пока оставить `✗`** — ждём инструмент пользователя |

Общие правила работ: каждое умение = модель (`tn-core`/`tn-fs`) → команда (`command.rs` + `id`) →
пункт меню (`menu.rs`) → клавиша (`keys.rs`) → обработчик (`tn-shell`) → тест → протокол
(`tn-tui`) → документация. Ни один пункт не считается сделанным без
`cargo check -p tn-app --features gui` и `cargo test`.

---

## Блок 1. Системный буфер (закрывает 10 `✗` в «Инструментах»)

### 1.1 Шов в модели

Новый файл `crates/tn-core/src/clipboard.rs`:

```rust
pub trait SystemClipboard {
    fn set_text(&mut self, text: &str) -> bool;   // false — платформа не дала
    fn get_text(&self) -> Option<String>;
}
pub struct NullClipboard;            // ничего не делает, честно отвечает false/None
pub struct MemoryClipboard { ... }   // для тестов: запоминает последний текст
```
Экспорт в `crates/tn-core/src/lib.rs`. Никаких платформенных зависимостей здесь.

### 1.2 Платформенная реализация

Новый крейт `crates/tn-platform` (в `Cargo.toml` воркспейса, в `default-members` не входит):

- `src/clipboard.rs` — `ArboardClipboard` поверх `arboard = "3"` (только под фичей `system`);
- `src/terminal.rs` — `pub fn open_terminal(dir: &Path) -> Result<(), String>`;
  Windows: сначала `wt.exe -d <dir>`, если нет — `cmd.exe /C start "" cmd /K cd /d <dir>`;
  Unix: `$TERMINAL`, иначе `x-terminal-emulator`, иначе `xterm`;
- фича `system = ["dep:arboard"]`, по умолчанию выключена (тесты её не тянут).

`crates/tn-app/Cargo.toml`: `tn-platform = { path = "../tn-platform", features = ["system"] }`.
В `crates/tn-app/src/main.rs` — инжекция: `Shell::with_clipboard(Box::new(ArboardClipboard::default()))`.

### 1.3 Десять команд (ровно те подписи, что сейчас `✗`)

Файлы: `crates/tn-core/src/command.rs` (варианты + `id()`), `crates/tn-core/src/menu.rs`
(заменить `MenuEntry::Missing` на `MenuEntry::Item`), `crates/tn-shell/src/lib.rs` (реализация),
`crates/tn-ui/src/windows.rs` не трогать.

| Подпись | `id` | Что кладёт в буфер |
|---|---|---|
| Копировать имена файлов в буфер | `clipboard_names` | имена отмеченных (или под курсором), по одному в строке |
| Копировать имена файлов с путями | `clipboard_names_paths` | `имя<TAB>полный путь` |
| Копировать имена файлов с UNC-путями | `clipboard_names_unc` | то же, путь в виде `\\?\C:\...` |
| Копировать в буфер путь источника | `clipboard_source_path` | каталог активной панели |
| Копировать в буфер путь получателя | `clipboard_target_path` | каталог второй панели |
| Сохранить содержимое всех колонок в файл (Юникод) | `columns_save_unicode` | файл `tn-columns.txt`, `\n`, UTF-8 |
| Сохранить содержимое всех колонок в файл (ANSI) | `columns_save_ansi` | `\r\n`, только ASCII, не-ASCII → `?` |
| Копировать содержимое всех колонок | `columns_copy` | строки вида `имя<TAB>размер<TAB>дата` |
| Копировать все колонки (полные пути) | `columns_copy_full` | путь вместо имени |
| Копировать все колонки (UNC-пути) | `columns_copy_unc` | путь в `\\?\`-виде |

`UNC` на Unix = обычный путь (тест так и проверяет: `cfg!(windows)`).

### 1.4 Клавиши, тесты, протокол, доки

- `keys.rs`: без клавиш (в TC они только в меню) — проверить тестом
  `every_command_is_either_in_the_menu_or_explained`.
- `crates/tn-shell/src/lib.rs`, тесты с `MemoryClipboard`:
  - имена идут по одному в строке, отмеченное важнее курсора;
  - `clipboard_target_path` — каталог второй панели, а не активной;
  - ANSI-файл не содержит байтов >127 и содержит `\r\n`;
  - без системного буфера (`NullClipboard`) команда честно отвечает `Outcome::Error("no-clipboard")`.
- Протокол `crates/tn-tui/src/main.rs`: `clipboard text` — показать текст буфера;
  в `state` — `"clipboard_text": "…"` (null, если нет).
- `docs/HEADLESS.md` — новые команды; `docs/KEYS.md` §7a — таблица «что кладёт».

---

## Блок 2. «Открыть терминал здесь» (pty не делаем)

1. `crates/tn-core/src/command.rs`: `TerminalHere`, `id = "terminal_here"`, в `Command::ALL`.
2. `crates/tn-core/src/menu.rs`: в «Инструменты» рядом с командной строкой
   `MenuEntry::Item(Command::TerminalHere)` с подписью «Открыть терминал здесь».
3. `crates/tn-shell/src/lib.rs`: трейт-шов, чтобы тест не запускал окна:
   ```rust
   pub trait TerminalLauncher { fn open(&self, dir: &Path) -> Result<(), String>; }
   ```
   `Shell::with_terminal(Box<dyn TerminalLauncher>)`; по умолчанию — реализация, отвечающая
   `Outcome::Error("no-terminal")`. Платформенная — в `tn-platform/src/terminal.rs`.
4. Тест: с фейковым launcher'ом — `Done` и передан **каталог активной панели**; с пустым — `no-terminal`.
5. Доки: `docs/KEYS.md` §7c-бис — строка «Терминал здесь: запускает системный терминал в
   каталоге панели; командная строка (Ctrl+Enter) — это не терминал, pty у нас нет».

---

## Блок 3. Поиск файлов `Alt+F7` (закрывает `✗` «Поиск файлов…»)

### 3.1 Модель — новый файл `crates/tn-fs/src/search.rs`

```rust
pub struct SearchQuery {
    pub root: PathBuf,
    pub mask: String,        // маска TC: `*.rs;*.toml`, пустая — всё
    pub subdirs: bool,       // обходить вглубь
    pub content: Option<String>, // искать подстроку в содержимом (регистр не важен)
    pub limit: usize,        // по умолчанию 10_000
    pub skip_hidden: bool,
}
pub struct SearchHit { pub path: PathBuf, pub size: u64, pub line: Option<usize>, pub text: Option<String> }
pub struct SearchReport { pub hits: Vec<SearchHit>, pub scanned: usize, pub truncated: bool, pub cancelled: bool }

pub fn search(query: &SearchQuery, cancel: &AtomicBool) -> Result<SearchReport, FsError>;
```
- маска — через существующий `tn_core::filter::glob` (`tn-fs` уже зависит от `tn-core`);
- обход — свой стек каталогов (не `walkdir`), с проверкой `cancel` каждые 128 записей;
- файлы содержимого читать только если `content` задан, и только до 1 МБ на файл;
- символические ссылки не разворачивать (защита от циклов, как в `scan_branch`);
- `truncated = true`, когда упёрлись в `limit`.

Тесты (`#[cfg(test)]` в том же файле): маска находит нужное и не находит чужое; `subdirs = false`
не заходит вглубь; `content` возвращает номер строки и сам текст; `limit` даёт `truncated`;
`cancel` останавливает обход раньше конца (выставить флаг из другого потока после первого хита).

### 3.2 Команда, диалог, фон

- `tn-core`: `Command::SearchFiles` (`id = "search_files"`), пункт «Поиск файлов…» вместо `✗`,
  клавиша `alt-f7` в `keys.rs`.
- `tn-core/src/dialog.rs`: `DialogKind::Search` — форма из трёх полей: «маска», «искать в содержимом»,
  чекбокс «с подкаталогами» (по умолчанию включён), плюс причина не искать в корне диска.
- `tn-shell`: запуск через существующую очередь задач (`jobs`), прогресс — `scanned` в статусе;
  `Esc` ставит `cancel`; результат — `Dialog::pick` со строками `путь (строка N)`;
  `Enter` в списке — навигация в каталог файла и курсор на нём.
  Явное правило: поиск **не** меняет панель до `Enter`.

### 3.3 Протокол и доки

- `tn-tui`: `search <маска>`, `search content <текст>`, `search next`, `search close`,
  `search cancel`, в `state` — `"search":{"query":"…","hits":N,"scanned":M,"truncated":false}`.
- `docs/KEYS.md` — раздел про `Alt+F7` и что он не умеет (нет regex, нет индекса, предел 10 000).
- `scripts/smoke.sh` — три проверки: маска находит файл; без подкаталогов не находит; отмена отвечает.

---

## Блок 4. Инфраструктура (10 минут, но спасает от «не собирается»)

1. `scripts/gate.sh`: `cargo check -p tn-app --features gui`, `cargo clippy -q -p tn-ui --features gui`,
   `cargo test`, `cargo clippy -q --all-targets`, `scripts/smoke.sh`; ненулевой код при любом провале.
2. `AGENTS.md` §1а: «пункт считается сделанным только после `gate.sh`».
3. CI: матрица `ubuntu-latest` + `windows-latest`, шаги — те же, что в `gate.sh` (без GUI: окна в CI не
   запускаем, только `check`).

---

## Что осталось после этих трёх блоков

- Окна просмотра/правки: поиск в шапке, ANSI, `uniform_list`, картинка карточкой, команды правки
  (`Ctrl+G`, только чтение, отступы, к скобке, перечитать, «Сохранить как…»), панель HEX с прокруткой.
- Меню: «Дерево каталогов» (2 `✗`), «Выделить/Снять группу файлов|папок» (2 `✗`), «Содержание» `F1` и
  «Горячие клавиши» (2 `✗`), «Перейти в корень заблокированной вкладки» (1 `✗`).
- Синхронизация каталогов — ждём инструмент пользователя (передатчик путей готовим тогда же).
- Не делать: архивы, эскизы, MIME/UUE/yEnc, печать, комментарии, наборы колонок, стиль, pty.
