use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::{Lang, Service};

const MAX_ENTRIES: usize = 4096;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(PartialEq, Eq, Hash)]
struct Key {
    service: Service,
    source: Option<&'static str>,
    target: &'static str,
    text: String,
}

struct Entry {
    used: u64,
    translated: String,
}

/// Recent translations, in memory only. The least recently used one leaves
/// when the cache holds too many or too much.
#[derive(Default)]
pub struct Cache {
    entries: HashMap<Arc<Key>, Entry>,
    order: BTreeMap<u64, Arc<Key>>,
    clock: u64,
    bytes: usize,
}

impl Cache {
    pub fn get(
        &mut self,
        service: Service,
        source: Option<&'static Lang>,
        target: &'static Lang,
        text: &str,
    ) -> Option<String> {
        let key = Key::new(service, source, target, text);
        let entry = self.entries.get_mut(&key)?;
        let held = self.order.remove(&entry.used)?;
        self.clock += 1;
        entry.used = self.clock;
        self.order.insert(self.clock, held);
        Some(entry.translated.clone())
    }

    pub fn put(
        &mut self,
        service: Service,
        source: Option<&'static Lang>,
        target: &'static Lang,
        text: &str,
        translated: &str,
    ) {
        let size = text.len() + translated.len();
        if size > MAX_BYTES / 4 {
            return;
        }
        let key = Arc::new(Key::new(service, source, target, text));
        self.remove(&key);
        self.clock += 1;
        self.bytes += size;
        self.order.insert(self.clock, key.clone());
        self.entries.insert(
            key,
            Entry {
                used: self.clock,
                translated: translated.to_owned(),
            },
        );
        while self.entries.len() > MAX_ENTRIES || self.bytes > MAX_BYTES {
            let Some(oldest) = self.order.values().next().cloned() else {
                break;
            };
            self.remove(&oldest);
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn remove(&mut self, key: &Key) {
        if let Some(entry) = self.entries.remove(key) {
            self.order.remove(&entry.used);
            self.bytes = self
                .bytes
                .saturating_sub(key.text.len() + entry.translated.len());
        }
    }
}

impl Key {
    fn new(
        service: Service,
        source: Option<&'static Lang>,
        target: &'static Lang,
        text: &str,
    ) -> Self {
        Self {
            service,
            source: source.map(|lang| lang.tag),
            target: target.tag,
            text: text.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find;

    fn put(cache: &mut Cache, text: &str, translated: &str) {
        cache.put(
            Service::Google,
            find("en"),
            find("id").unwrap(),
            text,
            translated,
        );
    }

    fn get(cache: &mut Cache, text: &str) -> Option<String> {
        cache.get(Service::Google, find("en"), find("id").unwrap(), text)
    }

    #[test]
    fn a_hit_needs_the_same_service_languages_and_text() {
        let mut cache = Cache::default();
        put(&mut cache, "dog", "anjing");
        assert_eq!(get(&mut cache, "dog").as_deref(), Some("anjing"));
        assert_eq!(get(&mut cache, "Dog"), None);
        let id = find("id").unwrap();
        assert_eq!(cache.get(Service::DeepL, find("en"), id, "dog"), None);
        assert_eq!(cache.get(Service::Google, None, id, "dog"), None);
        let de = find("de").unwrap();
        assert_eq!(cache.get(Service::Google, find("en"), de, "dog"), None);
        cache.clear();
        assert_eq!(get(&mut cache, "dog"), None);
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn the_least_recently_used_leaves_when_there_are_too_many() {
        let mut cache = Cache::default();
        for index in 0..MAX_ENTRIES {
            put(&mut cache, &index.to_string(), "x");
        }
        assert!(get(&mut cache, "0").is_some());
        put(&mut cache, "new", "x");
        assert_eq!(cache.entries.len(), MAX_ENTRIES);
        assert_eq!(cache.order.len(), MAX_ENTRIES);
        assert!(get(&mut cache, "0").is_some());
        assert!(get(&mut cache, "1").is_none());
    }

    #[test]
    fn bytes_are_bounded_and_counted_once() {
        let mut cache = Cache::default();
        let big = "b".repeat(200 * 1024);
        for index in 0..30 {
            put(&mut cache, &index.to_string(), &big);
        }
        assert!(cache.bytes <= MAX_BYTES && cache.entries.len() == 10);
        cache.clear();
        put(&mut cache, "a", "one");
        put(&mut cache, "a", "three");
        assert_eq!((cache.entries.len(), cache.bytes), (1, 6));
        put(&mut cache, "huge", &"h".repeat(MAX_BYTES));
        assert!(get(&mut cache, "huge").is_none());
    }
}
