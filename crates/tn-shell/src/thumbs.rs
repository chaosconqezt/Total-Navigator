//! Кэш эскизов: что уже посчитано и когда это пересчитать.
//!
//! Сам декодер — в `tn_fs::thumb` (и работает в потоке задач). Здесь только
//! память: по какому файлу миниатюра, к какому отпечатку она относится и сколько
//! их держать. Отпечаток берётся из строки панели (`size` + `mtime`), а не из
//! `metadata`: файловых вызовов в потоке интерфейса быть не должно (I24), а
//! чтение каталога уже прочитало и размер, и время.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use tn_fs::thumb::Thumb;

/// Сколько миниатюр держим в памяти. 96×96 RGBA — 36 КБ, то есть 512 эскизов
/// это ~18 МБ: предел, за которым кэш перестаёт быть выгодным.
pub const CACHE_CAPACITY: usize = 512;

/// Отпечаток исходника: размер и время правки. Меняется — миниатюра старая.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Stamp {
    pub fn new(size: u64, modified: Option<SystemTime>) -> Self {
        Self { size, modified }
    }
}

struct Entry {
    stamp: Stamp,
    thumb: Arc<Thumb>,
}

impl std::fmt::Debug for Entry {
    /// `Thumb` в отладочном выводе — подпись, а не пиксели.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Entry {{ {:?}, {:?} }}", self.stamp, self.thumb)
    }
}

/// Кэш миниатюр с вытеснением по старшинству использования.
#[derive(Debug, Default)]
pub struct ThumbCache {
    map: HashMap<PathBuf, Entry>,
    /// Порядок вставки: старые вытесняются первыми.
    order: VecDeque<PathBuf>,
    capacity: usize,
}

impl ThumbCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Есть ли актуальная миниатюра для этого отпечатка.
    pub fn get(&self, path: &Path, stamp: Stamp) -> Option<Arc<Thumb>> {
        let entry = self.map.get(path)?;
        if entry.stamp != stamp {
            // Файл подменили: старая миниатюра не ответ.
            return None;
        }
        Some(Arc::clone(&entry.thumb))
    }

    /// Положить миниатюру; старые вытесняются по одному.
    pub fn insert(&mut self, path: PathBuf, stamp: Stamp, thumb: Thumb) {
        if self.map.len() >= self.capacity && !self.map.contains_key(&path) {
            while let Some(oldest) = self.order.pop_front() {
                if self.map.remove(&oldest).is_some() {
                    break;
                }
            }
        }
        self.order.retain(|existing| existing != &path);
        self.order.push_back(path.clone());
        self.map.insert(
            path,
            Entry {
                stamp,
                thumb: Arc::new(thumb),
            },
        );
    }

    /// Забыть миниатюру: «Обновить выбранные эскизы».
    pub fn forget(&mut self, path: &Path) -> bool {
        self.order.retain(|existing| existing.as_path() != path);
        self.map.remove(path).is_some()
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Все пути кэша — для `state`.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.order.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thumb(label: &'static str) -> Thumb {
        Thumb {
            width: 2,
            height: 2,
            pixels: vec![0; 16],
            source: (4, 4),
            format: label,
        }
    }

    fn path(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    #[test]
    fn cache_returns_thumbnail_only_for_the_same_stamp() {
        let mut cache = ThumbCache::new(4);
        let stamp = Stamp::new(10, None);
        assert!(cache.get(&path("a.png"), stamp).is_none());
        cache.insert(path("a.png"), stamp, thumb("PNG"));
        assert!(cache.get(&path("a.png"), stamp).is_some());
        // Размер изменился — миниатюра устарела.
        assert!(cache.get(&path("a.png"), Stamp::new(11, None)).is_none());
    }

    #[test]
    fn cache_evicts_the_oldest_and_keeps_last_ones() {
        let mut cache = ThumbCache::new(2);
        cache.insert(path("a"), Stamp::new(1, None), thumb("PNG"));
        cache.insert(path("b"), Stamp::new(1, None), thumb("PNG"));
        cache.insert(path("c"), Stamp::new(1, None), thumb("PNG"));
        assert_eq!(cache.len(), 2, "предел держится");
        assert!(cache.get(&path("a"), Stamp::new(1, None)).is_none(), "старейшая ушла");
        assert!(cache.get(&path("c"), Stamp::new(1, None)).is_some(), "новая на месте");
    }

    #[test]
    fn refresh_forgets_one_entry_and_it_is_loaded_again() {
        let mut cache = ThumbCache::new(4);
        let stamp = Stamp::new(1, None);
        cache.insert(path("a.png"), stamp, thumb("PNG"));
        assert!(cache.forget(&path("a.png")));
        assert!(cache.get(&path("a.png"), stamp).is_none());
        assert!(!cache.forget(&path("a.png")), "второй раз забывать нечего");
    }

    #[test]
    fn paths_report_the_order_of_loading() {
        let mut cache = ThumbCache::new(4);
        cache.insert(path("a"), Stamp::new(1, None), thumb("PNG"));
        cache.insert(path("b"), Stamp::new(2, None), thumb("JPEG"));
        assert_eq!(cache.paths(), vec![path("a"), path("b")]);
        cache.clear();
        assert!(cache.is_empty());
    }
}
