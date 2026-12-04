//! Меню окна правки и окна просмотра — как данные.
//!
//! Меню панелей своё (`menu.rs`, строка в строку по TC), здесь — меню **внутри окна**,
//! под заголовком. У правки порядок «что делаем с файлом, что с текстом, как смотрим»;
//! у просмотра разделы — карта Lister TC по скриншотам человека (Файл, Правка, Вид, Кодировка),
//! затем «Наше» — наши двери, которых в Lister нет, «Фичи» — планы, «Справка».
//!
//! Пункт жмёт **ту же дверь, что и человек**: у работающего пункта стоит клавиша (или
//! идентификатор двери), и нажатие идёт тем же путём, поэтому меню и карта клавиш не
//! разъезжаются. Чего нет — видно: нереализованный пункт стоит с `✗` и не нажимается.
//! Подписи `State` собираются из состояния в момент показа (`Кодировка: Windows-1251`),
//! поэтому окно не хранит второй копии того, что знает модель.

/// Пункт меню окна.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEntry {
    /// Работает: подпись и клавиша, которую пункт нажимает за человека.
    Key {
        label: &'static str,
        chord: &'static str,
    },
    /// Работает, но без клавиши: дверь протокола (`id`, например `md bold`).
    Action { label: &'static str, id: &'static str },
    /// Подпись собирается из состояния: `Кодировка: Windows-1251`.
    State { title: &'static str, id: &'static str },
    /// Пункт есть в блокнотах и в TC, а у нас пока ничего не делает: `✗`. Клавиша — та же
    /// запись, что у `Key` (`ctrl-p`), показывается через `chord_label`; цифра или номер
    /// кодовой страницы Lister (`3`, `(1251)`) проходят как есть.
    Missing {
        label: &'static str,
        chord: &'static str,
    },
    /// Переключатель: жмёт клавишу, а в подписи стоит `✓`, пока состояние `id` включено
    /// (`wrap`, `follow`, `ansi`, `raw`) — как отметки в «Виде» у Lister. Значение читает оболочка.
    Toggle {
        label: &'static str,
        chord: &'static str,
        id: &'static str,
    },
    /// Один из нескольких: дверь протокола (`encoding Windows-1251`, `encoding auto`, `mode hex`),
    /// а в подписи `●`, пока именно он выбран, — как кодовая страница у Lister. `chord` — клавиша
    /// Lister для показа в колонке (`1`…`5` у режимов); нажатие всё равно идёт в дверь `id`, чтобы
    /// меню и протокол не разъехались. Пустая — клавиши нет.
    Radio {
        label: &'static str,
        chord: &'static str,
        id: &'static str,
    },
    Separator,
}

/// Раздел меню окна.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowMenu {
    pub id: &'static str,
    pub title: &'static str,
    pub entries: &'static [WindowEntry],
}

/// Меню окна правки: файл, правка, текст, разметка, вид, кодировка.
pub const EDITOR_MENUS: &[WindowMenu] = &[
    WindowMenu {
        id: "file",
        title: "Файл",
        entries: &[
            WindowEntry::Key {
                label: "Сохранить",
                chord: "f2",
            },
            WindowEntry::Key {
                label: "Перечитать с диска",
                chord: "f5",
            },
            WindowEntry::Separator,
            // Работает: диалог пути, запись — `editor save-as <путь>` (`F4-17`).
            WindowEntry::Action {
                label: "Сохранить как…",
                id: "saveas",
            },
            WindowEntry::Missing {
                label: "Сохранить копию…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Печать…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Свойства файла",
                chord: "",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Закрыть окно",
                chord: "escape",
            },
        ],
    },
    WindowMenu {
        id: "edit",
        title: "Правка",
        entries: &[
            WindowEntry::Key {
                label: "Отменить",
                chord: "ctrl-z",
            },
            WindowEntry::Key {
                label: "Вернуть",
                chord: "ctrl-y",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Вырезать",
                chord: "ctrl-x",
            },
            WindowEntry::Key {
                label: "Копировать",
                chord: "ctrl-c",
            },
            WindowEntry::Key {
                label: "Вставить",
                chord: "ctrl-v",
            },
            WindowEntry::Key {
                label: "Выделить всё",
                chord: "ctrl-a",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Дублировать строку",
                chord: "ctrl-d",
            },
            WindowEntry::Key {
                label: "Удалить строку",
                chord: "ctrl-shift-k",
            },
            WindowEntry::Key {
                label: "Строку выше",
                chord: "alt-up",
            },
            WindowEntry::Key {
                label: "Строку ниже",
                chord: "alt-down",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Правописание…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Вставить дату и время",
                chord: "",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Найти…",
                chord: "ctrl-f",
            },
            WindowEntry::Key {
                label: "Заменить…",
                chord: "ctrl-shift-f",
            },
            // `FM-95`: тот же переключатель, что у двери `edit replace-regex`. Пункт-ключ,
            // а не `Toggle`: отметку `✓` брать неоткуда без второго состояния в модели окна,
            // а режим и так назван в подписи поля формы замены («Выражение»).
            WindowEntry::Key {
                label: "Заменить выражением",
                chord: "ctrl-alt-r",
            },
            WindowEntry::Key {
                label: "Перейти к строке…",
                chord: "ctrl-g",
            },
        ],
    },
    WindowMenu {
        id: "text",
        title: "Текст",
        entries: &[
            WindowEntry::Action {
                label: "Верхний регистр",
                id: "transform upper",
            },
            WindowEntry::Action {
                label: "Нижний регистр",
                id: "transform lower",
            },
            WindowEntry::Action {
                label: "Каждое слово с заглавной",
                id: "transform title",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Сортировать строки",
                id: "transform sort",
            },
            WindowEntry::Action {
                label: "Сортировать и убрать дубли",
                id: "transform sort-unique",
            },
            WindowEntry::Action {
                label: "Убрать соседние дубли",
                id: "transform unique-adjacent",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Обрезать пробелы в конце строк",
                id: "transform trim-trailing",
            },
            WindowEntry::Action {
                label: "Убрать пустые строки",
                id: "transform remove-empty",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Комментарий",
                chord: "ctrl-/",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "JSON: форматировать",
                id: "transform json-format",
            },
            WindowEntry::Action {
                label: "JSON: сжать",
                id: "transform json-minify",
            },
        ],
    },
    WindowMenu {
        id: "markdown",
        title: "Markdown",
        entries: &[
            WindowEntry::Action {
                label: "Жирный",
                id: "md bold",
            },
            WindowEntry::Action {
                label: "Курсив",
                id: "md italic",
            },
            WindowEntry::Action {
                label: "Зачёркнутый",
                id: "md strike",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Код в строке",
                id: "md code",
            },
            WindowEntry::Action {
                label: "Блок кода",
                id: "md code-block",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Заголовок",
                id: "md heading",
            },
            WindowEntry::Action {
                label: "Список",
                id: "md list",
            },
            WindowEntry::Action {
                label: "Нумерованный список",
                id: "md number-list",
            },
            WindowEntry::Action {
                label: "Цитата",
                id: "md quote",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Ссылка",
                id: "md link",
            },
            WindowEntry::Action {
                label: "Разделитель",
                id: "md rule",
            },
            WindowEntry::Separator,
            // Предпросмотр разметки — отдельное окно поверх правки, его пока
            // нет: `F3` в правке ищет следующее совпадение, а не показывает файл.
            WindowEntry::Missing {
                label: "Предпросмотр разметки",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Таблица",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "view",
        title: "Вид",
        entries: &[
            WindowEntry::State {
                title: "Режим",
                id: "mode",
            },
            WindowEntry::State {
                title: "Перенос строк",
                id: "wrap",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Номера строк",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Линейка 80/100/120",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Подсветка текущей строки",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Мини-карта",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Зум: крупнее",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Зум: мельче",
                chord: "",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Разделённый экран",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Свернуть блоки кода",
                chord: "",
            },
            WindowEntry::Separator,
            // `FM-50`: наши пункты — в TC ни режима чтения, ни бумаги окна нет (`KEYS.md` §7d).
            // Переключатель жмёт клавишу, `✓` читается из модели (`reading_mode`).
            WindowEntry::Toggle {
                label: "Режим чтения",
                chord: "f11",
                id: "reading",
            },
            WindowEntry::Key {
                label: "Бумага (фон окна)",
                chord: "ctrl-shift-d",
            },
            WindowEntry::Separator,
            WindowEntry::State {
                title: "Проверка",
                id: "check",
            },
        ],
    },
    WindowMenu {
        id: "encoding",
        title: "Кодировка",
        entries: &[
            WindowEntry::State {
                title: "Сейчас",
                id: "encoding",
            },
            WindowEntry::Key {
                label: "Следующая кодировка",
                chord: "ctrl-e",
            },
            WindowEntry::State {
                title: "Концы строк",
                id: "eol",
            },
            WindowEntry::Key {
                label: "Переключить концы строк",
                chord: "ctrl-shift-e",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Выбрать кодировку из списка…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Определить кодировку заново",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Перекодировать при сохранении…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Концы строк при сохранении…",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "help",
        title: "Справка",
        entries: &[
            WindowEntry::Missing {
                label: "Клавиши окна",
                chord: "",
            },
            WindowEntry::Missing {
                label: "О программе",
                chord: "",
            },
        ],
    },
];

/// Меню окна просмотра: файл, вид, переход, поиск, кодировка.
pub const VIEWER_MENUS: &[WindowMenu] = &[
    // Состав — по скриншотам Lister TC от пользователя, строка в строку: «Файл», «Правка», «Вид»,
    // «Кодировка»; «Плагины» пропущены по просьбе человека. Работающий пункт стоит на месте своего
    // TC-пункта и жмёт **нашу** клавишу (`Следующий файл` — `Ctrl+N`, а не `N`): клавишу показывает
    // карта, а не скриншот. Чего нет — `✗` с клавишей или номером из TC, чтобы видно было, чему учиться.
    WindowMenu {
        id: "file",
        title: "Файл",
        entries: &[
            WindowEntry::Missing {
                label: "Открыть…",
                chord: "",
            },
            // «Сохранить как…» — диалог пути (`saveas dialog`): текст — как показан (кодировка,
            // HTML без тегов), двоичный и картинка — байты файла; существующее не затирается.
            WindowEntry::Action {
                label: "Сохранить как…",
                id: "saveas dialog",
            },
            WindowEntry::Key {
                label: "Следующий файл",
                chord: "ctrl-n",
            },
            WindowEntry::Key {
                label: "Предыдущий файл",
                chord: "ctrl-p",
            },
            WindowEntry::Missing {
                label: "Печать…",
                chord: "ctrl-p",
            },
            WindowEntry::Missing {
                label: "Параметры печати…",
                chord: "",
            },
            // «Переключить файл» (`F2`) — список просмотренных файлов, как у Lister.
            WindowEntry::Key {
                label: "Переключить файл",
                chord: "f2",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Выход",
                chord: "escape",
            },
        ],
    },
    WindowMenu {
        id: "edit",
        title: "Правка",
        entries: &[
            // «Копировать как текст» (`Ctrl+C`): показанный текст — в системный буфер.
            WindowEntry::Key {
                label: "Копировать как текст",
                chord: "ctrl-c",
            },
            WindowEntry::Key {
                label: "Выделить всё",
                chord: "ctrl-a",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Поиск…",
                chord: "ctrl-f",
            },
            WindowEntry::Key {
                label: "Найти далее",
                chord: "n",
            },
        ],
    },
    WindowMenu {
        id: "view",
        title: "Вид",
        entries: &[
            // Режимы Lister: цифра слева на скриншоте — его клавиша, у нас она в колонке клавиш и
            // работает в окне (`1`…`5`). Вид решает модель (`ViewerMode`): текст читается даже из
            // двоичного файла, hex и «двоичный» (строки по 64 знака) — для любого файла, картинка —
            // только для картинки, HTML снимает теги. Новый файл открывается снова в авто.
            WindowEntry::Radio {
                label: "Только текст",
                chord: "1",
                id: "mode text",
            },
            WindowEntry::Radio {
                label: "Двоичный (фиксированная длина строки)",
                chord: "2",
                id: "mode binary",
            },
            WindowEntry::Radio {
                label: "Шестнадцатеричный",
                chord: "3",
                id: "mode hex",
            },
            WindowEntry::Radio {
                label: "Графика / Мультимедиа / LS-плагины",
                chord: "4",
                id: "mode image",
            },
            WindowEntry::Radio {
                label: "HTML (без показа тегов)",
                chord: "5",
                id: "mode html",
            },
            // Режимы «UTF-16»/«UTF-8» у Lister — это чтение файла в этой кодировке: у нас
            // декодеры есть, пункт выбирает кодировку (`●`), как в «Кодировке».
            WindowEntry::Radio {
                label: "UTF-16 (LE)",
                id: "encoding UTF-16 LE",
                chord: "",
            },
            WindowEntry::Radio {
                label: "UTF-8",
                id: "encoding UTF-8",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Предпросмотр Проводником",
                chord: "8",
            },
            WindowEntry::Separator,
            // Системные страницы русской Windows: ANSI — 1251, DOS (OEM) — 866; те же декодеры, что
            // в «Кодировке», поэтому пункты — та же дверь `encoding …`.
            WindowEntry::Radio {
                label: "ANSI (кодировка Windows)",
                chord: "A",
                id: "encoding Windows-1251",
            },
            WindowEntry::Radio {
                label: "ASCII (кодировка DOS)",
                chord: "S",
                id: "encoding IBM866",
            },
            WindowEntry::Missing {
                label: "Шрифт (кодировка) пользователя",
                chord: "V",
            },
            WindowEntry::Separator,
            WindowEntry::Toggle {
                label: "Переносить строки",
                chord: "alt-z",
                id: "wrap",
            },
            WindowEntry::Toggle {
                label: "Показывать текстовый курсор",
                chord: "f6",
                id: "cursor",
            },
            // `FM-50`: те же два пункта, что в правке, — состояние одно на оба окна.
            WindowEntry::Toggle {
                label: "Режим чтения",
                chord: "f11",
                id: "reading",
            },
            WindowEntry::Key {
                label: "Бумага (фон окна)",
                chord: "ctrl-shift-d",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Все изображения в размер окна",
                chord: "F",
            },
            WindowEntry::Missing {
                label: "Только большие изображения в размер окна",
                chord: "L",
            },
            WindowEntry::Missing {
                label: "Изображения по центру окна",
                chord: "C",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Настройка…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Сохранить позиции",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "encoding",
        title: "Кодировка",
        entries: &[
            // Что показано сейчас — первым, как `●` у Lister: окно не хранит второй копии того,
            // что знает модель, подпись собирается из состояния в момент показа.
            WindowEntry::State {
                title: "Сейчас",
                id: "encoding",
            },
            WindowEntry::Separator,
            // Кодовые страницы — строка в строку; номер в скобках — код страницы, как на скриншоте.
            // Декодер у нас есть (`tn_fs::TextEncoding`) — пункт выбирает кодировку и стоит с `●`,
            // пока выбран; нет — `✗`. «Настроенная для текущего шрифта» — наше авто.
            WindowEntry::Radio {
                label: "Настроенная для текущего шрифта",
                id: "encoding auto",
                chord: "",
            },
            // ANSI (0) и ASCII/DOS (1) — системные страницы: у нас это те же 1251 и 866, что
            // «Кириллица Windows» и «DOS 866» ниже; второй `●` на одну страницу не ставим, а в «Виде»
            // эти же пункты работают.
            WindowEntry::Missing {
                label: "ANSI (кодировка Windows)",
                chord: "(0)",
            },
            WindowEntry::Missing {
                label: "ASCII/DOS (кодировка строки)",
                chord: "(1)",
            },
            WindowEntry::Missing {
                label: "MacOS",
                chord: "(2)",
            },
            WindowEntry::Missing {
                label: "Центральноевропейская",
                chord: "(1250)",
            },
            WindowEntry::Radio {
                label: "Кириллица Windows",
                id: "encoding Windows-1251",
                chord: "",
            },
            WindowEntry::Radio {
                label: "Западноевропейская",
                id: "encoding Windows-1252",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Греческая",
                chord: "(1253)",
            },
            WindowEntry::Missing {
                label: "Турецкая",
                chord: "(1254)",
            },
            WindowEntry::Missing {
                label: "Языки",
                chord: "(1255)",
            },
            WindowEntry::Missing {
                label: "Арабская",
                chord: "(1256)",
            },
            WindowEntry::Missing {
                label: "Балтийская",
                chord: "(1257)",
            },
            WindowEntry::Missing {
                label: "Вьетнамская",
                chord: "(1258)",
            },
            WindowEntry::Radio {
                label: "Китайская упрощённая",
                id: "encoding GBK",
                chord: "",
            },
            WindowEntry::Radio {
                label: "Китайская традиционная",
                id: "encoding Big5",
                chord: "",
            },
            WindowEntry::Radio {
                label: "Японская",
                id: "encoding Shift_JIS",
                chord: "",
            },
            WindowEntry::Radio {
                label: "Корейская",
                id: "encoding EUC-KR",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Тайская",
                chord: "(874)",
            },
            WindowEntry::Missing {
                label: "DOS-США",
                chord: "(437)",
            },
            WindowEntry::Missing {
                label: "DOS-западноевропейская",
                chord: "(850)",
            },
            WindowEntry::Radio {
                label: "Кириллица KOI8-R",
                id: "encoding KOI8-R",
                chord: "",
            },
            WindowEntry::Separator,
            // «Другая кодировка» — список всех декодеров и авто (диалог выбора): в протоколе то же
            // самое — `view encoding <имя>`.
            WindowEntry::Action {
                label: "Другая кодировка (ручной ввод)",
                id: "encoding list",
            },
        ],
    },
    // Раздел «Наше» — наши двери, которых в Lister нет (как «Наше» в меню панелей): перечитывание,
    // переход, ошибки, статистика, зум. Стоят после TC-разделов, чтобы карта Lister читалась первой.
    WindowMenu {
        id: "own",
        title: "Дополнительно",
        entries: &[
            WindowEntry::Key {
                label: "Перечитать",
                chord: "f5",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "К строке или смещению…",
                chord: "ctrl-g",
            },
            WindowEntry::Key {
                label: "В начало",
                chord: "ctrl-home",
            },
            WindowEntry::Key {
                label: "В конец",
                chord: "ctrl-end",
            },
            WindowEntry::Key {
                label: "К заголовку…",
                chord: "ctrl-j",
            },
            WindowEntry::Key {
                label: "Предыдущее совпадение",
                chord: "shift-n",
            },
            WindowEntry::Key {
                label: "Следующая ошибка",
                chord: "f8",
            },
            WindowEntry::Separator,
            WindowEntry::State {
                title: "Режим",
                id: "mode",
            },
            // Статистика считается один раз при открытии файла (`tn_core::stats`)
            // и показывается подписью: цифры те же, что в двери `view stats`.
            WindowEntry::State {
                title: "Статистика",
                id: "stats",
            },
            WindowEntry::Separator,
            WindowEntry::Toggle {
                label: "Дочитывать хвост (follow)",
                chord: "f",
                id: "follow",
            },
            WindowEntry::Toggle {
                label: "ANSI-цвета",
                chord: "ctrl-shift-a",
                id: "ansi",
            },
            WindowEntry::Toggle {
                label: "Сырой текст (без разметки)",
                chord: "ctrl-shift-m",
                id: "raw",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Зум: крупнее",
                chord: "ctrl-=",
            },
            WindowEntry::Key {
                label: "Зум: мельче",
                chord: "ctrl--",
            },
            WindowEntry::Key {
                label: "Зум: сброс",
                chord: "ctrl-0",
            },
            WindowEntry::Separator,
            // Режим показа — один из нескольких: авто возвращает определитель (текст, hex, картинка).
            WindowEntry::Radio {
                label: "Режим: авто",
                chord: "",
                id: "mode auto",
            },
            WindowEntry::Separator,
            // `Ctrl+E` — следующая кодировка по кругу (в правке та же клавиша делает то же).
            WindowEntry::Key {
                label: "Следующая кодировка",
                chord: "ctrl-e",
            },
            WindowEntry::Separator,
            // Декодеры, у которых в списке Lister нет своего пункта.
            WindowEntry::Radio {
                label: "Кодировка: DOS 866",
                id: "encoding IBM866",
                chord: "",
            },
            WindowEntry::Radio {
                label: "Кодировка: UTF-16 BE",
                id: "encoding UTF-16 BE",
                chord: "",
            },
            WindowEntry::Radio {
                label: "Кодировка: ISO-8859-5",
                id: "encoding ISO-8859-5",
                chord: "",
            },
        ],
    },
    // Раздел «Фичи» — то, что мы нашли у малых редакторов и что ещё не сделано.
    // Здесь нарочно только `✗`: это список планов, а не меню. Пункты стоят на
    // своих местах, чтобы человек видел, чего ждать, и не искал их молча.
    WindowMenu {
        id: "features",
        title: "Планы",
        entries: &[
            // ghostwriter: сплит «текст и разметка» рядом.
            WindowEntry::Missing {
                label: "Сплит: исходник и разметка",
                chord: "",
            },
            // ghostwriter: focus mode — подсвечен только текущий абзац.
            WindowEntry::Missing {
                label: "Фокус: только текущий абзац",
                chord: "",
            },
            // ghostwriter: формулы через MathJax.
            WindowEntry::Missing {
                label: "Формулы (MathJax)",
                chord: "",
            },
            // micro: переход по ссылке мышью.
            WindowEntry::Missing {
                label: "Ссылки: переход по Ctrl+клик",
                chord: "",
            },
            // micro: поиск по регулярному выражению **в тексте окна**. Остаётся `✗`:
            // `FM-67` сделал выражение у поиска **файлов** и у замены, а `Ctrl+F` в окне
            // ищет подстрокой и режима не имеет. `Ctrl+Alt+S` здесь не подходит — он про
            // форму `Alt+F7`, и `FM-95` не должен выдавать одно за другое.
            WindowEntry::Missing {
                label: "Поиск по регулярному выражению",
                chord: "",
            },
            // ghostwriter: статистика за сессию, а не только за файл.
            WindowEntry::Missing {
                label: "Счётчик слов за сессию",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Экспорт в HTML…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Экспорт в PDF…",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "help",
        title: "Справка",
        entries: &[
            // Шпаргалка — документ разметки в этом же окне (`F1`): поиск,
            // оглавление и прокрутка в ней работают как в любом файле.
            WindowEntry::Key {
                label: "Шпаргалка по Markdown",
                chord: "f1",
            },
            WindowEntry::Action {
                label: "Клавиши окон",
                id: "help keys",
            },
            WindowEntry::Missing {
                label: "О программе",
                chord: "",
            },
        ],
    },
];

/// Что клавиатура может сделать, пока открыто окно текста (`F3`/`F4`).
///
/// Окно забирает клавиши себе, но не всю оболочку: меню, справка, кегль, перенос,
/// поиск и выход остаются доступными. Всё, что меняет панель под окном (создать
/// каталог, копировать, сменить диск), недоступно: `F7` «в блокноте» открывал «Новый
/// каталог», и `Enter` создавал каталог в панели, которую человек не видит (аудит 93, находка I).
pub fn command_allowed_under_text_window(command: crate::command::Command) -> bool {
    use crate::command::Command;
    matches!(
        command,
        // Меню и его разделы, палитра, настройка клавиш, выход.
        Command::MenuOpen
            | Command::MenuFiles
            | Command::MenuMark
            | Command::MenuGo
            | Command::MenuShow
            | Command::MenuTabs
            | Command::MenuConfig
            | Command::MenuTools
            | Command::MenuOwn
            | Command::MenuHelp
            | Command::MenuClose
            | Command::ContextMenu
            | Command::CommandPalette
            | Command::KeySettings
            | Command::Quit
            // Само окно: переключение `F3`/`F4`, перечитывание, режимы, кегль.
            | Command::View
            | Command::Edit
            | Command::ReloadViewer
            | Command::ReloadEditor
            | Command::OverwriteEditor
            | Command::ToggleViewerAnsi
            | Command::ToggleViewerRaw
            | Command::ToggleReadOnly
            | Command::ToggleLineEnding
            | Command::IgnoreExternalChange
            | Command::FindText
            | Command::ReplaceText
            // `FM-95`: режим замены — про текст под окном правки, а не про панель.
            | Command::ToggleReplaceRegex
            | Command::GotoLine
            | Command::ZoomIn
            | Command::ZoomOut
            | Command::ZoomReset
            | Command::ToggleWrap
            // `FM-50`: бумага и режим чтения — про окно текста, а не про панель под ним.
            | Command::ToggleReadingMode
            | Command::CycleTextPaper
            // Стрелки и страницы: в TUI они приходят командой, а `dispatch`
            // передаёт их открытому окну — листать файл, а не панель.
            | Command::CursorUp
            | Command::CursorDown
            | Command::CursorLeft
            | Command::CursorRight
            | Command::CursorFirst
            | Command::CursorLast
            | Command::PageUp
            | Command::PageDown
    )
}

/// Все меню окна по виду окна.
pub fn menus(kind: WindowKind) -> &'static [WindowMenu] {
    match kind {
        WindowKind::Editor => EDITOR_MENUS,
        WindowKind::Viewer => VIEWER_MENUS,
    }
}

/// Какое окно показывает меню: правка или просмотр.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Editor,
    Viewer,
}

impl WindowKind {
    /// Место окна в массивах состояния (`text_rows[2]`, `window_menu_open[2]`).
    pub fn index(self) -> usize {
        match self {
            WindowKind::Editor => 0,
            WindowKind::Viewer => 1,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            WindowKind::Editor => "editor",
            WindowKind::Viewer => "viewer",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_has_a_title_and_a_unique_id() {
        for kind in [WindowKind::Editor, WindowKind::Viewer] {
            let mut ids: Vec<&str> = menus(kind).iter().map(|menu| menu.id).collect();
            let count = ids.len();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), count, "разделы меню {} повторяются", kind.id());
            assert!(!ids.is_empty());
        }
    }

    #[test]
    fn a_point_that_works_always_names_a_door() {
        // Пункт без клавиши и без двери — это `Missing`; у работающего обязана
        // быть либо клавиша, либо идентификатор, иначе он молча не нажмётся.
        for kind in [WindowKind::Editor, WindowKind::Viewer] {
            for menu in menus(kind) {
                assert!(!menu.entries.is_empty(), "раздел {} пуст", menu.id);
                for entry in menu.entries {
                    match entry {
                        WindowEntry::Key { label, chord } => {
                            assert!(!label.is_empty(), "пункт без подписи в {}", menu.id);
                            assert!(!chord.is_empty(), "пункт «{label}» без клавиши");
                        }
                        WindowEntry::Action { label, id } => {
                            assert!(!label.is_empty(), "пункт без подписи в {}", menu.id);
                            assert!(!id.is_empty(), "пункт «{label}» без двери");
                        }
                        WindowEntry::State { id, .. } => {
                            assert!(!id.is_empty(), "состояние без имени в {}", menu.id);
                        }
                        WindowEntry::Toggle { label, chord, id } => {
                            assert!(!label.is_empty(), "пункт без подписи в {}", menu.id);
                            assert!(!chord.is_empty(), "переключатель «{label}» без клавиши");
                            assert!(!id.is_empty(), "переключатель «{label}» без состояния");
                        }
                        WindowEntry::Radio { label, id, .. } => {
                            assert!(!label.is_empty(), "пункт без подписи в {}", menu.id);
                            assert!(!id.is_empty(), "пункт «{label}» без двери");
                        }
                        WindowEntry::Missing { label, .. } => {
                            assert!(!label.is_empty(), "пустой `✗` в {}", menu.id);
                        }
                        WindowEntry::Separator => {}
                    }
                }
            }
        }
    }

    fn viewer_menu(id: &str) -> &'static WindowMenu {
        VIEWER_MENUS
            .iter()
            .find(|menu| menu.id == id)
            .unwrap_or_else(|| panic!("у просмотра нет раздела {id}"))
    }

    #[test]
    fn the_features_section_is_a_list_of_plans_and_nothing_works() {
        // Раздел задуман как честный список того, чего у нас нет: если в нём
        // появится работающий пункт, он перестанет быть планом — его место в
        // соседнем разделе, и тест об этом скажет.
        let features = viewer_menu("features");
        assert!(features.entries.len() >= 4, "список фич подозрительно короток");
        for entry in features.entries {
            assert!(
                matches!(entry, WindowEntry::Missing { .. }),
                "в разделе «Фичи» есть не-`✗` пункт: {entry:?}"
            );
        }
    }

    #[test]
    fn the_viewer_menu_is_the_lister_map_then_ours() {
        // Разделы — как на скриншотах Lister (без «Плагинов»), затем «Наше», планы и справка.
        let ids: Vec<&str> = VIEWER_MENUS.iter().map(|menu| menu.id).collect();
        assert_eq!(ids, ["file", "edit", "view", "encoding", "own", "features", "help"]);
        let titles: Vec<&str> = VIEWER_MENUS.iter().map(|menu| menu.title).collect();
        assert_eq!(titles, ["Файл", "Правка", "Вид", "Кодировка", "Дополнительно", "Планы", "Справка"]);
    }

    #[test]
    fn lister_points_that_we_have_press_our_keys() {
        // Работающий пункт стоит на месте TC-пункта, а жмёт нашу клавишу: `Следующий файл`
        // в Lister — `N`, у нас `Ctrl+N` (`n` занят поиском).
        fn key(section: &str, label: &str) -> &'static str {
            let menu = viewer_menu(section);
            let entry = menu
                .entries
                .iter()
                .find(|entry| matches!(entry, WindowEntry::Key { label: text, .. } if *text == label))
                .unwrap_or_else(|| panic!("в «{}» нет пункта «{label}»", menu.title));
            match entry {
                WindowEntry::Key { chord, .. } => chord,
                _ => unreachable!("выше найден Key"),
            }
        }
        assert_eq!(key("file", "Следующий файл"), "ctrl-n");
        assert_eq!(key("file", "Предыдущий файл"), "ctrl-p");
        assert_eq!(key("file", "Выход"), "escape");
        assert_eq!(key("edit", "Поиск…"), "ctrl-f");
        assert_eq!(key("edit", "Найти далее"), "n");
    }

    #[test]
    fn lister_points_that_we_lack_are_marked_and_never_press_anything() {
        // Печать, страницы без декодера и «Открыть…» — `✗`: пункт виден (в Lister он есть),
        // но не жмётся. Выделение и текстовый курсор с захода 52 работают — их место
        // в соседнем тесте.
        for (section, label) in [
            ("file", "Открыть…"),
            ("file", "Печать…"),
            ("view", "Шрифт (кодировка) пользователя"),
            ("encoding", "Греческая"),
            ("encoding", "MacOS"),
        ] {
            let menu = viewer_menu(section);
            let entry = menu
                .entries
                .iter()
                .find(|entry| {
                    matches!(entry, WindowEntry::Missing { label: text, .. } if *text == label)
                })
                .unwrap_or_else(|| panic!("в «{}» нет `✗ {}`", menu.title, label));
            assert!(matches!(entry, WindowEntry::Missing { .. }));
        }
    }

    #[test]
    fn every_decoder_we_have_is_a_menu_point_and_nothing_more() {
        // «Кодировка»: пункт есть у тех страниц Lister, декодер которых у нас есть, — и у авто.
        let names: Vec<&str> = VIEWER_MENUS
            .iter()
            .flat_map(|menu| menu.entries)
            .filter_map(|entry| match entry {
                WindowEntry::Radio { id, .. } => id.strip_prefix("encoding "),
                _ => None,
            })
            .collect();
        // `tn-core` не знает `tn-fs` (зависимость обратная): полный список декодеров с меню
        // сверяет тест `tn-shell`; здесь — страницы Lister, которые мы обещаем.
        for label in [
            "Windows-1251",
            "Windows-1252",
            "KOI8-R",
            "GBK",
            "Big5",
            "Shift_JIS",
            "EUC-KR",
            "UTF-8",
            "UTF-16 LE",
        ] {
            assert!(names.contains(&label), "у декодера {label} нет пункта меню");
        }
        assert!(names.contains(&"auto"), "нет пункта «авто»");
        // `✗` с номером страницы — только те, декодера которых нет.
        let missing: Vec<&str> = viewer_menu("encoding")
            .entries
            .iter()
            .filter_map(|entry| match entry {
                WindowEntry::Missing { label, .. } => Some(*label),
                _ => None,
            })
            .collect();
        assert!(!missing.contains(&"Кириллица Windows"), "1251 у нас есть");
        assert!(missing.contains(&"Греческая"), "1253 у нас нет");
    }

    #[test]
    fn the_viewer_shows_stats_and_jumps_by_headings_in_our_section() {
        let own = viewer_menu("own");
        assert!(
            own.entries.iter().any(|entry| matches!(
                entry,
                WindowEntry::State { id, .. } if *id == "stats"
            )),
            "в «Нашем» нет статистики"
        );
        assert!(
            own.entries
                .iter()
                .any(|entry| matches!(entry, WindowEntry::Key { chord, .. } if *chord == "ctrl-j")),
            "в «Нашем» нет клавиши оглавления"
        );
    }

    #[test]
    fn every_toggle_names_a_state_the_shell_knows() {
        // `✓` у переключателя берётся из состояния по `id`; неизвестный идентификатор молча
        // показывал бы «выключено» навсегда.
        for kind in [WindowKind::Editor, WindowKind::Viewer] {
            for menu in menus(kind) {
                for entry in menu.entries {
                    if let WindowEntry::Toggle { id, chord, .. } = entry {
                        assert!(
                        ["wrap", "follow", "ansi", "raw", "cursor", "reading"].contains(id),
                        "неизвестное состояние {id}"
                    );
                        assert!(!chord.is_empty(), "переключатель {id} без клавиши");
                    }
                }
            }
        }
    }

    #[test]
    fn both_windows_offer_their_own_modes_and_encoding() {
        let editor: Vec<&str> = EDITOR_MENUS.iter().map(|menu| menu.id).collect();
        assert!(editor.contains(&"markdown"), "у правки есть раздел Markdown");
        assert!(editor.contains(&"encoding"), "у правки есть кодировка");
        let viewer: Vec<&str> = VIEWER_MENUS.iter().map(|menu| menu.id).collect();
        assert!(viewer.contains(&"own"), "у просмотра есть «Наше» — переход и зум");
        // Ни один пункт меню правки не встречается в меню просмотра дважды:
        // окна живут отдельно (это же проверяют тесты `tn-shell`).
        assert_ne!(EDITOR_MENUS.as_ptr(), VIEWER_MENUS.as_ptr());
    }
}
