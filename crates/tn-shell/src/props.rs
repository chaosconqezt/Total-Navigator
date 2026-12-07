//! Свойства, атрибуты, размеры частей и правила массового переименования.
//! Строки для окон и план операций: `tn-fs` знает, что менять, а как это назвать человеку —
//! знает оболочка.

use super::*;

/// Что ответить на операцию: конфликт и ошибка должны быть слышны, а не тонуть в `ok`.
///
/// Текст собирает движок (`OpReport::summary`), состояние считает он же (`OpReport::state`): здесь
/// только перевод в `Outcome`. Второй сборки строки в оболочке больше нет — иначе правила расходились
/// бы молча.
pub(crate) fn report_outcome(report: &OpReport) -> Outcome {
    if report.state() == tn_fs::OpState::Done {
        return Outcome::Done;
    }
    // Итог, который нельзя назвать словами движка (например, `partial` без остатка и без ошибки),
    // всё равно называется: молчание читалось бы как «всё хорошо».
    Outcome::Error(
        report
            .summary()
            .unwrap_or_else(|| state_word(report.state()).to_string()),
    )
}

/// Журнал и `last_op` используют одно состояние отчёта, а не угадывают по `Outcome::Error`.
pub(crate) fn journal_result_state(result: &Result<OpReport, FsError>) -> &'static str {
    match result {
        Err(FsError::Canceled) => "canceled",
        Err(_) => "failed",
        Ok(report) if report.pending.is_some() => "pending",
        Ok(report) => state_word(report.state()),
    }
}

/// Слово состояния для протокола и строки статуса: одно и то же во всех дверях.
/// Итог операции словом — одно место на `state`, отчёт и протокол.
pub fn state_word(state: tn_fs::OpState) -> &'static str {
    match state {
        tn_fs::OpState::Done => "done",
        tn_fs::OpState::Canceled => "canceled",
        tn_fs::OpState::Failed => "failed",
        tn_fs::OpState::Partial => "partial",
    }
}

/// Правило из полей формы: порядок полей задан `dialog::RENAME_FIELD_LABELS`.
pub(crate) fn rule_of(fields: &[String]) -> tn_fs::massrename::RenameRule {
    let at = |index: usize| fields.get(index).cloned().unwrap_or_default();
    let counter = match tn_fs::massrename::parse_counter(&at(4)) {
        tn_fs::massrename::CounterParse::Value(counter) => Some(counter),
        _ => None,
    };
    tn_fs::massrename::RenameRule {
        prefix: at(0),
        suffix: at(1),
        find: at(2),
        replace: at(3),
        counter,
    }
}

/// Сколько строк превью показывать до «ещё N» — как в диалоге первой версии.
pub(crate) const MASS_RENAME_PREVIEW: usize = 8;

/// Текст превью массового переименования: по строке на элемент — что станет с именами
/// и что мешает операции.
pub(crate) fn mass_rename_text(plan: &tn_fs::massrename::RenamePlan) -> String {
    use tn_fs::massrename::RenameStatus;
    if plan.items.is_empty() {
        return "Нечего переименовывать.".to_string();
    }
    let mut lines = Vec::new();
    if plan.case_sensitivity == tn_fs::massrename::CaseSensitivity::Unknown {
        lines.push(
            "! Регистр тома неизвестен; возможна коллизия. No-replace может дать частичный итог."
                .to_string(),
        );
    }
    for item in plan.items.iter().take(MASS_RENAME_PREVIEW) {
        let mark = match item.status {
            RenameStatus::Change => "→",
            RenameStatus::Unchanged => "=",
            RenameStatus::Invalid | RenameStatus::Duplicate | RenameStatus::Taken => "!",
        };
        lines.push(format!("{} {} {}", item.source.name, mark, item.to));
    }
    if plan.items.len() > MASS_RENAME_PREVIEW {
        lines.push(format!("… ещё {}", plan.items.len() - MASS_RENAME_PREVIEW));
    }
    lines.push(format!(
        "изменится: {} · занято или недопустимо: {}",
        plan.changes(),
        plan.blocked()
    ));
    if plan.is_blocked() {
        lines.push("Есть занятые имена: так переименовать нельзя.".to_string());
    }
    lines.join("\n")
}

/// Строки карточки свойств: сперва система, потом менеджер (`UI.md` §6).
///
/// «Система» — то, что знает ОС: даты и биты атрибутов, набор свой у каждой платформы
/// (Windows: четыре бита и три даты, *nix: девять бит прав и один «изменён»).
/// «Менеджер» — наше сведение: путь, отметка, том, фильтр. Права и атрибуты
/// показываются только там, где они есть: пустая строка «атрибуты: —» врала бы.
/// Если отмечено несколько файлов, разное значение показывается словом «разное»
/// (`UI.md` §5): одна галочка не может врать про каждый файл.
pub(crate) fn properties_rows(
    objects: &[tn_fs::properties::FileProperties],
    paths: &[PathBuf],
    marked: &[String],
    filter: &str,
) -> Vec<CheckRow> {
    let time = |value: Option<std::time::SystemTime>| {
        value
            .map(format_time)
            .unwrap_or_else(|| DATE_NONE.to_string())
    };
    let mut rows = Vec::new();
    // Система — то, что отдаёт ОС: тип, размер, владелец, даты, биты.
    let kinds: Vec<String> = objects
        .iter()
        .map(|props| kind_title(props.kind).to_string())
        .collect();
    rows.push(CheckRow::text(
        "kind",
        "тип",
        differ(&kinds),
        RowGroup::System,
    ));
    let sizes: Vec<String> = objects
        .iter()
        .map(|props| format!("{} ({} байт)", human_size(props.size), props.size))
        .collect();
    rows.push(CheckRow::text(
        "size",
        "размер",
        differ(&sizes),
        RowGroup::System,
    ));
    // Даты: на Windows их три, на *nix одна — «изменён» (создание и открытие POSIX
    // не хранит, и прочерк вместо даты обещал бы лишнее). Правится только
    // «изменён»: `std::fs::File::set_times`, дата создания — показ.
    let modified: Vec<String> = objects.iter().map(|props| time(props.modified)).collect();
    rows.push(CheckRow::date(
        "modified",
        "изменён",
        differ(&modified),
        RowGroup::System,
    ));
    if objects.iter().any(|props| props.created.is_some()) {
        let created: Vec<String> = objects.iter().map(|props| time(props.created)).collect();
        rows.push(CheckRow::text(
            "created",
            "создан",
            differ(&created),
            RowGroup::System,
        ));
    }
    if objects.iter().any(|props| props.accessed.is_some()) {
        let accessed: Vec<String> = objects.iter().map(|props| time(props.accessed)).collect();
        rows.push(CheckRow::text(
            "opened",
            "открыт",
            differ(&accessed),
            RowGroup::System,
        ));
    }
    // Владелец и цель ссылки: по пачке через `differ` — общий владелец или общая
    // цель видны сразу, а расхождение честно помечается как «разное».
    let owners: Vec<String> = paths
        .iter()
        .filter_map(|path| tn_fs::link::owner(path))
        .map(|owner| format!("uid {owner}"))
        .collect();
    if !owners.is_empty() && owners.len() == paths.len() {
        rows.push(CheckRow::text(
            "owner",
            "владелец",
            differ(&owners),
            RowGroup::System,
        ));
    }
    if !objects.is_empty() && objects.iter().all(|props| props.link_target.is_some()) {
        let targets: Vec<String> = objects
            .iter()
            .filter_map(|props| {
                props
                    .link_target
                    .as_deref()
                    .map(|target| target.display().to_string())
            })
            .collect();
        rows.push(CheckRow::text(
            "target",
            "ссылка на",
            differ(&targets),
            RowGroup::System,
        ));
    }
    #[cfg(windows)]
    {
        // Четыре бита Windows: буквы те же, что в текстовом диалоге атрибутов.
        // По пачке — по маскам: есть хотя бы у одного (`or`) и у всех (`and`);
        // ни там, ни там — значение «разное».
        if let Some(masks) = read_masks(paths) {
            let and = masks.iter().fold(!0u32, |acc, mask| acc & mask);
            let or = masks.iter().fold(0u32, |acc, mask| acc | mask);
            for (id, label, letter, bit) in [
                (
                    "readonly",
                    "только чтение",
                    'r',
                    tn_fs::attributes::READONLY,
                ),
                ("hidden", "скрытый", 'h', tn_fs::attributes::HIDDEN),
                ("system", "системный", 's', tn_fs::attributes::SYSTEM),
                ("archive", "архивный", 'a', tn_fs::attributes::ARCHIVE),
            ] {
                let value = if or & bit == 0 {
                    CheckValue::Off
                } else if and & bit != 0 {
                    CheckValue::On
                } else {
                    CheckValue::Mixed
                };
                rows.push(CheckRow::check(
                    id,
                    label,
                    Some(letter),
                    value,
                    RowGroup::System,
                ));
            }
        }
    }
    #[cfg(unix)]
    {
        // Девять бит прав: три роли по три буквы, каждая — своя галочка. Тройка
        // в одной строке означала бы три состояния в одном контроле.
        if let Some(modes) = read_modes(paths) {
            let and = modes.iter().fold(0o777u32, |acc, mode| acc & mode);
            let or = modes.iter().fold(0u32, |acc, mode| acc | mode);
            for (role, title, shift) in [
                ("u", "владелец", 6u32),
                ("g", "группа", 3),
                ("o", "остальные", 0),
            ] {
                for (letter, verb, bit) in [
                    ('r', "читает", 0b100u32),
                    ('w', "пишет", 0b010),
                    ('x', "запускает", 0b001),
                ] {
                    let mask = bit << shift;
                    let value = if or & mask == 0 {
                        CheckValue::Off
                    } else if and & mask != 0 {
                        CheckValue::On
                    } else {
                        CheckValue::Mixed
                    };
                    rows.push(CheckRow::check(
                        &format!("{role}-{letter}"),
                        &format!("{title} {verb}"),
                        Some(letter),
                        value,
                        RowGroup::System,
                    ));
                }
            }
        }
    }
    // Менеджер — то, что знает только наш продукт. Имя сюда не повторяется: оно
    // в заголовке окна, и второй раз то же значение не пишется (`UI.md` §5).
    let directories: Vec<String> = paths
        .iter()
        .filter_map(|path| path.parent().map(|parent| parent.display().to_string()))
        .collect();
    rows.push(CheckRow::text(
        "path",
        "путь",
        differ(&directories),
        RowGroup::Manager,
    ));
    rows.push(CheckRow::text(
        "marked",
        "отмечен",
        differ(marked),
        RowGroup::Manager,
    ));
    // Том и фильтр — то, чего не скажет ни один файл: это наше сведение о панели.
    // Том — корень, который система считает отдельным: `volume_root` отдаёт сам
    // путь, если ни один диск не подошёл, и врать про «том» тогда не надо.
    let volumes: Vec<String> = paths
        .iter()
        .filter_map(|path| {
            let root = tn_fs::drives::volume_root(path);
            (root != *path).then(|| root.display().to_string())
        })
        .collect();
    if !volumes.is_empty() && volumes.len() == paths.len() {
        rows.push(CheckRow::text(
            "volume",
            "том",
            differ(&volumes),
            RowGroup::Manager,
        ));
    }
    rows.push(CheckRow::text(
        "filter",
        "фильтр",
        if filter.is_empty() {
            "нет".to_string()
        } else {
            filter.to_string()
        },
        RowGroup::Manager,
    ));
    rows
}

/// Одно значение на все объекты или слово «разное»: так пачка файлов честно показывает и
/// совпадение, и расхождение — вместо значения, которое верно только для первого файла.
pub(crate) fn differ(values: &[String]) -> String {
    let Some(first) = values.first() else {
        return DATE_NONE.to_string();
    };
    if values.iter().all(|value| value == first) {
        first.clone()
    } else {
        "разное".to_string()
    }
}

/// Подпись типа элемента: одна и та же в свойствах и в ошибках.
pub(crate) fn kind_title(kind: tn_fs::properties::FileKind) -> &'static str {
    use tn_fs::properties::FileKind;
    match kind {
        FileKind::File => "файл",
        FileKind::Directory => "каталог",
        FileKind::Symlink => "символическая ссылка",
        FileKind::Other => "другое",
    }
}

/// Патч для одного файла: только тронутое, поверх того, что у него есть сейчас.
/// Пишем не «значение из окна», а **изменение**: у пачки файлов галочка может показывать
/// «разное», и записать её как «выключено» значило бы стереть атрибут у тех, у кого он был.
/// Поэтому старт — текущие биты файла, а из строк берутся только тронутые.
pub(crate) fn patch_for(
    path: &Path,
    rows: &[CheckRow],
) -> Result<tn_fs::attributes::AttributePatch, String> {
    use tn_core::dialog::RowValue;
    use tn_fs::attributes::AttributePatch;
    let mut patch = AttributePatch::default();
    let touched: Vec<&CheckRow> = rows.iter().filter(|row| row.touched()).collect();
    // Даты: текст разбирает окно, модель его только хранит.
    for row in &touched {
        if let RowValue::Date { text, .. } = &row.value {
            let when = parse_time(text).ok_or_else(|| format!("bad-date: {}", row.id))?;
            match row.id.as_str() {
                "modified" => {
                    patch.times = Some(tn_fs::attributes::TimePatch {
                        modified: Some(when),
                    })
                }
                // «Создан» — показ: `std` эту дату не пишет, и молча
                // проигнорированная правка была бы хуже отказа.
                "created" => return Err("not-supported: created".to_string()),
                _ => {}
            }
        }
    }
    // База патча — текущие биты файла. Не прочитались — отказ: нулевая база
    // стёрла бы остальные биты при изменении одной галочки.
    #[cfg(windows)]
    if touched.iter().any(|row| matches!(row.letter, Some('r' | 'h' | 's' | 'a'))) {
        let mut attributes = tn_fs::attributes::read(path)
            .map_err(|_| format!("bad-attributes: {}", path.display()))?;
        let mut changed = false;
        for row in &touched {
            let Some(letter) = row.letter else {
                continue;
            };
            let on = row.check_value().map(CheckValue::is_on).unwrap_or(false);
            match letter {
                'r' => attributes.readonly = on,
                'h' => attributes.hidden = on,
                's' => attributes.system = on,
                'a' => attributes.archive = on,
                _ => continue,
            }
            changed = true;
        }
        if changed {
            patch.attributes = Some(attributes);
        }
    }
    #[cfg(unix)]
    if touched.iter().any(|row| unix_bit(&row.id).is_some()) {
        let mut mode = tn_fs::link::permissions(path)
            .ok_or_else(|| format!("bad-permissions: {}", path.display()))?
            .mode
            & 0o777;
        let mut changed = false;
        for row in &touched {
            let Some(bit) = unix_bit(&row.id) else {
                continue;
            };
            if row.check_value().map(CheckValue::is_on).unwrap_or(false) {
                mode |= bit;
            } else {
                mode &= !bit;
            }
            changed = true;
        }
        if changed {
            patch.permissions = Some(mode);
        }
    }
    // Ни Windows, ни Unix: патч с датами и без битов, `path` в нём не участвует.
    #[cfg(not(any(windows, unix)))]
    let _ = path;
    Ok(patch)
}

/// Маски атрибутов всех целей: `None`, если хоть один файл не прочитался.
#[cfg(windows)]
pub(crate) fn read_masks(paths: &[PathBuf]) -> Option<Vec<u32>> {
    let masks: Vec<u32> = paths
        .iter()
        .filter_map(|path| tn_fs::attributes::read(path).ok())
        .map(|attributes| attributes.mask())
        .collect();
    (masks.len() == paths.len()).then_some(masks)
}

/// Девять бит прав всех целей: `None`, если хоть один файл не прочитался.
#[cfg(unix)]
pub(crate) fn read_modes(paths: &[PathBuf]) -> Option<Vec<u32>> {
    let modes: Vec<u32> = paths
        .iter()
        .filter_map(|path| tn_fs::link::permissions(path))
        .map(|perms| perms.mode & 0o777)
        .collect();
    (modes.len() == paths.len()).then_some(modes)
}

/// Бит прав из имени строки: `u-r` → `0o400`, `o-x` → `0o001`.
#[cfg(unix)]
pub(crate) fn unix_bit(id: &str) -> Option<u32> {
    let mut parts = id.split('-');
    let shift = match parts.next()? {
        "u" => 6,
        "g" => 3,
        "o" => 0,
        _ => return None,
    };
    let bit = match parts.next()? {
        "r" => 0b100,
        "w" => 0b010,
        "x" => 0b001,
        _ => return None,
    };
    Some(bit << shift)
}

/// Размер части из строки: `700K`, `2M`, `1024` — байты, килобайты, мегабайты.
pub(crate) fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let (digits, factor) = match text.chars().last()? {
        'K' | 'k' => (&text[..text.len() - 1], 1024u64),
        'M' | 'm' => (&text[..text.len() - 1], 1024 * 1024),
        'G' | 'g' => (&text[..text.len() - 1], 1024 * 1024 * 1024),
        _ => (text, 1),
    };
    let value: u64 = digits.trim().parse().ok()?;
    // `99999999999G` — уже не размер: без проверки умножение переполняло `u64`
    // (в отладочной сборке паника, в выпускной — молча неверная часть файла).
    value.checked_mul(factor).filter(|size| *size > 0)
}

/// Свободное место для нижней строки: `12.3 Гб`, а не `12.3 GiB`. Единицы и порядок — как у
/// сводки панели (`0 Б из 243 Кб`): обе подписи стоят в одной строке, и разные школы записи
/// выглядели бы как разные числа. Своя копия, а не `tn_fs::quick::size_text`: та не выходит из крейта.
pub(crate) fn free_text(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = bytes as f64;
    if bytes < 1024 {
        return format!("{bytes} Б");
    }
    if value < KIB * KIB {
        return format!("{:.0} Кб", value / KIB);
    }
    if value < KIB * KIB * KIB {
        return format!("{:.1} Мб", value / (KIB * KIB));
    }
    format!("{:.1} Гб", value / (KIB * KIB * KIB))
}
