//! Даты и имена для экрана: разбор и печать местного времени без зависимостей. В системе время
//! UTC, а человек читает и вводит свои часы; здесь обе стороны перевода.

use super::*;

/// Имя как на экране: каталоги с завершающей `/`, как в `docs/HEADLESS.md` §4.
pub(crate) fn display_name(entry: &tn_core::entry::FileEntry) -> String {
    if entry.is_dir() || entry.kind() == EntryKind::Parent {
        format!("{}/", entry.display())
    } else {
        entry.display().to_string()
    }
}

/// Дата без внешних зависимостей: `2026-11-29 14:07` по местному времени машины.
/// Прочерк вместо даты: пустое место читалось бы как «строки нет».
pub(crate) const DATE_NONE: &str = "—";

/// Разбор даты окна: `ГГГГ-ММ-ДД ЧЧ:ММ` или `ГГГГ-ММ-ДД`. Часы и минуты — **местное** время, ровно
/// как их печатает `format_time`: окно не может показывать одно время, а записывать другое. Номер
/// дня проверяется обратным пересчётом: `2026-02-31` — отказ, а не «третье марта».
pub(crate) fn parse_time(text: &str) -> Option<std::time::SystemTime> {
    let local = parse_local_secs(text)?;
    let offset = offset_for_local(local);
    from_secs(local - offset)
}

/// Разбор при известном поясе — чистая часть, которую проверяет тест на любом
/// поясе машины: `offset` — секунды восточнее Гринвича.
#[cfg(test)]
pub(crate) fn parse_time_with(text: &str, offset: i64) -> Option<std::time::SystemTime> {
    from_secs(parse_local_secs(text)? - offset)
}

/// Введённая дата как секунды от эпохи «по местным часам», ещё без перевода в UTC. Номер дня
/// проверяется обратным пересчётом: `2026-02-31` — отказ, а не «третье марта».
pub(crate) fn parse_local_secs(text: &str) -> Option<i64> {
    let text = text.trim();
    let (date, clock) = match text.split_once(' ') {
        Some((date, clock)) => (date, Some(clock.trim())),
        None => (text, None),
    };
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if !(1601..=9999).contains(&year) {
        return None;
    }
    let (hour, minute) = match clock {
        Some(clock) => {
            let mut parts = clock.split(':');
            let hour: i64 = parts.next()?.parse().ok()?;
            let minute: i64 = parts.next()?.parse().ok()?;
            if parts.next().is_some() || !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
                return None;
            }
            (hour, minute)
        }
        None => (0, 0),
    };
    let days = days_from_civil(year, month, day);
    if civil_from_days(days) != (year, month, day) {
        return None;
    }
    Some(days * 86_400 + hour * 3600 + minute * 60)
}

/// Отметка времени из секунд со знаком: до эпохи — вычитанием, а не насыщением.
pub(crate) fn from_secs(seconds: i64) -> Option<std::time::SystemTime> {
    if seconds >= 0 {
        Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds as u64))
    } else {
        std::time::UNIX_EPOCH.checked_sub(std::time::Duration::from_secs(seconds.unsigned_abs()))
    }
}

/// Пояс для введённой местной даты: в UTC она ещё не переведена, поэтому пояс спрашивается дважды
/// — по «дате, прочитанной как UTC» и по её же переводу. Двух хватает везде, кроме часа перевода
/// часов: там местное время неоднозначно или не существует, и брать первый сходящийся пояс честнее.
pub(crate) fn offset_for_local(local: i64) -> i64 {
    let first = local_offset(local);
    let second = local_offset(local - first);
    if second == first {
        first
    } else {
        local_offset(local - second)
    }
}

/// Число дней от 1970-01-01 — обратный к `civil_from_days` (тот же счёт эпох).
pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Показ времени файла: `ГГГГ-ММ-ДД ЧЧ:ММ` по **местному** времени машины. Так делают все
/// менеджеры (Explorer применяет пояс к отметке NTFS, TC держит внутри UTC): UTC на экране человек
/// читает как ошибку на величину пояса — для Москвы на три часа.
pub(crate) fn format_time(time: std::time::SystemTime) -> String {
    let secs = secs_of(time);
    format_time_at(secs, local_offset(secs))
}

/// Секунды от эпохи со знаком: время до 1970 года тоже имеет дату, и подпись
/// «1969-12-31 23:59» на все такие файлы была бы выдумкой, а не датой.
pub(crate) fn secs_of(time: std::time::SystemTime) -> i64 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(error) => -(error.duration().as_secs() as i64),
    }
}

/// Смещение пояса машины для отметки в UTC; система не ответила — ноль (UTC),
/// чтобы дата осталась датой, а не прочерком.
pub(crate) fn local_offset(utc_secs: i64) -> i64 {
    tn_platform::time::local_offset(utc_secs).unwrap_or(0)
}

/// Показ при известном поясе — чистая часть: `offset` в секундах восточнее
/// Гринвича, поэтому тест проверяет показ на любом поясе машины.
pub(crate) fn format_time_at(utc_secs: i64, offset: i64) -> String {
    let secs = utc_secs + offset;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

/// Гражданская дата из числа дней от 1970-01-01 (алгоритм Х. Хиннанта).
pub(crate) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
