"""Windows spell checker (ISpellChecker), used to tell ordinary words from names.

"quick" is a correctly spelled lowercase word; "claude" and "api" are not (they need capitals),
so a dictation's first word can be lowercased mid-sentence only when its lowercase form is a
real word. Must be created and used on one COM thread.
"""
from __future__ import annotations

import ctypes
import functools
import logging
from ctypes import HRESULT, POINTER, c_int, c_void_p, c_wchar_p

log = logging.getLogger("herro.spell")


def make_checker(language: str = "en-US"):
    """Return is_word(word) -> bool, or None if the Windows spell checker isn't available."""
    try:
        import comtypes
        from comtypes import GUID, COMMETHOD, IUnknown

        class IEnumSpellingError(IUnknown):
            _iid_ = GUID("{803E3BD4-2828-4410-8290-418D1D73C762}")
            _methods_ = [COMMETHOD([], HRESULT, "Next", (["out"], POINTER(POINTER(IUnknown)), "value"))]

        class ISpellChecker(IUnknown):
            _iid_ = GUID("{B6FD0B71-E2BC-4653-8D05-F197E412770B}")
            _methods_ = [
                COMMETHOD([], HRESULT, "get_LanguageTag", (["out"], POINTER(c_wchar_p), "value")),
                COMMETHOD([], HRESULT, "Check", (["in"], c_wchar_p, "text"),
                          (["out"], POINTER(POINTER(IEnumSpellingError)), "value")),
            ]

        class ISpellCheckerFactory(IUnknown):
            _iid_ = GUID("{8E018A9D-2415-4677-BF08-794EA61F94BB}")
            _methods_ = [
                COMMETHOD([], HRESULT, "get_SupportedLanguages", (["out"], POINTER(c_void_p), "value")),
                COMMETHOD([], HRESULT, "IsSupported", (["in"], c_wchar_p, "tag"), (["out"], POINTER(c_int), "value")),
                COMMETHOD([], HRESULT, "CreateSpellChecker", (["in"], c_wchar_p, "tag"),
                          (["out"], POINTER(POINTER(ISpellChecker)), "value")),
            ]

        factory = comtypes.CoCreateInstance(
            GUID("{7AB36653-1796-484B-BDFA-E74F1DB7C1DC}"), interface=ISpellCheckerFactory
        )
        if not factory.IsSupported(language):
            log.warning("no %s spell checker installed", language)
            return None
        checker = factory.CreateSpellChecker(language)
    except Exception:  # noqa: BLE001
        log.exception("Windows spell checker unavailable")
        return None

    @functools.lru_cache(maxsize=2048)
    def is_word(word: str) -> bool:
        try:
            errors = checker.Check(word)
            return not bool(errors.Next())  # no first error means the word is spelled correctly
        except Exception:  # noqa: BLE001
            return False

    return is_word
