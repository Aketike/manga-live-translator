//! Çeviri önbelleği (SPEC.md §7). Anahtar: görüntü kırpıntısı özeti + hedef dil + model etiketi.

use std::collections::{HashMap, VecDeque};

use crate::Lang;

/// Model/istem şablonu değişince artırılır; eski önbellek girdileri geçersiz olur.
pub const MODEL_TAG: u64 = 1;

#[derive(Clone, Debug)]
pub struct CachedEntry {
    pub ocr_text: String,
    pub lang: Lang,
    pub translation: Option<String>,
}

pub struct TranslationCache {
    map: HashMap<u64, CachedEntry>,
    order: VecDeque<u64>,
    capacity: usize,
}

impl TranslationCache {
    pub fn new(capacity: usize) -> Self {
        Self { map: HashMap::new(), order: VecDeque::new(), capacity: capacity.max(1) }
    }

    pub fn get(&self, key: u64) -> Option<&CachedEntry> {
        self.map.get(&key)
    }

    pub fn put(&mut self, key: u64, entry: CachedEntry) {
        if self.map.insert(key, entry).is_none() {
            self.order.push_back(key);
            while self.order.len() > self.capacity {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }
}

pub fn lang_code(l: Lang) -> u64 {
    match l {
        Lang::Ja => 1,
        Lang::En => 2,
        Lang::Tr => 3,
    }
}

pub fn cache_key(crop_hash: u64, target: Lang) -> u64 {
    crop_hash
        ^ lang_code(target).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ MODEL_TAG.wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_and_evict() {
        let mut c = TranslationCache::new(2);
        let e = |t: &str| CachedEntry { ocr_text: t.to_string(), lang: Lang::Ja, translation: None };
        c.put(1, e("a"));
        c.put(2, e("b"));
        c.put(3, e("c"));
        assert!(c.get(1).is_none());
        assert_eq!(c.get(3).unwrap().ocr_text, "c");
    }

    #[test]
    fn key_depends_on_target_lang() {
        assert_ne!(cache_key(42, Lang::Tr), cache_key(42, Lang::En));
    }
}
