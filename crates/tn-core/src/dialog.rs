//! Диалоги как данные: имя, маска, подтверждение, конфликт.
//!
//! Модель здесь, отрисовка — в рендере. Пока диалог открыт, он забирает ввод
//! (`INVARIANTS.md` I20): `type` идёт в поле, `Enter` — «Ок»/«Да», `Escape` — отмена.
//! Никакой диалог не выполняет операцию сам: он возвращает выбор, исполняет оболочка.

/// Поля формы массового переименования: подписи в порядке ввода.
pub const RENAME_FIELD_LABELS: [&str; 5] = ["Префикс", "Суффикс", "Найти", "Заменить", "Счётчик"];

/// Поля формы поиска файлов (`Alt+F7`): маска, текст в содержимом, подкаталоги.
pub const SEARCH_FIELD_LABELS: [&str; 3] = [
    "Маска (*.rs;*.toml)",
    "Текст в содержимом (пусто — только по маске)",
    "С подкаталогами (да/нет)",
];

/// Что делает диалог имени.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameAction {
    CreateDir,
    CreateFile,
    Rename,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Name(NameAction),
    Mask(MaskAction),
    Confirm(ConfirmAction),
    Conflict,
    /// Быстрый фильтр: текст применяется к списку сразу, как его набирают (`KEYS.md` §6).
    Filter,
    /// Массовое переименование: форма из пяти полей и превью под ней.
    ///
    /// Перенос из первой версии (`fm-ui/views/mass_rename.rs`): та же форма —
    /// префикс, суффикс, найти, заменить, счётчик, — и превью, которое
    /// пересчитывается на каждый набор.
    MassRename,
    /// HEX-цвет в редакторе: замена всех вхождений одного цвета другим.
    ///
    /// Перенос из первой версии (`fm-ui/views/editor/colors.rs`): там цвет
    /// выбирали пикером, у нас — строкой HEX в диалоге. Пикер gpui-kit живёт в
    /// отдельном всплывающем окне, а его у нас нет; диалог делает то же действие
    /// и проверяется протоколом.
    ColorReplace,
    /// Отчёт: суммы, итог сравнения, проверка — только чтение, одна кнопка «Ок».
    Report,
    /// Разбиение файла: одно поле — размер части.
    Split,
    /// Права доступа: одно поле — `rwxr-xr-x` или `755`.
    Attributes,
    /// Поиск файлов (`Alt+F7`): форма из трёх полей — маска, текст в содержимом,
    /// «с подкаталогами». Итог приходит отдельным списком (`Pick`).
    Search,
    /// Список с выбором: история, избранное, диски, цепочки навигации.
    ///
    /// Пункты лежат в `fields` (строки), курсор — в `pick`. Поле ввода при этом
    /// не активно: `has_input` для списка — ложь.
    Pick,
    /// Путь в заголовке панели: одна строка текста, `Enter` ведёт панель туда.
    Path,
    /// Свойства элемента: только чтение, одна кнопка «Ок».
    ///
    /// Перенос из первой версии (`fm-fs::properties` + `fm-ui/views/properties.rs`):
    /// строки собирает оболочка, диалог их показывает и ничего не меняет.
    Properties,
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
        }
    }

    /// Кнопка по умолчанию для `Enter`: у подтверждения — «Да», у остальных «Ок».
    pub fn is_default(self) -> bool {
        matches!(self, Choice::Ok | Choice::Yes)
    }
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
    /// Выделенный кусок поля (границы в байтах). Первый же набор заменяет его.
    ///
    /// Так открывается переименование: имя уже набрано, и человек печатает новое,
    /// а не стирает старое по буквам.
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
                | DialogKind::Path => dialog.select_all(),
                DialogKind::Search => {}
                DialogKind::Confirm(_)
                | DialogKind::Conflict
                | DialogKind::Properties
                | DialogKind::Report
                | DialogKind::Pick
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

    pub fn confirm(action: ConfirmAction, count: usize) -> Self {
        let (title, prompt, keep) = match action {
            ConfirmAction::TrashDelete => (
                "Удалить",
                format!("Отправить в корзину: {count} эл.?"),
                "В корзину",
            ),
            ConfirmAction::PermanentDelete => (
                "Удалить окончательно",
                format!("Удалить безвозвратно: {count} эл.?"),
                "Удалить",
            ),
        };
        let _ = keep;
        Self::build(
            DialogKind::Confirm(action),
            title,
            prompt,
            String::new(),
            vec![Choice::Yes, Choice::No],
            None,
        )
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

    /// Форма поиска файлов: маска, текст в содержимом, «с подкаталогами».
    ///
    /// Наследство Total Commander: `Alt+F7` открывает форму, а не сразу обход —
    /// иначе маску не задать, а поиск по всему диску без маски бесполезен.
    pub fn search(root: &str, mask: &str) -> Self {
        let mut dialog = Self::build(
            DialogKind::Search,
            "Поиск файлов",
            format!("Где искать: {root}"),
            mask.to_string(),
            vec![Choice::Ok, Choice::Cancel],
            Some(root.to_string()),
        );
        dialog.labels = &SEARCH_FIELD_LABELS;
        dialog.fields = vec![mask.to_string(), String::new(), "да".to_string()];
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
    ///
    /// Активное поле берётся из `text`: набор живёт в нём (там же каретка и
    /// выделение), а в форме лежат остальные. Так «что видно» и «что посчитает
    /// модель» — одно и то же, даже если поле ещё не покинули.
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

    /// Свойства элемента: заголовок — имя, текст — готовые строки, кнопка одна.
    ///
    /// Пустой `text` — важно: поле ввода здесь не нужно, иначе `Enter` уходил бы
    /// в набор, а не в «Ок».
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
        if !matches!(self.kind, DialogKind::Pick) {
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

    /// Поставить курсор списка на строку по номеру с нуля (цифра `1`…`9`).
    ///
    /// `true` — строка есть. Номер за пределом списка не двигает ничего: цифра
    /// в коротком списке не должна выбирать «что-нибудь».
    pub fn pick_to(&mut self, index: usize) -> bool {
        if index < self.fields.len() {
            self.pick = index;
            true
        } else {
            false
        }
    }

    pub fn properties(name: &str, body: String, context: Option<String>) -> Self {
        Self::build(
            DialogKind::Properties,
            &format!("Свойства: {name}"),
            body,
            String::new(),
            vec![Choice::Ok],
            context,
        )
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
        )
    }

    /// У диалога несколько полей (форма), а не одно.
    pub fn is_form(&self) -> bool {
        // У списка выбора `fields` — это строки списка, а не поля формы.
        !self.fields.is_empty() && !matches!(self.kind, DialogKind::Pick)
    }

    /// Есть ли у диалога поле ввода: у подтверждения и конфликта его нет.
    pub fn is_filter(&self) -> bool {
        matches!(self.kind, DialogKind::Filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!Dialog::confirm(ConfirmAction::TrashDelete, 2).has_input());
        assert_eq!(
            Dialog::confirm(ConfirmAction::TrashDelete, 2).selected_choice(),
            Some(Choice::Yes)
        );
        dialog.move_choice(1);
        assert_eq!(dialog.selected_choice(), Some(Choice::Cancel));
        dialog.move_choice(1);
        assert_eq!(dialog.selected_choice(), Some(Choice::Ok), "выбор идёт по кругу");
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
