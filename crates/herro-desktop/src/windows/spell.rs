//! Windows spelling, owned exclusively by the targeting COM apartment.

use std::collections::{HashMap, VecDeque};
use std::{marker::PhantomData, rc::Rc};
use windows::Win32::Globalization::{ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::HSTRING;

pub struct SpellChecker {
    checker: ISpellChecker,
    cache: HashMap<String, bool>,
    order: VecDeque<String>,
    // COM interface ownership is deliberately not transferable to another thread.
    _owner_thread: PhantomData<Rc<()>>,
}

impl SpellChecker {
    /// The caller must have initialized COM and keep this object on that thread.
    pub fn new(language: &str) -> Option<Self> {
        // SAFETY: creation happens on the targeting owner's initialized MTA.
        let checker = unsafe {
            let factory: ISpellCheckerFactory =
                CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let language = HSTRING::from(language);
            if !factory.IsSupported(&language).ok()?.as_bool() {
                return None;
            }
            factory.CreateSpellChecker(&language).ok()?
        };
        Some(Self {
            checker,
            cache: HashMap::new(),
            order: VecDeque::new(),
            _owner_thread: PhantomData,
        })
    }

    pub fn is_word(&mut self, word: &str) -> bool {
        if let Some(result) = self.cache.get(word) {
            return *result;
        }
        // SAFETY: the checker and returned enumerator remain on their COM owner
        // thread. The out parameter is initialized and the interface owns it.
        let result = unsafe {
            self.checker
                .Check(&HSTRING::from(word))
                .ok()
                .is_some_and(|errors| {
                    let mut error = None;
                    let status = errors.Next(&mut error);
                    status.is_ok() && error.is_none()
                })
        };
        if self.cache.len() >= 2048
            && let Some(old) = self.order.pop_front()
        {
            self.cache.remove(&old);
        }
        self.order.push_back(word.to_owned());
        self.cache.insert(word.to_owned(), result);
        result
    }
}
