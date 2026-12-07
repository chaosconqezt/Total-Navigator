//! Диалоги как данные: имя, маска, подтверждение, конфликт.
//! Модель здесь, отрисовка — в рендере. Пока диалог открыт, он забирает ввод (I20): `type`
//! идёт в поле, `Enter` — «Ок»/«Да», `Escape` — отмена. Операцию диалог не выполняет сам:
//! он возвращает выбор, исполняет оболочка.

/// Поля формы массового переименования: подписи в порядке ввода.
pub const RENAME_FIELD_LABELS: [&str; 5] = ["Префикс", "Суффикс", "Найти", "Заменить", "Счётчик"];

/// Поля формы замены в правке (`Ctrl+Shift+F`): что ищем и на что меняем.
pub const REPLACE_FIELD_LABELS: [&str; 2] = ["Найти", "Заменить на"];
/// Подписи полей окна замены по выражению: режим назван в самой подписи.
pub const REPLACE_REGEX_FIELD_LABELS: [&str; 2] = ["Выражение", "Заменить на ($1, ${имя})"];

/// Поля формы поиска файлов (`Alt+F7`): маска, текст в содержимом, подкаталоги, режим.
///
/// Четвёртое поле — режим шаблона; дверь `search regex on|off` ставит то же
/// значение. Поле живёт в модели, поэтому окно и TUI показывают одно и то же — рендер про него
/// не знает.
pub const SEARCH_FIELD_LABELS: [&str; 4] = [
    "Маска (*.rs;*.toml)",
    "Текст в содержимом (пусто — только по маске)",
    "С подкаталогами (да/нет)",
    "Шаблон — выражение (да/нет)",
];

/// Что делает диалог имени.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameAction {
    CreateDir,
    CreateFile,
    Rename,
    /// Имя сохранённого запроса: «Сохранить запрос как…».
    QuerySave,
    /// Новое имя существующего запроса — запрос не файл, спрашивается только имя.
    QueryRename,
}

/// Что делает диалог маски.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskAction {
    Mark,
    Unmark,
}

/// Что подтверждаем.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    TrashDelete,
    PermanentDelete,
    /// Закрытие правки `F4` с несохранёнными изменениями: «Сохранить?».
    EditorSave,
    /// Запись поверх файла, изменённого снаружи: «Заменить?».
    EditorOverwrite,
    /// `F5` при несохранённой правке: «Перечитать с диска и потерять правку?».
    EditorReload,
    /// Запись файла, у которого концы строк разные: привести к LF или писать как было (`F4-17`).
    EditorMixedEol,
    /// На целевом томе свободно меньше байт, чем объём копируемых элементов: «Продолжить?».
    LowSpace,
    /// Убрать временные файлы прерванной операции: список показан заранее, удаление —
    /// только по явному «да».
    RecoveryClean,
    /// Скрыть запись отчёта, не утверждая, что операция завершилась.
    RecoveryDismiss,
    /// Заменить сохранённый запрос с тем же именем «тихо перезаписал» — нет.
    QueryReplace,
    /// Сборка файла из частей: вопрос называет собранный файл до записи.
    JoinFiles,
    /// Возврат записи корзины на место: вопрос называет исходный путь до перемещения.
    TrashRestore,
    /// Вставка из буфера (`Ctrl+V`): вопрос называет источники и каталог назначения.
    /// Свой конструктор (`Dialog::paste`): назначение живёт в `context`.
    Paste,
    /// Создание ярлыка: вопрос называет будущий ярлык и его цель.
    /// Свой конструктор (`Dialog::shortcut`): каталог назначения живёт в `context`.
    Shortcut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Name(NameAction),
    Mask(MaskAction),
    Confirm(ConfirmAction),
    Conflict,
    /// Быстрый фильтр: текст применяется к списку сразу, как его набирают (`KEYS.md` §6).
    Filter,
    /// Массовое переименование: форма из пяти полей (префикс, суффикс, найти, заменить, счётчик)
    /// и превью под ней, которое пересчитывается на каждый набор.
    MassRename,
    /// HEX-цвет в редакторе: замена всех вхождений одного цвета другим.
    /// В первой версии цвет выбирали пикером, но пикер gpui-kit живёт в отдельном всплывающем
    /// окне, которого у нас нет; диалог делает то же действие и проверяется протоколом.
    ColorReplace,
    /// Отчёт: суммы, итог сравнения, проверка — только чтение, одна кнопка «Ок».
    Report,
    /// Отчёт об успешной записи редактора: после «Ок» продолжить отложенное намерение.
    EditorSaveWarning,
    /// Разбиение файла: одно поле — размер части.
    Split,
    /// Права доступа: одно поле — `rwxr-xr-x` или `755`.
    Attributes,
    /// Поиск файлов (`Alt+F7`): форма из трёх полей — маска, текст в содержимом,
    /// «с подкаталогами». Итог приходит отдельным списком (`Pick`).
    Search,
    /// Список с выбором: история, избранное, диски, цепочки навигации. Пункты лежат в `fields`
    /// (строки), курсор — в `pick`; поле ввода при этом не активно (`has_input` — ложь).
    Pick,
    /// Путь в заголовке панели: одна строка текста, `Enter` ведёт панель туда.
    Path,
    /// Свойства элемента: таблица `свойство / значение` и кнопка «Применить».
    /// Строки собирает оболочка, диалог их держит и возвращает тронутые, а запись делает оболочка
    /// через `tn-fs`: одно окно на показ и на правку атрибутов и дат.
    Properties,
    /// Поиск по открытому тексту (`Ctrl+F` в просмотре и правке): одно поле —
    /// запрос. `Enter` находит первое совпадение; дальше по совпадениям ходят
    /// `n`/`Shift+N` в просмотре и `F3`/`Shift+F3` в правке (там `n` печатается).
    FindText,
    /// Переход к строке (`Ctrl+G`): одно поле — номер строки с единицы.
    GotoLine,
    /// «Сохранить как…» в просмотре (`Файл → Сохранить как…`): одно поле — путь нового файла.
    SaveViewAs,
    /// «Сохранить как…» в правке: буфер пишется в новый путь, окно продолжает смотреть на него.
    SaveEditorAs,
    OpenEditorPath,
    /// Замена в правке (`Ctrl+Shift+F`): форма из двух полей. `Enter` — заменить
    /// все вхождения одной записью отмены, как в HEX-палитре.
    ReplaceText,
    /// Копирование (`F5`) или перемещение (`F6`): назначение и политика конфликтов.
    Transfer { moving: bool },
    /// Оглавление документа (`Ctrl+J` в просмотре): заголовки списком.
    /// Не поле и не форма: пункты лежат в `fields`, стрелки ходят по строкам как у списка (`Pick`),
    /// `Enter` ведёт окно к выбранному заголовку. Заголовки приходят из разбора (`markdown::outline`),
    /// поэтому текст в списке — уже без решёток и маркеров.
    Outline,
    /// Список сравнения источника с назначением (FM-107): строки лежат в
    /// `compare_lines`, курсор — общий `row_cursor`, отметки переключает `Space`.
    /// Кнопки: «Копировать выбранное» и «Отмена» (назад в диалог передачи).
    CompareTransfer,
}

impl DialogKind {
    /// Модален ли вид: вопрос, который что-то теряет (`Confirm`, конфликт перезаписи),
    /// забирает клавиши всегда; инструмент — только когда он в фокусе, иначе клавиши
    /// идут окну под ним, а сам он остаётся открытым.
    pub fn is_modal(&self) -> bool {
        matches!(self, DialogKind::Confirm(_) | DialogKind::Conflict)
    }

    /// Отдельное окно ОС (шаг 3 FM-095): немодальный инструмент, которому не место
    /// слоем в чужом окне. Inline-вводы (`Filter`, `FindText`, `GotoLine`) остаются
    /// слоями своих окон: они печатаются в панель/окно под ними и реагируют на
    /// каждый символ.
    pub fn is_tool_window(&self) -> bool {
        !self.is_modal()
            && !matches!(
                self,
                DialogKind::Filter | DialogKind::FindText | DialogKind::GotoLine
            )
    }
}

/// Кнопка диалога. Один и тот же набор для мыши, клавиши и протокола.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Ok,
    Cancel,
    Yes,
    No,
    Overwrite,
    Skip,
    KeepBoth,
    Merge,
    /// «Заменить» с галочкой «применить ко всем».
    OverwriteAll,
    /// «Пропустить» с галочкой «применить ко всем».
    SkipAll,
    /// «Применить» в свойствах: главное действие карточки, пока применять нечего —
    /// недоступно (`UI.md` §4). Не `is_default`: `Enter` в этом окне нажимает его
    /// только когда есть изменения, и это решает оболочка, а не выбор по умолчанию.
    Apply,
    /// «Сохранить» в вопросе о несохранённой правке: `Да`/`Нет` здесь читались бы
    /// как «да, закрыть?», поэтому у кнопок свои слова.
    Save,
    /// «Не сохранять»: закрыть и потерять правку — сознательно, а не по ошибке.
    Discard,
    /// «Перечитать»: взять версию с диска, потеряв правку в буфере.
    Reload,
    /// «Привести к LF»: у файла со смешанными концами строк (CRLF+LF) человек выбрал
    /// один стиль, и запись сводит файл к нему (`F4-17`).
    ConvertLf,
    /// «Оставить как было»: писать прежним стилем файла, а не переписывать всё в LF.
    KeepAsIs,
    /// «Копировать» в диалоге передачи (`F5`).
    Copy,
    /// «Переместить» в диалоге передачи (`F6`).
    Move,
    /// «Сравнить» в диалоге копирования (`F5`, FM-107): запустить сравнение
    /// источника с назначением вместо немедленного копирования.
    Compare,
    /// «Копировать выбранное» в списке сравнения (FM-107).
    CopySelected,
}

impl Choice {
    pub fn id(self) -> &'static str {
        match self {
            Choice::Ok => "ok",
            Choice::Cancel => "cancel",
            Choice::Yes => "yes",
            Choice::No => "no",
            Choice::Overwrite => "overwrite",
            Choice::Skip => "skip",
            Choice::KeepBoth => "keep-both",
            Choice::Merge => "merge",
            Choice::OverwriteAll => "overwrite-all",
            Choice::SkipAll => "skip-all",
            Choice::Apply => "apply",
            Choice::Save => "save",
            Choice::Discard => "discard",
            Choice::Reload => "reload",
            Choice::ConvertLf => "convert-lf",
            Choice::KeepAsIs => "keep-as-is",
            Choice::Copy => "copy",
            Choice::Move => "move",
            Choice::Compare => "compare",
            Choice::CopySelected => "copy-selected",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [
            Choice::Ok,
            Choice::Cancel,
            Choice::Yes,
            Choice::No,
            Choice::Overwrite,
            Choice::Skip,
            Choice::KeepBoth,
            Choice::Merge,
            Choice::OverwriteAll,
            Choice::SkipAll,
            Choice::Apply,
            Choice::Save,
            Choice::Discard,
            Choice::Reload,
            Choice::ConvertLf,
            Choice::KeepAsIs,
            Choice::Copy,
            Choice::Move,
            Choice::Compare,
            Choice::CopySelected,
        ]
        .into_iter()
        .find(|choice| choice.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Choice::Ok => "Ок",
            Choice::Cancel => "Отмена",
            Choice::Yes => "Да",
            Choice::No => "Нет",
            Choice::Overwrite => "Заменить",
            Choice::Skip => "Пропустить",
            Choice::KeepBoth => "Оставить оба",
            Choice::Merge => "Объединить",
            Choice::OverwriteAll => "Заменить все",
            Choice::SkipAll => "Пропустить все",
            Choice::Apply => "Применить",
            Choice::Save => "Сохранить",
            Choice::Discard => "Не сохранять",
            Choice::Reload => "Перечитать",
            Choice::ConvertLf => "Привести к LF",
            Choice::KeepAsIs => "Оставить как было",
            Choice::Copy => "Копировать",
            Choice::Move => "Переместить",
            Choice::Compare => "Сравнить",
            Choice::CopySelected => "Копировать выбранное",
        }
    }

    /// Кнопка по умолчанию для `Enter`: у подтверждения — «Да», у остальных «Ок».
    pub fn is_default(self) -> bool {
        matches!(
            self,
            Choice::Ok
                | Choice::Yes
                | Choice::Save
                | Choice::Copy
                | Choice::Move
                | Choice::CopySelected
        )
    }
}

/// Галочка строки свойств: три возможности — как у пачки файлов.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckValue {
    On,
    Off,
    /// У пачки файлов значения разные: галочка не стоит и не снята.
    Mixed,
}

impl CheckValue {
    pub fn id(self) -> &'static str {
        match self {
            CheckValue::On => "on",
            CheckValue::Off => "off",
            CheckValue::Mixed => "mixed",
        }
    }

    /// Как значение выглядит в окне: отмечено, пусто или «у файлов по-разному».
    pub fn glyph(self) -> &'static str {
        match self {
            CheckValue::On => "[x]",
            CheckValue::Off => "[ ]",
            CheckValue::Mixed => "[-]",
        }
    }

    pub fn is_on(self) -> bool {
        matches!(self, CheckValue::On)
    }

    /// Что делает нажатие: `On` снимается, `Off` и `Mixed` ставятся.
    pub fn toggled(self) -> CheckValue {
        match self {
            CheckValue::On => CheckValue::Off,
            CheckValue::Off | CheckValue::Mixed => CheckValue::On,
        }
    }
}

/// Чьё это свойство: системы (ОС) или менеджера (наше сведение).
/// Разделение обязательно: `только чтение` и `скрытый` — то, что умеет Windows, `путь` и
/// `размер` — то, что считаем мы. В одном списке они читаются как одно, и человек ищет в
/// свойствах файла наши домыслы (`UI.md` §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowGroup {
    System,
    Manager,
}

impl RowGroup {
    pub fn id(self) -> &'static str {
        match self {
            RowGroup::System => "system",
            RowGroup::Manager => "manager",
        }
    }

    /// Подпись группы в окне. Русская, как и остальные подписи (`UI.md` §12).
    pub fn title(self) -> &'static str {
        match self {
            RowGroup::System => "система",
            RowGroup::Manager => "менеджер",
        }
    }
}

/// Значение строки: галочка (её меняют), дата (её вписывают) или сведение.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowValue {
    /// Галочка и то, что было до правки: пара и есть источник `dirty`.
    Check { value: CheckValue, original: CheckValue },
    /// Дата: текст, который человек видит и правит, и тот, что был при открытии.
    /// В модели дата — строка, а не `SystemTime`: календарь и часовой пояс знает окно (и протокол),
    /// а не правила карточки свойств — как и набор имён, где модель держит текст, а читает `tn-fs`.
    Date { text: String, original: String },
    /// Сведение: текст как есть. Менять его в этом окне нечем — и не предлагаем.
    Text(String),
}

impl RowValue {
    /// Вид значения для протокола: `check`, `date` или `text`.
    pub fn kind(&self) -> &'static str {
        match self {
            RowValue::Check { .. } => "check",
            RowValue::Date { .. } => "date",
            RowValue::Text(_) => "text",
        }
    }
}

/// Строка свойств: имя в протоколе, подпись, буква атрибута и значение.
/// Таблица `свойство / значение`, как в свойствах Windows. Буква (`r`, `h`, `s`, `a`) — часть
/// подписи, а не отдельный столбец: в TC она и есть подпись атрибута.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckRow {
    pub id: String,
    pub label: String,
    pub letter: Option<char>,
    pub value: RowValue,
    pub group: RowGroup,
}

impl CheckRow {
    /// Сведение: подпись и значение. Менять нечего — галочки нет.
    pub fn text(id: &str, label: &str, value: impl Into<String>, group: RowGroup) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            letter: None,
            value: RowValue::Text(value.into()),
            group,
        }
    }

    /// Галочка: подпись, буква атрибута и текущее значение.
    pub fn check(
        id: &str,
        label: &str,
        letter: Option<char>,
        value: CheckValue,
        group: RowGroup,
    ) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            letter,
            value: RowValue::Check {
                value,
                original: value,
            },
            group,
        }
    }

    /// Дата: значение вписывают, а не переключают.
    pub fn date(id: &str, label: &str, text: impl Into<String>, group: RowGroup) -> Self {
        let text = text.into();
        Self {
            id: id.to_string(),
            label: label.to_string(),
            letter: None,
            value: RowValue::Date {
                original: text.clone(),
                text,
            },
            group,
        }
    }

    /// Можно ли менять строку: только у галочки.
    pub fn is_check(&self) -> bool {
        matches!(self.value, RowValue::Check { .. })
    }

    /// Строка даты: её текст правят набором.
    pub fn is_date(&self) -> bool {
        matches!(self.value, RowValue::Date { .. })
    }

    /// Что стоит в строке даты сейчас: `None` у остальных строк.
    pub fn date_text(&self) -> Option<&str> {
        match &self.value {
            RowValue::Date { text, .. } => Some(text),
            _ => None,
        }
    }

    pub fn check_value(&self) -> Option<CheckValue> {
        match &self.value {
            RowValue::Check { value, .. } => Some(*value),
            RowValue::Date { .. } | RowValue::Text(_) => None,
        }
    }

    pub fn text_value(&self) -> Option<&str> {
        match &self.value {
            RowValue::Text(text) => Some(text),
            // Дата — не сведение: её текст отдаёт `date_text`.
            RowValue::Check { .. } | RowValue::Date { .. } => None,
        }
    }

    /// Тронута ли строка человеком: галочка отличается от той, что была при открытии.
    pub fn touched(&self) -> bool {
        match &self.value {
            RowValue::Check { value, original } => value != original,
            RowValue::Date { text, original } => text != original,
            RowValue::Text(_) => false,
        }
    }

    /// Подпись строки с буквой: `r только чтение`.
    pub fn label_with_letter(&self) -> String {
        match self.letter {
            Some(letter) => format!("{letter} {}", self.label),
            None => self.label.clone(),
        }
    }
}

/// Одна строка списка сравнения (FM-107): путь, готовый текст строки, отметка
/// и право её менять. `id` — относительный путь от каталога назначения: по нему
/// оболочка находит строку отчёта движка.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareLine {
    pub id: String,
    pub text: String,
    pub checked: bool,
    pub selectable: bool,
}

/// Открытый диалог: заголовок, вопрос, содержимое поля и кнопки.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub kind: DialogKind,
    pub title: String,
    pub prompt: String,
    pub text: String,
    pub choices: Vec<Choice>,
    selected: usize,
    /// Контекст для протокола и отчёта: путь или имя, которого касается вопрос.
    pub context: Option<String>,
    /// Выделенный кусок поля (границы в байтах); первый же набор заменяет его — так открывается
    /// переименование: имя уже набрано, и человек печатает новое, а не стирает старое по буквам.
    selection: Option<(usize, usize)>,
    /// Где стоит каретка (в байтах). Набор без выделения вставляет сюда, а не в конец:
    /// иначе опечатку в середине имени не исправить.
    caret: usize,
    /// Поля формы — только у массового переименования. Пусто у остальных
    /// диалогов: там поле одно, и оно живёт в `text`.
    fields: Vec<String>,
    /// Курсор списка выбора (`DialogKind::Pick`): номер строки в `fields`.
    pick: usize,
    /// Какое поле формы активно (у него же и каретка).
    active: usize,
    /// Подписи полей этой формы. Пусто — форма массового переименования.
    labels: &'static [&'static str],
    /// Строки карточки свойств: таблица `свойство / значение`. У остальных
    /// диалогов пусто — их содержимое живёт в `text` и `fields`.
    rows: Vec<CheckRow>,
    /// Курсор строк свойств: номер строки в `rows`.
    row_cursor: usize,
    /// Выбранная политика конфликтов в диалоге передачи (`0..4`).
    transfer_policy: usize,
    /// Выбранный режим проверки копии в диалоге передачи (`0..4`): действует только
    /// на эту передачу, сессионный режим (`Ctrl+Alt+V`) не трогается (I.7/A3).
    transfer_verify: usize,
    /// Удалять ли исходник после успешного разрезания (A14): выбор этого диалога,
    /// по умолчанию выключен — разрезание само по себе исходник не трогает.
    split_delete_source: bool,
    /// Режим сравнения в диалоге передачи (FM-107): `false` — размер и время,
    /// `true` — по содержимому. Действует только на кнопку «Сравнить».
    transfer_compare_content: bool,
    /// Строки списка сравнения (`DialogKind::CompareTransfer`); пусто у остальных.
    compare_lines: Vec<CompareLine>,
}

fn utf8_boundary(text: &str, offset: usize) -> usize {
    let mut boundary = offset.min(text.len());
    while !text.is_char_boundary(boundary) {
        boundary = boundary.saturating_sub(1);
    }
    boundary
}

fn normalize_selection(text: &str, selection: Option<(usize, usize)>) -> Option<(usize, usize)> {
    let (first, second) = selection?;
    let low = utf8_boundary(text, first.min(second));
    let high = utf8_boundary(text, first.max(second));
    (low < high).then_some((low, high))
}

impl Dialog {
    fn build(
        kind: DialogKind,
        title: &str,
        prompt: String,
        text: String,
        choices: Vec<Choice>,
        context: Option<String>,
    ) -> Self {
        let selected = choices.iter().position(|choice| choice.is_default()).unwrap_or(0);
        let mut dialog = Self {
            kind,
            title: title.to_string(),
            prompt,
            text,
            choices,
            selected,
            context,
            selection: None,
            caret: 0,
            fields: Vec::new(),
            pick: 0,
            active: 0,
            labels: &[],
            rows: Vec::new(),
            row_cursor: 0,
            transfer_policy: 0,
            transfer_verify: 0,
            split_delete_source: false,
            transfer_compare_content: false,
            compare_lines: Vec::new(),
        };
        dialog.caret = dialog.text.len();
        // Поле с готовым текстом открывается с выделением: иначе набор дописал бы
        // новое к старому. У имени выделяется только основа — расширение обычно
        // оставляют, а у фильтра выделяется всё.
        if !dialog.text.is_empty() {
            match dialog.kind {
                DialogKind::Name(NameAction::Rename) => dialog.select_base(),
                DialogKind::Name(_) | DialogKind::Mask(_) => {}
                DialogKind::Filter
                | DialogKind::ColorReplace
                | DialogKind::Attributes
                | DialogKind::Split
                | DialogKind::Path
                | DialogKind::FindText
                | DialogKind::ReplaceText
                // Номер строки: как у «Путь» и поиска — открылся с готовым значением,
                // значит его видно выделенным, а не спрятанным за кареткой.
                | DialogKind::GotoLine
                | DialogKind::Transfer { .. } => dialog.select_all(),
                DialogKind::SaveViewAs | DialogKind::SaveEditorAs | DialogKind::OpenEditorPath => {
                    let start = dialog
                        .text
                        .rfind(['/', '\\'])
                        .map(|sep| sep + 1)
                        .unwrap_or(0);
                    dialog.caret = dialog.text.len();
                    dialog.selection = (start < dialog.text.len()).then_some((start, dialog.text.len()));
                }
                DialogKind::Search => {}
                DialogKind::Confirm(_)
                | DialogKind::Conflict
                | DialogKind::Properties
                | DialogKind::Report
                | DialogKind::EditorSaveWarning
                | DialogKind::Pick
                | DialogKind::Outline
                | DialogKind::CompareTransfer
                | DialogKind::MassRename => {}
            }
        }
        dialog
    }

    pub fn name(action: NameAction, initial: &str) -> Self {
        let (title, prompt) = match action {
            NameAction::CreateDir => ("Новый каталог", "Имя каталога:"),
            NameAction::CreateFile => ("Новый файл", "Имя файла:"),
            NameAction::Rename => ("Переименовать", "Новое имя:"),
            NameAction::QuerySave => ("Сохранить запрос", "Имя запроса:"),
            NameAction::QueryRename => ("Переименовать запрос", "Новое имя запроса:"),
        };
        Self::build(
            DialogKind::Name(action),
            title,
            prompt.to_string(),
            initial.to_string(),
            vec![Choice::Ok, Choice::Cancel],
            None,
        )
    }

    /// Диалог копирования (`F5`) или перемещения (`F6`) в назначение с политикой конфликтов.
    /// Вопрос называет, **что** переносится (полные пути источников — первые пять и `…`),
    /// а назначение — поле под вопросом: подтверждение без «что и куда» не бывает.
    pub fn transfer(moving: bool, sources: &[String], destination: &str) -> Self {
        let (title, verb, action) = if moving {
            ("Переместить", "Переместить", Choice::Move)
        } else {
            ("Копировать", "Копировать", Choice::Copy)
        };
        let prompt = match sources {
            [] => format!("{verb} элементов (0 шт.) в каталог:"),
            [only] => format!("{verb} «{only}» в каталог:"),
            _ => {
                let mut text = format!("{verb} элементов ({} шт.):", sources.len());
                for name in sources.iter().take(5) {
                    text.push('\n');
                    text.push_str(name);
                }
                if sources.len() > 5 {
                    text.push_str("\n…");
                }
                text.push_str("\nВ каталог:");
                text
            }
        };
        // «Сравнить» есть только у копирования (FM-107): у перемещения
        // сравнение не запускается — источник после него не должен исчезать
        // по списку, который составляли для копирования.
        let choices = if moving {
            vec![action, Choice::Cancel]
        } else {
            vec![action, Choice::Compare, Choice::Cancel]
        };
        Self::build(
            DialogKind::Transfer { moving },
            title,
            prompt,
            destination.to_string(),
            choices,
            None,
        )
    }

    /// Индекс выбранной политики конфликтов в диалоге передачи (`0..4`).
    pub fn transfer_policy_index(&self) -> usize {
        self.transfer_policy % 4
    }

    /// Идентификатор политики конфликтов для протокола `state.dialog.policy`.
    pub fn transfer_policy_id(&self) -> &'static str {
        match self.transfer_policy_index() {
            1 => "skip",
            2 => "overwrite",
            3 => "keep-both",
            _ => "ask",
        }
    }

    /// Человеческая подпись политики конфликтов для окна.
    pub fn transfer_policy_label(&self) -> &'static str {
        match self.transfer_policy_index() {
            1 => "Пропускать",
            2 => "Заменять",
            3 => "Оставлять оба",
            _ => "Спрашивать",
        }
    }

    /// Переключить политику конфликтов по кругу.
    pub fn cycle_transfer_policy(&mut self) {
        self.transfer_policy = (self.transfer_policy + 1) % 4;
    }

    /// Установить политику конфликтов по индексу (`0..4`).
    pub fn set_transfer_policy(&mut self, index: usize) {
        self.transfer_policy = index % 4;
    }

    /// Индекс выбранного режима проверки копии в диалоге передачи (`0..4`).
    pub fn transfer_verify_index(&self) -> usize {
        self.transfer_verify % 4
    }

    /// Идентификатор режима проверки: одна грамматика с `VerifyMode::parse` в `tn-fs`.
    pub fn transfer_verify_id(&self) -> &'static str {
        match self.transfer_verify_index() {
            1 => "size",
            2 => "size-crc32",
            3 => "size-sha256",
            _ => "off",
        }
    }

    /// Человеческая подпись режима проверки для окна.
    pub fn transfer_verify_label(&self) -> &'static str {
        match self.transfer_verify_index() {
            1 => "Размер",
            2 => "Размер и CRC-32",
            3 => "Размер и SHA-256",
            _ => "Не проверять",
        }
    }

    /// Переключить режим проверки копии по кругу.
    pub fn cycle_transfer_verify(&mut self) {
        self.transfer_verify = (self.transfer_verify + 1) % 4;
    }

    /// Установить режим проверки копии по индексу (`0..4`).
    pub fn set_transfer_verify(&mut self, index: usize) {
        self.transfer_verify = index % 4;
    }

    /// Режим сравнения FM-107 из диалога передачи: `true` — по содержимому.
    pub fn transfer_compare_content(&self) -> bool {
        self.transfer_compare_content
    }

    /// Идентификатор режима сравнения для протокола `state.dialog.compare_mode`.
    pub fn transfer_compare_mode_id(&self) -> &'static str {
        if self.transfer_compare_content {
            "content"
        } else {
            "fast"
        }
    }

    /// Человеческая подпись режима сравнения для окна.
    pub fn transfer_compare_mode_label(&self) -> &'static str {
        if self.transfer_compare_content {
            "По содержимому"
        } else {
            "Размер и дата"
        }
    }

    /// Переключить режим сравнения по кругу (их два).
    pub fn cycle_transfer_compare_mode(&mut self) {
        self.transfer_compare_content = !self.transfer_compare_content;
    }

    /// Установить режим сравнения напрямую (возврат из списка сравнения).
    pub fn set_transfer_compare_content(&mut self, content: bool) {
        self.transfer_compare_content = content;
    }

    /// Список сравнения источника с назначением (FM-107). `prompt` называет
    /// итог и оговорки; строки уже содержат отметки по умолчанию.
    pub fn compare_copy(lines: Vec<CompareLine>, prompt: &str) -> Self {
        let mut dialog = Self::build(
            DialogKind::CompareTransfer,
            "Сравнение с назначением",
            prompt.to_string(),
            String::new(),
            vec![Choice::CopySelected, Choice::Cancel],
            None,
        );
        dialog.compare_lines = lines;
        dialog
    }

    /// Строки списка сравнения; пусто у остальных диалогов.
    pub fn compare_lines(&self) -> &[CompareLine] {
        &self.compare_lines
    }

    /// Есть ли что показывать списком сравнения.
    pub fn has_compare_lines(&self) -> bool {
        matches!(self.kind, DialogKind::CompareTransfer) && !self.compare_lines.is_empty()
    }

    /// Относительные пути отмеченных строк — то, что уйдёт в копирование.
    pub fn compare_checked_ids(&self) -> Vec<String> {
        self.compare_lines
            .iter()
            .filter(|line| line.selectable && line.checked)
            .map(|line| line.id.clone())
            .collect()
    }

    /// Переключить отметку строки под курсором. Неотмечаемая строка не меняется.
    pub fn toggle_compare_row(&mut self) -> bool {
        match self.compare_lines.get_mut(self.row_cursor) {
            Some(line) if line.selectable => {
                line.checked = !line.checked;
                true
            }
            _ => false,
        }
    }

    /// Переключить отметку конкретной строки (клик по галочке в окне).
    pub fn toggle_compare_row_at(&mut self, index: usize) -> bool {
        if !self.focus_row(index) {
            return false;
        }
        self.toggle_compare_row()
    }

    /// Удалять ли исходник после успешного разрезания (диалог `Split`, A14).
    pub fn split_delete_source(&self) -> bool {
        self.split_delete_source
    }

    /// Подпись выбора для строки диалога разрезания.
    pub fn split_delete_source_label(&self) -> &'static str {
        if self.split_delete_source {
            "Удалить"
        } else {
            "Оставить"
        }
    }

    /// Переключить удаление исходника после разрезания.
    pub fn cycle_split_delete_source(&mut self) {
        self.split_delete_source = !self.split_delete_source;
    }

    /// Диалог замены цвета: поле открыто с текущим HEX, выделенным целиком.
    pub fn color_replace(old_hex: &str) -> Self {
        // Сам заменяемый цвет лежит в `context`: `DialogKind` остаётся `Copy`, а
        // строка не переезжает в каждое сравнение вида.
        Self::build(
            DialogKind::ColorReplace,
            "Цвет",
            format!("Новый HEX вместо {old_hex}:"),
            old_hex.to_string(),
            vec![Choice::Ok, Choice::Cancel],
            Some(old_hex.to_string()),
        )
    }

    pub fn mask(action: MaskAction) -> Self {
        let (title, prompt) = match action {
            MaskAction::Mark => ("Выделить группу", "Маска (например, *.rs;*.md):"),
            MaskAction::Unmark => ("Снять выделение группы", "Маска (например, *.tmp):"),
        };
        Self::build(
            DialogKind::Mask(action),
            title,
            prompt.to_string(),
            String::new(),
            vec![Choice::Ok, Choice::Cancel],
            None,
        )
    }

    /// Текст вопроса об удалении: имя одного элемента или первые пять имён пачки.
    fn confirm_prompt(prefix: &str, items: &[String]) -> String {
        match items {
            [] => format!("{prefix}: 0 эл.?"),
            [name] => format!("{prefix} «{name}»?"),
            _ => {
                let mut text = format!("{prefix} выбранные файлы ({} шт.)?", items.len());
                for name in items.iter().take(5) {
                    text.push('\n');
                    text.push_str(name);
                }
                if items.len() > 5 {
                    text.push_str("\n…");
                }
                text
            }
        }
    }

    /// Вопрос там, где корзины нет: безвозвратное удаление требует отдельного подтверждения.
    /// Вид диалога тот же, что у окончательного удаления, поэтому ответ ведёт туда же.
    pub fn delete_without_trash(items: &[String], reason: &str) -> Self {
        Self::build(
            DialogKind::Confirm(ConfirmAction::PermanentDelete),
            "Корзины нет",
            format!(
                "{reason}\n\nУдалить безвозвратно — вернуть будет нельзя?\n{}",
                items.join("\n")
            ),
            String::new(),
            vec![Choice::Yes, Choice::No, Choice::Cancel],
            None,
        )
    }

    /// Вопрос об удалении: одно имя называется прямо, у пачки показываются первые пять
    /// и `…` — как в TC. Счётчик берётся из того же списка, поэтому число и имена
    /// не могут разойтись.
    pub fn confirm(action: ConfirmAction, items: &[String]) -> Self {
        let (title, prompt) = match action {
            ConfirmAction::TrashDelete => (
                "Удалить",
                Self::confirm_prompt("Отправить в корзину", items),
            ),
            ConfirmAction::PermanentDelete => (
                "Удалить окончательно",
                Self::confirm_prompt("Удалить безвозвратно", items),
            ),
            // У вопросов правки свои конструкторы (`editor_save`, `editor_overwrite`):
            // здесь они не строятся, но молчать о них нельзя — компилятор прав.
            ConfirmAction::EditorSave => ("Сохранить изменения?", String::new()),
            ConfirmAction::EditorOverwrite => ("Файл изменён снаружи", String::new()),
            ConfirmAction::EditorReload => ("Перечитать с диска?", String::new()),
            // Уборка после аварии: название говорит, что будет, список — что именно.
            ConfirmAction::RecoveryClean => (
                "Временные файлы",
                format!("Удалить безвозвратно перечисленные имена? Их принадлежность операции не доказана; они могут содержать нужные данные.\n{}", items.join("\n")),
            ),
            ConfirmAction::RecoveryDismiss => (
                "Скрыть запись восстановления?",
                format!("{}\nСкрытие не завершает операцию и не меняет файлы. Другой процесс может ещё работать; проверьте это перед подтверждением.", items.join("\n")),
            ),
            ConfirmAction::LowSpace => ("Мало места на диске", String::new()),
            // Дубль имени запроса: спрашиваем, а не затираем молча.
            ConfirmAction::QueryReplace => (
                "Заменить запрос?",
                Self::confirm_prompt("Запрос с таким именем уже есть — заменить", items),
            ),
            ConfirmAction::JoinFiles => (
                "Собрать файлы",
                Self::confirm_prompt("Собрать части в файл", items),
            ),
            ConfirmAction::TrashRestore => (
                "Вернуть из корзины",
                Self::confirm_prompt("Вернуть на место", items),
            ),
            // У вставки и ярлыка свои конструкторы (`paste`/`shortcut`): здесь они не строятся.
            ConfirmAction::Paste => ("Вставить из буфера", String::new()),
            ConfirmAction::Shortcut => ("Создать ярлык", String::new()),
            ConfirmAction::EditorMixedEol => ("Концы строк разные", String::new()),
        };
        let mut dialog = Self::build(
            DialogKind::Confirm(action),
            title,
            prompt,
            String::new(),
            // «Отмена» — третьей кнопкой, а не только `Esc`: у вопроса, который
            // Что-то теряет, отказ должен быть виден (зафиксированный контракт от —
            // «не да/нет, а ещё и отмена»).
            vec![Choice::Yes, Choice::No, Choice::Cancel],
            None,
        );
        if matches!(action, ConfirmAction::RecoveryDismiss | ConfirmAction::RecoveryClean) {
            dialog.selected = dialog.choices.iter().position(|choice| *choice == Choice::Cancel).unwrap_or(0);
        }
        dialog
    }

    /// Вопрос о вставке из буфера (`Ctrl+V`): источники и назначение — в тексте вопроса,
    /// каталог назначения дублируется в `context`, откуда его берёт ответ.
    pub fn paste(moving: bool, sources: &[String], destination: &str) -> Self {
        let (title, verb) = if moving {
            ("Переместить из буфера", "Переместить")
        } else {
            ("Вставить из буфера", "Вставить")
        };
        let prompt = match sources {
            [] => format!("{verb} в каталог: {destination}"),
            [only] => format!("{verb} «{only}» в каталог: {destination}"),
            _ => {
                let mut text = format!("{verb} элементов ({} шт.):", sources.len());
                for name in sources.iter().take(5) {
                    text.push('\n');
                    text.push_str(name);
                }
                if sources.len() > 5 {
                    text.push_str("\n…");
                }
                text.push_str(&format!("\nВ каталог: {destination}"));
                text
            }
        };
        Self::build(
            DialogKind::Confirm(ConfirmAction::Paste),
            title,
            prompt,
            String::new(),
            vec![Choice::Yes, Choice::No, Choice::Cancel],
            Some(destination.to_string()),
        )
    }

    /// Вопрос о создании ярлыка: будущий ярлык и его цель названы, каталог назначения
    /// продублирован в `context`, откуда его берёт ответ.
    pub fn shortcut(target: &str, link: &str, destination: &str) -> Self {
        Self::build(
            DialogKind::Confirm(ConfirmAction::Shortcut),
            "Создать ярлык",
            format!("Создать ярлык «{link}»\nна «{target}»\nВ каталог: {destination}?"),
            String::new(),
            vec![Choice::Yes, Choice::No, Choice::Cancel],
            Some(destination.to_string()),
        )
    }

    /// Предупреждение перед копированием/переносом, когда на целевом томе свободно меньше байт,
    /// чем суммарный объём источников. Выбор по умолчанию — `Cancel`: слепой `Enter`
    /// отменяет операцию до записи первого байта.
    pub fn low_space(volume: &str, needed: &str, available: &str) -> Self {
        let mut dialog = Self::build(
            DialogKind::Confirm(ConfirmAction::LowSpace),
            "Мало места на диске",
            format!("Том: {volume}\nНужно: {needed} · свободно: {available}\nПродолжить всё равно?"),
            String::new(),
            vec![Choice::Yes, Choice::Cancel],
            Some(volume.to_string()),
        );
        dialog.selected = 1;
        dialog
    }

    /// «Сохранить как…» в просмотре (`F3`): путь нового файла открывается с путём текущего.
    pub fn save_view_as(path: &std::path::Path) -> Self {
        let initial = path.to_string_lossy().into_owned();
        Self::build(
            DialogKind::SaveViewAs,
            "Сохранить как",
            "Путь нового файла (существующий файл не затирается):".to_string(),
            initial.clone(),
            vec![Choice::Ok, Choice::Cancel],
            Some(initial),
        )
    }

    /// «Открыть…» в правке (`F4`): путь файла и до 5 недавних из истории.
    pub fn open_editor_path(path: &std::path::Path, recent: &[String]) -> Self {
        let initial = path.to_string_lossy().into_owned();
        let prompt = if recent.is_empty() {
            "Путь файла для открытия в правке:".to_string()
        } else {
            format!("Путь файла для открытия в правке:\nНедавние:\n{}", recent.join("\n"))
        };
        Self::build(
            DialogKind::OpenEditorPath,
            "Открыть в правке",
            prompt,
            initial.clone(),
            vec![Choice::Ok, Choice::Cancel],
            Some(initial),
        )
    }

    /// «Сохранить как…» в правке (`F4`): буфер пишется в новый путь, существующий не затирается.
    pub fn save_editor_as(path: &std::path::Path) -> Self {
        let initial = path.to_string_lossy().into_owned();
        Self::build(
            DialogKind::SaveEditorAs,
            "Сохранить как",
            "Путь нового файла (существующий файл не затирается):".to_string(),
            initial.clone(),
            vec![Choice::Ok, Choice::Cancel],
            Some(initial),
        )
    }

    /// Запись файла, у которого концы строк разные: молча привести всё к одному стилю нельзя —
    /// человек должен знать, что файл перепишется (`F4-17`).
    pub fn editor_mixed_eol(name: &str) -> Self {
        let mut dialog = Self::build(
            DialogKind::Confirm(ConfirmAction::EditorMixedEol),
            "Концы строк разные",
            format!("В файле и CRLF, и LF: {name}. Как писать?"),
            String::new(),
            vec![Choice::ConvertLf, Choice::KeepAsIs, Choice::Cancel],
            Some(name.to_string()),
        );
        // По умолчанию — «Отмена»: `Enter` не должен переписывать файл молча.
        dialog.selected = 2;
        dialog
    }

    /// «Сохранить изменения?» — закрытие правки с несохранённым текстом.
    /// Отказ `unsaved` не предлагает ничего: человек видит код и должен сам догадаться про `F2`.
    /// Кнопки — сохранить, не сохранять, отмена: третья нужна, чтобы «закрыть» можно было
    /// передумать, не потеряв правку.
    pub fn editor_save(name: &str) -> Self {
        Self::build(
            DialogKind::Confirm(ConfirmAction::EditorSave),
            "Сохранить изменения?",
            format!("Файл изменён: {name}"),
            String::new(),
            vec![Choice::Save, Choice::Discard, Choice::Cancel],
            Some(name.to_string()),
        )
    }

    /// «Открыть другой файл?» — `F4`/`edit open` при несохранённой правке.
    /// Тот же ответ, что у закрытия, но своим заголовком: человек должен видеть, что теряет и что
    /// получит. Раньше открытие заменяло буфер молча — правка исчезала без вопроса (находка A).
    pub fn editor_open_other(name: &str) -> Self {
        Self::build(
            DialogKind::Confirm(ConfirmAction::EditorSave),
            "Открыть другой файл?",
            format!("Несохранённые изменения пропадут: {name}"),
            String::new(),
            vec![Choice::Save, Choice::Discard, Choice::Cancel],
            Some(name.to_string()),
        )
    }

    /// «Заменить?» — запись поверх файла, который изменили снаружи. Молчаливого
    /// `changed-on-disk` мало: человек уже нажал `F2`, а «моя правка важнее чужой» решает он.
    pub fn editor_overwrite(name: &str) -> Self {
        let mut dialog = Self::build(
            DialogKind::Confirm(ConfirmAction::EditorOverwrite),
            "Файл изменён снаружи",
            format!("Заменить на диске: {name}?"),
            String::new(),
            vec![Choice::Overwrite, Choice::Cancel],
            Some(name.to_string()),
        );
        // Обычный Enter не должен затереть внешнюю правку: замену выбирают явно.
        if let Some(index) = dialog.choices.iter().position(|choice| *choice == Choice::Cancel) {
            dialog.selected = index;
        }
        dialog
    }

    /// «Перечитать с диска?» — `F5` в правке с несохранёнными изменениями. По умолчанию выбран
    /// **отказ**: `Enter` не должен терять правку случайно (`EDITOR_roadmap.md`).
    pub fn editor_reload(name: &str) -> Self {
        let mut dialog = Self::build(
            DialogKind::Confirm(ConfirmAction::EditorReload),
            "Перечитать с диска?",
            format!("Несохранённые изменения пропадут: {name}"),
            String::new(),
            vec![Choice::Reload, Choice::Cancel],
            Some(name.to_string()),
        );
        // Отказ по умолчанию: `Enter` — «Отмена».
        if let Some(index) = dialog.choices.iter().position(|choice| *choice == Choice::Cancel) {
            dialog.selected = index;
        }
        dialog
    }

    /// Быстрый фильтр: поле с текущим фильтром. Текст применяется на набор, поэтому
    /// список меняется под пальцами; `Ok` оставляет фильтр, `Cancel`/`Esc` — снимает.
    pub fn filter(initial: &str) -> Self {
        Self::build(
            DialogKind::Filter,
            "Быстрый фильтр",
            "Подстрока имени:".to_string(),
            initial.to_string(),
            vec![Choice::Ok, Choice::Cancel],
            None,
        )
    }

    /// Форма массового переименования: пять пустых полей, превью заполняет оболочка.
    pub fn mass_rename(count: usize) -> Self {
        let mut dialog = Self::build(
            DialogKind::MassRename,
            "Массовое переименование",
            format!("Выбрано: {count}"),
            String::new(),
            vec![Choice::Ok, Choice::Cancel],
            None,
        );
        dialog.fields = vec![String::new(); RENAME_FIELD_LABELS.len()];
        dialog
    }

    /// Форма поиска файлов: маска, текст в содержимом, «с подкаталогами», режим шаблона.
    /// Наследство TC: `Alt+F7` открывает форму, а не сразу обход — иначе маску не задать.
    ///
    /// `regex` — режим из состояния оболочки (`state.search.regex`): форма показывает то,
    /// что сработает, если нажать «Ок» без правки поля. Так окно не гадает о режиме по виду
    /// шаблона, а человек видит режим до запуска, а не после.
    pub fn search(root: &str, mask: &str, regex: bool) -> Self {
        let mut dialog = Self::build(
            DialogKind::Search,
            "Поиск файлов",
            format!("Где искать: {root}"),
            mask.to_string(),
            vec![Choice::Ok, Choice::Cancel],
            Some(root.to_string()),
        );
        dialog.labels = &SEARCH_FIELD_LABELS;
        dialog.fields = vec![
            mask.to_string(),
            String::new(),
            "да".to_string(),
            if regex { "да" } else { "нет" }.to_string(),
        ];
        dialog
    }

    /// Подписи полей формы — в порядке ввода (`Tab` идёт по ним).
    ///
    /// Пустой список подписей означает форму по умолчанию — переименование.
    pub fn field_labels(&self) -> &'static [&'static str] {
        if self.labels.is_empty() {
            &RENAME_FIELD_LABELS
        } else {
            self.labels
        }
    }

    /// Текущие значения полей формы.
    /// Активное поле берётся из `text`: набор живёт в нём (там же каретка и выделение), а в форме
    /// лежат остальные. Так «что видно» и «что посчитает модель» — одно и то же, даже если поле
    /// ещё не покинули.
    pub fn fields(&self) -> Vec<String> {
        let mut fields = self.fields.clone();
        if let Some(slot) = fields.get_mut(self.active) {
            *slot = self.text.clone();
        }
        fields
    }

    /// Какое поле активно.
    pub fn active_field(&self) -> usize {
        self.active
    }

    /// Синхронизировать однострочный ввод с контролом GPUI: текст, каретка и выделение
    /// хранятся в байтовых смещениях UTF-8, как в модели поля.
    pub fn set_input_state(
        &mut self,
        text: String,
        caret: usize,
        selection: Option<(usize, usize)>,
    ) {
        self.text = text;
        self.caret = utf8_boundary(&self.text, caret);
        self.selection = normalize_selection(&self.text, selection);
    }

    /// Изменить значение поля формы по индексу. Активное поле дополнительно хранит каретку
    /// в общем `text`, остальные поля меняются без влияния на текущий ввод.
    pub fn set_field_state(
        &mut self,
        index: usize,
        text: String,
        caret: usize,
        selection: Option<(usize, usize)>,
    ) -> bool {
        let Some(field) = self.fields.get_mut(index) else {
            return false;
        };
        *field = text.clone();
        if self.active == index {
            self.set_input_state(text, caret, selection);
        }
        true
    }

    /// Перейти к полю `index`: текст активного поля сохраняется в форме,
    /// в поле приходит текст нового — каретка в конец, выделения нет.
    pub fn focus_field(&mut self, index: usize) {
        if self.fields.is_empty() {
            return;
        }
        let index = index.min(self.fields.len() - 1);
        self.fields[self.active] = std::mem::take(&mut self.text);
        self.active = index;
        self.text = std::mem::take(&mut self.fields[index]);
        self.caret = self.text.len();
        self.selection = None;
    }

    /// Следующее (`delta = 1`) или предыдущее поле формы — `Tab` и `Shift+Tab`.
    pub fn step_field(&mut self, delta: isize) {
        if self.fields.is_empty() {
            return;
        }
        let count = self.fields.len() as isize;
        let next = (self.active as isize + delta).rem_euclid(count) as usize;
        self.focus_field(next);
    }

    /// Прежний вариант заголовка/описания — для превью, которое считает оболочка.
    pub fn set_prompt(&mut self, prompt: String) {
        self.prompt = prompt;
    }

    /// Разбиение файла: размер части числом байт (можно `1M`, `700K`).
    pub fn split(name: &str, initial: &str) -> Self {
        Self::build(
            DialogKind::Split,
            &format!("Разбить файл: {name}"),
            "Размер части (например, 1M):".to_string(),
            initial.to_string(),
            vec![Choice::Ok, Choice::Cancel],
            Some(name.to_string()),
        )
    }

    /// Права доступа: одно поле с текущими правами.
    pub fn attributes(name: &str, current: &str) -> Self {
        // Один диалог — два алфавита: на Unix это права (`rwxr-xr-x` / `755`), на
        // Windows — четыре атрибута TC (`r`, `h`, `s`, `a`). Подсказка обязана
        // говорить про то, что человек видит в поле, иначе он впишет не то.
        let prompt = if cfg!(windows) {
            format!(
                "Атрибуты ({current}) — впишите r (только чтение), h (скрытый), \
                 s (системный), a (архивный), например r--a:"
            )
        } else {
            format!("Права ({current}) — впишите rwxr-xr-x или 755:")
        };
        Self::build(
            DialogKind::Attributes,
            &format!("Атрибуты: {name}"),
            prompt,
            current.to_string(),
            vec![Choice::Ok, Choice::Cancel],
            Some(name.to_string()),
        )
    }

    /// Отчёт-окно: заголовок, тело, одна кнопка «Ок».
    pub fn report(title: &str, body: String, context: Option<String>) -> Self {
        Self::build(
            DialogKind::Report,
            title,
            body,
            String::new(),
            vec![Choice::Ok],
            context,
        )
    }

    /// Список с выбором: `Enter` отдаёт выбранную строку, `Esc` — отказ.
    pub fn pick(title: &str, items: Vec<String>, context: Option<String>) -> Self {
        let mut dialog = Self::build(
            DialogKind::Pick,
            title,
            String::new(),
            String::new(),
            vec![Choice::Ok, Choice::Cancel],
            context,
        );
        dialog.fields = items;
        dialog.pick = 0;
        dialog
    }

    /// Путь панели: одно поле, уже заполненное текущим каталогом.
    pub fn path(current: &str) -> Self {
        Self::build(
            DialogKind::Path,
            "Путь панели",
            "Куда перейти:".to_string(),
            current.to_string(),
            vec![Choice::Ok, Choice::Cancel],
            Some(current.to_string()),
        )
    }

    /// Пункты списка выбора.
    pub fn pick_items(&self) -> &[String] {
        &self.fields
    }

    /// Выбранная строка списка.
    pub fn picked(&self) -> Option<&str> {
        if !matches!(self.kind, DialogKind::Pick | DialogKind::Outline) {
            return None;
        }
        self.fields.get(self.pick).map(String::as_str)
    }

    /// Стрелка в списке выбора.
    pub fn pick_step(&mut self, delta: isize) {
        if self.fields.is_empty() {
            return;
        }
        let count = self.fields.len() as isize;
        self.pick = (((self.pick as isize + delta) % count + count) % count) as usize;
    }

    /// Курсор списка — для вида и протокола.
    pub fn pick_index(&self) -> usize {
        self.pick
    }

    /// Поставить курсор списка на строку по номеру с нуля (цифра `1`…`9`); `true` — строка есть.
    /// Номер за пределом списка не двигает ничего: цифра в коротком списке не выбирает «что-нибудь».
    pub fn pick_to(&mut self, index: usize) -> bool {
        if index < self.fields.len() {
            self.pick = index;
            true
        } else {
            false
        }
    }

    /// Форма поиска по открытому тексту: запрос помнится с прошлого раза.
    pub fn find_text(initial: &str) -> Self {
        Self::build(
            DialogKind::FindText,
            "Найти в тексте",
            "Enter — первое совпадение; дальше n / Shift+N (в правке F3 / Shift+F3)".to_string(),
            initial.to_string(),
            vec![Choice::Ok, Choice::Cancel],
            None,
        )
    }

    /// Переход к строке: номер с единицы, как в статусе окна и в протоколе.
    pub fn goto_line(current: usize) -> Self {
        Self::build(
            DialogKind::GotoLine,
            "Перейти к строке",
            format!("Всего строк: {current}"),
            String::new(),
            vec![Choice::Ok, Choice::Cancel],
            None,
        )
    }

    /// Оглавление: заголовки списком, курсор — на первом. Вложенность видна отступом в два пробела
    /// на уровень; подпись — то, что человек видит в документе, плюс номер строки для `Ctrl+G`.
    pub fn goto_heading(headings: &[crate::markdown::Heading]) -> Self {
        let mut dialog = Self::build(
            DialogKind::Outline,
            "Оглавление",
            format!(
                "Заголовков: {} — Enter ведёт к выбранному",
                headings.len()
            ),
            String::new(),
            vec![Choice::Ok, Choice::Cancel],
            None,
        );
        dialog.fields = headings
            .iter()
            .map(|heading| {
                let indent = "  ".repeat(heading.level.saturating_sub(1) as usize);
                format!("{indent}{}", heading.label())
            })
            .collect();
        dialog
    }

    /// Замена в правке: «найти» и «заменить на».
    /// Рабочая кнопка одна — «Заменить все»: та же операция, что у HEX-палитры (одна запись отмены
    /// на пачку). Точечная замена по одному совпадению осталась бы без `Ctrl+Z` на нажатие.
    pub fn replace_text(find: &str, replace: &str) -> Self {
        let mut dialog = Self::build(
            DialogKind::ReplaceText,
            "Заменить в тексте",
            "Enter — заменить все вхождения; Esc — отмена".to_string(),
            find.to_string(),
            vec![Choice::OverwriteAll, Choice::Cancel],
            None,
        );
        dialog.labels = &REPLACE_FIELD_LABELS;
        dialog.fields = vec![find.to_string(), replace.to_string()];
        dialog
    }

    /// То же окно замены, но первое поле — **регулярное выражение**.
    ///
    /// Отдельный конструктор, а не флаг: подписи полей и подсказка обязаны назвать режим
    /// словами, иначе человек, набравший `\d+` в обычном окне, ждёт совпадения по этим буквам.
    /// Кнопка та же — поведение подтверждения не меняется.
    pub fn replace_text_regex(pattern: &str, template: &str) -> Self {
        let mut dialog = Self::build(
            DialogKind::ReplaceText,
            "Заменить в тексте — выражение",
            "Enter — заменить все совпадения выражения; в «Заменить на» работают $1, ${имя}; Esc — отмена"
                .to_string(),
            pattern.to_string(),
            vec![Choice::OverwriteAll, Choice::Cancel],
            None,
        );
        dialog.labels = &REPLACE_REGEX_FIELD_LABELS;
        dialog.fields = vec![pattern.to_string(), template.to_string()];
        dialog
    }

    /// Свойства элемента: заголовок — имя, текст — готовые строки, кнопка одна.
    /// Пустой `text` — важно: поле ввода здесь не нужно, иначе `Enter` уходил бы в набор, а не в «Ок».
    pub fn properties(name: &str, rows: Vec<CheckRow>, context: Option<String>) -> Self {
        let mut dialog = Self::build(
            DialogKind::Properties,
            &format!("Свойства: {name}"),
            String::new(),
            String::new(),
            // «Ок» здесь больше нет: пока применять нечего, кнопка недоступна,
            // а закрыть окно — «Отмена» или `Esc` (`UI.md` §4).
            vec![Choice::Apply, Choice::Cancel],
            context,
        );
        // Курсор стоит на первой галочке: у сведений править нечего, и `Space`
        // на строке «размер» не должен делать вид, что что-то переключает.
        dialog.row_cursor = rows.iter().position(CheckRow::is_check).unwrap_or(0);
        dialog.rows = rows;
        dialog
    }

    /// Конфликт имени: набор кнопок зависит от того, что столкнулось (`FS-SAFETY.md` §4).
    pub fn conflict(source: &str, destination: &str, both_dirs: bool) -> Self {
        let mut choices = vec![Choice::Overwrite, Choice::Skip, Choice::KeepBoth];
        if both_dirs {
            choices.push(Choice::Merge);
        }
        choices.push(Choice::OverwriteAll);
        choices.push(Choice::SkipAll);
        Self::build(
            DialogKind::Conflict,
            "Имя уже занято",
            format!("Заменить «{}»?", destination),
            String::new(),
            choices,
            Some(source.to_string()),
        )
    }

    pub fn insert(&mut self, text: &str) {
        let at = match self.selection.take() {
            Some((start, end)) => {
                self.text.replace_range(start..end, text);
                start
            }
            None => {
                let at = self.caret.min(self.text.len());
                self.text.insert_str(at, text);
                at
            }
        };
        self.caret = at + text.len();
    }

    pub fn backspace(&mut self) {
        if let Some((start, end)) = self.selection.take() {
            self.text.replace_range(start..end, "");
            self.caret = start;
            return;
        }
        let at = self.caret.min(self.text.len());
        if at == 0 {
            return;
        }
        // Стирается целая буква, а не байт: имена бывают и не из ASCII.
        let prev = self.text[..at]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.text.replace_range(prev..at, "");
        self.caret = prev;
    }

    pub fn clear_text(&mut self) {
        self.text.clear();
        self.selection = None;
        self.caret = 0;
    }

    /// Каретка в поле — для отрисовки и для протокола.
    pub fn caret(&self) -> usize {
        self.caret.min(self.text.len())
    }

    /// Поставить каретку (стрелки в поле). `Left`/`Right` двигают на букву.
    pub fn move_caret(&mut self, left: bool) {
        self.selection = None;
        let at = self.caret.min(self.text.len());
        self.caret = if left {
            self.text[..at]
                .char_indices()
                .next_back()
                .map(|(index, _)| index)
                .unwrap_or(0)
        } else {
            self.text[at..]
                .char_indices()
                .nth(1)
                .map(|(index, _)| at + index)
                .unwrap_or(self.text.len())
        };
    }

    /// `Ctrl+A` в поле: выделить всё. Выделение живёт до первого изменения текста.
    pub fn select_all(&mut self) {
        self.caret = self.text.len();
        self.selection = if self.text.is_empty() {
            None
        } else {
            Some((0, self.text.len()))
        };
    }

    /// Выделить имя без расширения — так открывается переименование: чаще меняют
    /// основу, а `.txt` оставляют. Точка в начале (`.hidden`) расширением не считается.
    pub fn select_base(&mut self) {
        let base_end = self
            .text
            .rfind('.')
            .filter(|dot| *dot > 0)
            .unwrap_or(self.text.len());
        self.caret = base_end;
        self.selection = if base_end == 0 {
            None
        } else {
            Some((0, base_end))
        };
    }

    pub fn has_selection(&self) -> bool {
        self.selection.is_some()
    }

    /// `Shift+F6` при открытом переименовании: выделение прыгает «основа ↔ всё имя», как в TC.
    /// Диалог остаётся тем же, текст не меняется — второй заход клавиши не открывает окно заново.
    /// `false` — диалог такого прыжка не знает (создание каталога, маска, путь).
    pub fn toggle_rename_selection(&mut self) -> bool {
        if !matches!(self.kind, DialogKind::Name(NameAction::Rename)) || self.text.is_empty() {
            return false;
        }
        if self.selection == Some((0, self.text.len())) {
            self.select_base();
        } else {
            self.select_all();
        }
        true
    }

    /// Границы выделения — для отрисовки поля.
    pub fn selection(&self) -> Option<(usize, usize)> {
        self.selection
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn move_choice(&mut self, delta: isize) {
        if self.choices.is_empty() {
            return;
        }
        let count = self.choices.len() as isize;
        self.selected = (((self.selected as isize + delta) % count + count) % count) as usize;
    }

    pub fn selected_choice(&self) -> Option<Choice> {
        self.choices.get(self.selected).copied()
    }

    /// Есть ли у диалога поле ввода: подтверждение и конфликт ввода не принимают.
    pub fn has_input(&self) -> bool {
        matches!(
            self.kind,
            DialogKind::Name(_)
                | DialogKind::Mask(_)
                | DialogKind::Filter
                | DialogKind::MassRename
                // Замена цвета — тоже поле: в него вписывают новый HEX.
                | DialogKind::ColorReplace
                | DialogKind::Path
                | DialogKind::Split
                | DialogKind::Attributes
                | DialogKind::Search
                | DialogKind::FindText
                | DialogKind::GotoLine
                | DialogKind::SaveViewAs
                | DialogKind::SaveEditorAs
                | DialogKind::OpenEditorPath
                | DialogKind::ReplaceText
                | DialogKind::Transfer { .. }
        )
    }

    /// См. `DialogKind::is_modal`.
    pub fn is_modal(&self) -> bool {
        self.kind.is_modal()
    }

    /// См. `DialogKind::is_tool_window`.
    pub fn is_tool_window(&self) -> bool {
        self.kind.is_tool_window()
    }

    /// У диалога несколько полей (форма), а не одно.
    pub fn is_form(&self) -> bool {
        // У списка выбора `fields` — это строки списка, а не поля формы;
        // у оглавления — заголовки, а не поля ввода.
        !self.fields.is_empty() && !matches!(self.kind, DialogKind::Pick | DialogKind::Outline)
    }

    /// Есть ли у диалога поле ввода: у подтверждения и конфликта его нет.
    pub fn is_filter(&self) -> bool {
        matches!(self.kind, DialogKind::Filter)
    }

    /// Строки карточки свойств.
    pub fn rows(&self) -> &[CheckRow] {
        &self.rows
    }

    /// Есть ли что показывать таблицей.
    pub fn has_rows(&self) -> bool {
        !self.rows.is_empty()
    }

    /// Номер строки под курсором.
    pub fn row_cursor(&self) -> usize {
        self.row_cursor
    }

    /// Ходить по строкам: `+1` — вниз, `-1` — вверх. Курсор сведений тоже ходит —
    /// иначе `Space` на пустой строке выглядел бы поломкой.
    pub fn step_row(&mut self, delta: isize) {
        // Список сравнения ходит тем же курсором, но по своим строкам.
        if matches!(self.kind, DialogKind::CompareTransfer) {
            if self.compare_lines.is_empty() {
                return;
            }
            let last = self.compare_lines.len() - 1;
            let next = self.row_cursor as isize + delta;
            self.row_cursor = next.clamp(0, last as isize) as usize;
            return;
        }
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let next = self.row_cursor as isize + delta;
        self.row_cursor = next.clamp(0, last as isize) as usize;
    }

    /// Поставить курсор на конкретную строку таблицы свойств (клик мышью по контролу).
    pub fn focus_row(&mut self, index: usize) -> bool {
        let len = if matches!(self.kind, DialogKind::CompareTransfer) {
            self.compare_lines.len()
        } else {
            self.rows.len()
        };
        if index < len {
            self.row_cursor = index;
            true
        } else {
            false
        }
    }

    /// Переключить галочку на конкретной строке (клик по `Checkbox` в окне).
    pub fn toggle_row_at(&mut self, index: usize) -> bool {
        if !self.focus_row(index) {
            return false;
        }
        self.toggle_row()
    }

    /// Стереть последний знак в редактируемой дате под курсором.
    pub fn backspace_row_date(&mut self) -> bool {
        let Some(RowValue::Date { text, .. }) =
            self.rows.get_mut(self.row_cursor).map(|row| &mut row.value)
        else {
            return false;
        };
        text.pop();
        true
    }

    /// Очистить редактируемую дату под курсором (`Ctrl+A` перед вводом новой).
    pub fn clear_row_date(&mut self) -> bool {
        let Some(RowValue::Date { text, .. }) =
            self.rows.get_mut(self.row_cursor).map(|row| &mut row.value)
        else {
            return false;
        };
        text.clear();
        true
    }

    /// Дописать знак формата `ГГГГ-ММ-ДД ЧЧ:ММ` в строку даты под курсором.
    pub fn append_row_date(&mut self, ch: char) -> bool {
        let Some(RowValue::Date { text, .. }) =
            self.rows.get_mut(self.row_cursor).map(|row| &mut row.value)
        else {
            return false;
        };
        if text.chars().count() < 16 {
            text.push(ch);
        }
        true
    }

    /// Переключить галочку под курсором. Сведение не переключается: у него нет
    /// значения, которое можно поставить.
    pub fn toggle_row(&mut self) -> bool {
        let Some(row) = self.rows.get_mut(self.row_cursor) else {
            return false;
        };
        match &mut row.value {
            RowValue::Check { value, .. } => {
                *value = value.toggled();
                true
            }
            // Дату не «переключают»: её вписывают дверью `date`.
            RowValue::Date { .. } | RowValue::Text(_) => false,
        }
    }

    /// Вписать дату в строку по её имени: `no-such-row` и `not-a-date` — отказы. Так дата приходит
    /// из протокола (`dialog date <id> <значение>`) и от кнопки «текущие»; курсор не двигается.
    pub fn set_date(&mut self, id: &str, text: &str) -> Result<(), &'static str> {
        let Some(index) = self.rows.iter().position(|row| row.id == id) else {
            return Err("no-such-row");
        };
        match &mut self.rows[index].value {
            RowValue::Date { text: value, .. } => {
                *value = text.to_string();
                Ok(())
            }
            _ => Err("not-a-date"),
        }
    }

    /// Вписать дату в строку под курсором: `true`, если строка — дата.
    /// Текст не проверяется: разбор календаря — дело того, кто знает формат окна
    /// (`format_time`/`parse_time` в `tn-shell`), а модель показывает ровно то, что вписали.
    pub fn set_row_text(&mut self, text: &str) -> bool {
        let Some(row) = self.rows.get_mut(self.row_cursor) else {
            return false;
        };
        match &mut row.value {
            RowValue::Date { text: value, .. } => {
                *value = text.to_string();
                true
            }
            _ => false,
        }
    }

    /// Применять есть что: хоть одна галочка отличается от той, что была.
    pub fn dirty(&self) -> bool {
        self.rows.iter().any(CheckRow::touched)
    }

    /// Тронутые строки: `(id, поставлено ли)`. По ним собирается патч.
    pub fn touched_rows(&self) -> Vec<(&str, bool)> {
        self.rows
            .iter()
            .filter(|row| row.touched())
            .filter_map(|row| row.check_value().map(|value| (row.id.as_str(), value.is_on())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_state_keeps_utf8_boundaries_for_caret_and_selection() {
        let mut dialog = Dialog::filter("");
        dialog.set_input_state("ёжик".to_string(), 1, Some((1, 5)));
        assert_eq!(dialog.text, "ёжик");
        assert_eq!(dialog.caret(), 0, "байт внутри буквы округляется к её началу");
        assert_eq!(dialog.selection(), Some((0, 4)));
    }

    /// **Режим шаблона виден в форме, а не только дверью протокола**.
    ///
    /// Повод: `search regex on|off` был, а окно включать режим не умело. Четвёртое поле
    /// показывает режим из состояния — значит человек видит, чем искать, до нажатия «Ок».
    #[test]
    fn the_search_form_names_the_template_mode_it_will_use() {
        let off = Dialog::search("/tmp", "*.txt", false);
        assert_eq!(off.field_labels().len(), 4);
        assert_eq!(off.fields()[3], "нет", "по умолчанию шаблон — подстрока");

        let on = Dialog::search("/tmp", "*.txt", true);
        assert_eq!(on.fields()[3], "да", "режим из состояния показан, а не угадан");
        // Поле — настоящее поле формы: `Tab` доходит до него, и оно меняется.
        assert!(on.is_form());
        let mut edited = on.clone();
        assert!(edited.set_field_state(3, "нет".to_string(), 3, None));
        assert_eq!(edited.fields()[3], "нет");
    }

    #[test]
    fn form_input_updates_the_requested_field_without_clobbering_another() {
        let mut dialog = Dialog::search("/tmp", "*.txt", false);
        assert!(dialog.set_field_state(1, "needle".to_string(), 3, Some((1, 4))));
        assert_eq!(dialog.fields()[1], "needle");
        assert_eq!(dialog.text, "*.txt", "неактивное поле не подменяет текст активного");
        assert!(dialog.set_field_state(0, "*.rs".to_string(), 2, None));
        assert_eq!(dialog.text, "*.rs");
        assert_eq!(dialog.caret(), 2);
        assert_eq!(dialog.selection(), None);
    }

    #[test]
    fn editor_overwrite_defaults_to_cancel() {
        let dialog = Dialog::editor_overwrite("note.txt");
        assert_eq!(dialog.selected_choice(), Some(Choice::Cancel));
        assert!(dialog.choices.contains(&Choice::Overwrite));
    }

    #[test]
    fn cleanup_defaults_to_cancel_and_names_every_candidate() {
        let names: Vec<String> = (0..5).map(|n| format!("/dir/.tn-part-{n}")).collect();
        let dialog = Dialog::confirm(ConfirmAction::RecoveryClean, &names);
        assert_eq!(dialog.selected_choice(), Some(Choice::Cancel));
        assert!(dialog.prompt.contains("принадлежность операции не доказана"));
        for name in names { assert!(dialog.prompt.contains(&name)); }
    }

    #[test]
    fn recovery_dismiss_defaults_to_cancel_and_explains_the_limit() {
        let dialog = Dialog::confirm(ConfirmAction::RecoveryDismiss, &["copy · id 1".to_string()]);
        assert_eq!(dialog.selected_choice(), Some(Choice::Cancel));
        assert!(dialog.prompt.contains("не завершает операцию"));
        assert!(dialog.prompt.contains("Другой процесс может ещё работать"));
    }

    #[test]
    fn conflict_offers_merge_only_for_two_directories() {
        let file = Dialog::conflict("/src/a.txt", "/dst/a.txt", false);
        assert!(!file.choices.contains(&Choice::Merge));
        let dirs = Dialog::conflict("/src/a", "/dst/a", true);
        assert!(dirs.choices.contains(&Choice::Merge));
        // «Применить ко всем» есть всегда: иначе большой конфликтный перенос не закончить.
        assert!(file.choices.contains(&Choice::OverwriteAll));
        assert!(file.choices.contains(&Choice::SkipAll));
        assert_eq!(file.selected_choice(), Some(Choice::Overwrite));
        assert_eq!(file.context.as_deref(), Some("/src/a.txt"));
    }

    #[test]
    fn choices_round_trip_by_id_for_protocol_and_config() {
        for choice in [
            Choice::Ok,
            Choice::Cancel,
            Choice::Yes,
            Choice::No,
            Choice::Overwrite,
            Choice::Skip,
            Choice::KeepBoth,
            Choice::Merge,
            Choice::OverwriteAll,
            Choice::SkipAll,
        ] {
            assert_eq!(Choice::from_id(choice.id()), Some(choice), "{choice:?}");
        }
        assert_eq!(Choice::from_id("nope"), None);
    }

    #[test]
    fn text_editing_and_default_button() {
        let mut dialog = Dialog::name(NameAction::Rename, "старое");
        assert_eq!(dialog.selected_choice(), Some(Choice::Ok), "Enter — это «Ок»");
        dialog.clear_text();
        dialog.insert("новое");
        dialog.insert(".txt");
        dialog.backspace();
        assert_eq!(dialog.text, "новое.tx");
        assert!(dialog.has_input());
        let names = vec!["one.txt".to_string(), "two.txt".to_string()];
        assert!(!Dialog::confirm(ConfirmAction::TrashDelete, &names).has_input());
        assert_eq!(
            Dialog::confirm(ConfirmAction::TrashDelete, &names).selected_choice(),
            Some(Choice::Yes)
        );
        dialog.move_choice(1);
        assert_eq!(dialog.selected_choice(), Some(Choice::Cancel));
        dialog.move_choice(1);
        assert_eq!(dialog.selected_choice(), Some(Choice::Ok), "выбор идёт по кругу");
    }

    #[test]
    fn transfer_question_names_sources_and_keeps_destination_in_the_field() {
        let one = Dialog::transfer(false, &["/from/a.txt".to_string()], "/to");
        assert!(one.prompt.contains("/from/a.txt"), "{}", one.prompt);
        assert_eq!(one.text, "/to", "назначение — поле под вопросом");

        let many: Vec<String> = (1..=6).map(|n| format!("/from/f{n}.txt")).collect();
        let prompt = Dialog::transfer(true, &many, "/to").prompt;
        assert!(prompt.contains("6 шт."), "{prompt}");
        assert!(prompt.contains("/from/f5.txt"), "{prompt}");
        assert!(!prompt.contains("f6"), "шестой источник скрыт за многоточием: {prompt}");
        assert!(prompt.contains("В каталог:"), "{prompt}");
    }

    #[test]
    fn join_and_trash_restore_questions_name_their_targets() {
        let join = Dialog::confirm(ConfirmAction::JoinFiles, &["/dir/a.bin".to_string()]);
        assert!(join.prompt.contains("Собрать части в файл"), "{}", join.prompt);
        assert!(join.prompt.contains("/dir/a.bin"), "{}", join.prompt);

        let back = Dialog::confirm(ConfirmAction::TrashRestore, &["/orig/a.txt".to_string()]);
        assert!(back.prompt.contains("Вернуть на место"), "{}", back.prompt);
        assert!(back.prompt.contains("/orig/a.txt"), "{}", back.prompt);
    }

    #[test]
    fn delete_question_names_one_item_and_takes_five_names_then_ellipsis() {
        let empty: Vec<String> = Vec::new();
        assert_eq!(
            Dialog::confirm(ConfirmAction::TrashDelete, &empty).prompt,
            "Отправить в корзину: 0 эл.?"
        );

        let one = vec!["one.txt".to_string()];
        let prompt = Dialog::confirm(ConfirmAction::TrashDelete, &one).prompt;
        assert!(prompt.contains("one.txt"), "{prompt}");
        assert!(!prompt.contains("1 шт."), "одно имя называется прямо: {prompt}");

        let two = vec!["one.txt".to_string(), "two.txt".to_string()];
        let prompt = Dialog::confirm(ConfirmAction::TrashDelete, &two).prompt;
        assert!(prompt.contains("2 шт."), "{prompt}");
        assert!(prompt.contains("one.txt") && prompt.contains("two.txt"), "{prompt}");

        let five: Vec<String> = (1..=5).map(|n| format!("file-{n}.txt")).collect();
        let prompt = Dialog::confirm(ConfirmAction::TrashDelete, &five).prompt;
        assert!(prompt.contains("5 шт."), "{prompt}");
        for name in &five {
            assert!(prompt.contains(name), "{name} потерялось: {prompt}");
        }
        assert!(!prompt.contains('…'), "ровно пять имён — без многоточия: {prompt}");

        let six: Vec<String> = (1..=6).map(|n| format!("file-{n}.txt")).collect();
        let prompt = Dialog::confirm(ConfirmAction::TrashDelete, &six).prompt;
        assert!(prompt.contains("6 шт."), "{prompt}");
        assert!(prompt.contains("file-5.txt"), "{prompt}");
        assert!(!prompt.contains("file-6.txt"), "шестое имя скрыто: {prompt}");
        assert!(prompt.ends_with("\n…"), "переполнение помечено: {prompt}");

        let permanent = Dialog::confirm(ConfirmAction::PermanentDelete, &one).prompt;
        assert!(permanent.contains("Удалить безвозвратно"), "{permanent}");
        assert!(permanent.contains("one.txt"), "{permanent}");
    }

    /// повторный `Shift+F6` при открытом переименовании переключает выделение
    /// «основа ↔ всё имя». Текст и диалог при этом не меняются.
    #[test]
    fn the_second_shift_f6_switches_the_rename_selection() {
        let mut dialog = Dialog::name(NameAction::Rename, "banana.txt");
        assert_eq!(dialog.selection(), Some((0, 6)), "открылся с выделенной основой");
        assert!(dialog.toggle_rename_selection());
        assert_eq!(dialog.selection(), Some((0, 10)), "повтор — всё имя вместе с `.txt`");
        assert_eq!(dialog.text, "banana.txt", "текст не тронут");
        assert!(dialog.toggle_rename_selection());
        assert_eq!(dialog.selection(), Some((0, 6)), "и обратно к основе");

        // Не переименование — прыжка нет: у «Нового каталога» поле остаётся пустым.
        let mut dir = Dialog::name(NameAction::CreateDir, "");
        assert!(!dir.toggle_rename_selection());
        assert!(!dir.has_selection());
    }

    #[test]
    fn rename_typing_replaces_the_base_name_and_keeps_the_extension() {
        // Имя в поле уже есть, поэтому набор заменяет выделенную основу, а не
        // дописывается к ней: без этого переименование давало «banana.txtrenamed».
        let mut dialog = Dialog::name(NameAction::Rename, "banana.txt");
        assert_eq!(dialog.selection(), Some((0, 6)), "выделена основа, не расширение");
        dialog.insert("renamed");
        assert_eq!(dialog.text, "renamed.txt");
        assert!(!dialog.has_selection(), "выделение снимается после первого знака");

        // Дальше набор идёт в каретку: после замены основы она стоит перед `.txt`.
        dialog.insert("!");
        assert_eq!(dialog.text, "renamed!.txt");
        for _ in 0..5 {
            dialog.move_caret(false);
        }
        assert_eq!(dialog.caret(), dialog.text.len());
        dialog.insert("!");
        assert_eq!(dialog.text, "renamed!.txt!");

        // Backspace при выделении стирает выделенное, потом — по букве.
        let mut rename = Dialog::name(NameAction::Rename, "старое.txt");
        rename.backspace();
        assert_eq!(rename.text, ".txt", "стёрлась основа, расширение осталось");
        rename.insert("новое");
        assert_eq!(rename.text, "новое.txt");
        rename.backspace();
        assert_eq!(rename.text, "ново.txt");

        // Пустое поле (новый файл/каталог) ничего не выделяет.
        let dir = Dialog::name(NameAction::CreateDir, "");
        assert!(!dir.has_selection());

        // `.hidden` — это имя, а не расширение: выделяется целиком.
        let mut hidden = Dialog::name(NameAction::Rename, ".hidden");
        assert_eq!(hidden.selection(), Some((0, 7)));
        hidden.select_all();
        hidden.insert("visible");
        assert_eq!(hidden.text, "visible");

        // Ctrl+A выделяет всё, у пустого поля — нечего выделять.
        let mut filter = Dialog::filter("app");
        assert_eq!(filter.selection(), Some((0, 3)), "фильтр открывается выделенным");
        filter.clear_text();
        assert!(!filter.has_selection());
    }
}

#[cfg(test)]
mod properties_tests {
    use super::*;

    /// Карточка свойств: строки двух групп, «Применить» вместо «Ок».
    fn card() -> Dialog {
        Dialog::properties(
            "b.txt",
            vec![
                CheckRow::text("modified", "изменён", "01.12.2026 10:00", RowGroup::System),
                CheckRow::check("u-w", "владелец пишет", Some('w'), CheckValue::On, RowGroup::System),
                CheckRow::check("u-r", "владелец читает", Some('r'), CheckValue::On, RowGroup::System),
                CheckRow::check("u-x", "владелец запускает", Some('x'), CheckValue::Off, RowGroup::System),
                CheckRow::text("name", "имя", "b.txt", RowGroup::Manager),
            ],
            Some("/tmp/b.txt".to_string()),
        )
    }

    #[test]
    fn the_card_opens_clean_with_apply_first() {
        let dialog = card();
        assert_eq!(dialog.kind, DialogKind::Properties);
        assert_eq!(dialog.choices, vec![Choice::Apply, Choice::Cancel]);
        assert_eq!(Choice::Apply.id(), "apply");
        assert_eq!(Choice::Apply.title(), "Применить");
        assert_eq!(Choice::from_id("apply"), Some(Choice::Apply));
        // «Применить» — не кнопка по умолчанию: `Enter` нажимает её только когда
        // есть изменения, и это решает оболочка.
        assert!(!Choice::Apply.is_default());
        assert!(!dialog.dirty(), "открылось — применять нечего");
        assert_eq!(dialog.row_cursor(), 1, "курсор на первой галочке, а не на дате");
    }

    #[test]
    fn the_cursor_toggles_only_checkboxes() {
        let mut dialog = card();
        // Сведения не переключаются: на строке «изменён» `Space` ничего не делает.
        dialog.step_row(-1);
        assert_eq!(dialog.row_cursor(), 0);
        assert!(!dialog.toggle_row());
        assert!(!dialog.dirty());
        // Галочка переключается и делает окно грязным.
        dialog.step_row(1);
        assert!(dialog.toggle_row());
        assert_eq!(dialog.rows()[1].check_value(), Some(CheckValue::Off));
        assert!(dialog.dirty());
        assert_eq!(dialog.touched_rows(), vec![("u-w", false)]);
        // Обратно — снова чисто.
        assert!(dialog.toggle_row());
        assert!(!dialog.dirty());
        assert!(dialog.touched_rows().is_empty());
    }

    #[test]
    fn the_cursor_stops_at_the_edges() {
        let mut dialog = card();
        for _ in 0..50 {
            dialog.step_row(1);
        }
        assert_eq!(dialog.row_cursor(), 4, "ниже последней строки курсор не уходит");
        for _ in 0..50 {
            dialog.step_row(-1);
        }
        assert_eq!(dialog.row_cursor(), 0);
    }

    #[test]
    fn a_mixed_checkbox_toggles_to_on() {
        // Пачка файлов с разными значениями: нажатие ставит, а не снимает —
        // «снять у всех» было бы угадыванием (`UI.md` §11).
        assert_eq!(CheckValue::Mixed.toggled(), CheckValue::On);
        assert_eq!(CheckValue::Mixed.glyph(), "[-]");
        assert_eq!(CheckValue::id(CheckValue::Mixed), "mixed");
    }
}
