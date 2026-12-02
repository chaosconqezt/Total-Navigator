//! Пояс машины: на сколько местное время отличается от UTC.
//!
//! Файловые времена хранятся в UTC, а человек читает и вводит **местное** — так делают
//! все менеджеры (Explorer применяет пояс к отметке NTFS перед показом, TC держит внутри
//! UTC), иначе показ UTC читается как ошибка на величину пояса.
//!
//! Единица — смещение **в секундах восточнее Гринвича** для конкретного момента: пояс
//! зависит от даты (летнее время), поэтому нужна отметка, а не «пояс вообще». Москва
//! `+10800`, Берлин `+3600` зимой и `+7200` летом. Зависимостей не добавляем: на unix
//! смещение уже в `struct tm` (`tm_gmtoff`), на Windows — разница между «местным,
//! прочитанным как UTC» и самой отметкой. Нет ответа — `None`, а не ноль (ноль = Гринвич).

#![allow(unsafe_code)]

/// Смещение местного времени от UTC в секундах для отметки `utc_secs`
/// (секунды от 1970-01-01 UTC, могут быть отрицательными — файлы до эпохи).
///
/// `None` — система не ответила (нет данных о поясе, отказ вызова).
pub fn local_offset(utc_secs: i64) -> Option<i64> {
    #[cfg(unix)]
    {
        unix_offset(utc_secs)
    }
    #[cfg(windows)]
    {
        windows_offset(utc_secs)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = utc_secs;
        None
    }
}

/// `localtime_r` раскладывает отметку по полям **местного** времени и заодно
/// кладёт в `tm_gmtoff` смещение этого момента от UTC — второй вызов не нужен.
#[cfg(unix)]
fn unix_offset(utc_secs: i64) -> Option<i64> {
    let stamp: libc::time_t = libc::time_t::try_from(utc_secs).ok()?;
    let mut fields = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: указатель на нашу неинициализированную структуру и на наш `stamp`;
    // `localtime_r` только пишет в них и возвращает указатель на структуру или
    // пустой указатель. Глобальное состояние не читается и не меняется.
    let filled = unsafe { !libc::localtime_r(&stamp, fields.as_mut_ptr()).is_null() };
    if !filled {
        return None;
    }
    // SAFETY: вызов сообщил об успехе — структура заполнена целиком.
    let fields = unsafe { fields.assume_init() };
    // `tm_gmtoff` — `c_long`: на 64-битных это уже `i64`, на 32-битных `i32`,
    // поэтому «лишнее» на одной цели — нужное на другой.
    #[allow(clippy::useless_conversion)]
    let offset = i64::try_from(fields.tm_gmtoff).ok()?;
    Some(offset)
}

/// Windows: `_localtime64_s` даёт поля местного времени, `_mkgmtime64` читает их
/// обратно так, будто они были UTC. Разница двух отметок — смещение пояса
/// (включая летнее время), ровно как `tm_gmtoff` на unix.
#[cfg(windows)]
fn windows_offset(utc_secs: i64) -> Option<i64> {
    let mut fields = Tm::default();
    // SAFETY: указатели ведут на наши переменные нужного типа; CRT только пишет
    // поля и возвращает код (0 — успех). Отметка не выходит за `i64`.
    let code = unsafe { _localtime64_s(&mut fields, &utc_secs) };
    if code != 0 {
        return None;
    }
    // Структуру передаём копией: `_mkgmtime64` вправе нормализовать поля, а нам
    // она больше не нужна.
    let mut as_utc = fields;
    // SAFETY: `_mkgmtime64` читает поля из нашего экземпляра и возвращает
    // отметку; -1 — отказ.
    let local_as_utc = unsafe { _mkgmtime64(&mut as_utc) };
    if local_as_utc == -1 {
        return None;
    }
    Some(local_as_utc - utc_secs)
}

/// Раскладка времени MSVC: девять `int`, порядок полей задан `<time.h>`.
/// Своя структура, а не чужой крейт: полей девять, и они не менялись с 1990-х.
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Tm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
}

// `///` в `extern`-блоках rustdoc не документирует и ругается, поэтому пояснения
// стоят здесь: `_localtime64_s` кладёт местное время в `Tm` и отвечает `errno`
// (0 — успех); `_mkgmtime64` переводит `Tm`, прочитанную как UTC, в отметку.
#[cfg(windows)]
unsafe extern "C" {
    fn _localtime64_s(fields: *mut Tm, stamp: *const i64) -> i32;
    fn _mkgmtime64(fields: *mut Tm) -> i64;
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    // `libc` этого вызова в нашей версии не объявляет, а без него пояс остался
    // бы в кэше с прошлого теста: объявляем сами — сигнатура без аргументов.
    unsafe extern "C" {
        fn tzset();
    }

    /// Пояс на машине теста: `TZ` выставляется до первого разбора, `tzset`
    /// сбрасывает кэш — иначе тест зависел бы от того, чем занят прогон.
    ///
    /// Замок обязателен: `TZ` — общая переменная процесса, а тесты идут
    /// потоками; без него один тест снимал бы пояс, пока другой его проверяет.
    static ZONE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_zone<T>(zone: &str, body: impl FnOnce() -> T) -> T {
        let _held = ZONE_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
        // SAFETY: внутри замка `TZ` трогает только этот код; окружение процесса
        // до вызова `tzset` не читается.
        unsafe { std::env::set_var("TZ", zone) };
        // SAFETY: `tzset` объявлен как `unsafe` из-за глобального кэша пояса;
        // других потоков, читающих пояс, в этом тесте нет.
        unsafe { tzset() };
        let result = body();
        // SAFETY: то же, что выше: возвращаем пояс, с которым прогон начался.
        unsafe { std::env::remove_var("TZ") };
        // SAFETY: сброс кэша после возврата переменной.
        unsafe { tzset() };
        result
    }

    #[test]
    fn the_offset_follows_the_zone_and_its_summer_time() {
        // 2026-03-04 05:06 UTC — зима в Европе.
        let winter = 1_772_600_760i64;
        // 2026-07-04 05:06 UTC — лето: у Берлина пояс на час больше.
        let summer = winter + 122 * 86_400;
        with_zone("Europe/Moscow", || {
            assert_eq!(local_offset(winter), Some(3 * 3600), "Москва — плюс три");
            assert_eq!(local_offset(summer), Some(3 * 3600), "и летом та же");
        });
        with_zone("Europe/Berlin", || {
            assert_eq!(local_offset(winter), Some(3600), "Берлин зимой — плюс час");
            assert_eq!(local_offset(summer), Some(7200), "летом — плюс два");
        });
        with_zone("UTC", || {
            assert_eq!(local_offset(winter), Some(0), "Гринвич — ноль");
        });
    }

    #[test]
    fn a_time_before_the_epoch_has_an_offset_too() {
        // 1955-01-05 00:00 UTC — 5475 дней до эпохи: пояс умеет считать и до
        // 1970 года, а не отвечает «не знаю» на всё, что старше.
        let past = -5_475i64 * 86_400;
        with_zone("Europe/Moscow", || {
            assert_eq!(
                local_offset(past),
                Some(3 * 3600),
                "Москва в 1955-м — тоже плюс три"
            );
            assert_eq!(local_offset(0), Some(3 * 3600), "и в 1970-м");
        });
    }
}
