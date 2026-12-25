//! The macOS spelling dictionary tells ordinary words from names.
use objc2::rc::Retained;
use objc2_app_kit::NSSpellChecker;
use objc2_foundation::NSString;
use std::collections::HashMap;

pub struct SpellChecker {
    checker: Retained<NSSpellChecker>,
    known: HashMap<String, bool>,
}

impl SpellChecker {
    pub fn new(_language: &str) -> Option<Self> {
        Some(Self {
            checker: NSSpellChecker::sharedSpellChecker(),
            known: HashMap::new(),
        })
    }

    pub fn is_word(&mut self, word: &str) -> bool {
        if word.is_empty() || word.chars().count() > 64 {
            return false;
        }
        if let Some(known) = self.known.get(word) {
            return *known;
        }
        let range = self
            .checker
            .checkSpellingOfString_startingAt(&NSString::from_str(word), 0);
        let correct = range.length == 0;
        if self.known.len() >= 2048 {
            self.known.clear();
        }
        self.known.insert(word.to_owned(), correct);
        correct
    }
}
