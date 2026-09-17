"""Rule-based transcript cleanup: filler removal, dictionary corrections, spacing."""
from __future__ import annotations

import re
from collections.abc import Iterable

from .store import DictEntry

_FILLER = r"(?:u+m+|u+h+m*|e+r+m+|h+m+)"
_F = re.IGNORECASE

# ", uh," inside a sentence -> nothing (keeps the surrounding words joined)
_FILLER_BETWEEN_COMMAS = re.compile(rf",\s*{_FILLER}\s*,", _F)
# "Um, so" at the start of the text or a sentence
_FILLER_LEADING = re.compile(rf"(^|[.!?]\s+){_FILLER}\b[,.]?\s*", _F)
# "done, uh." before sentence punctuation
_FILLER_TRAILING = re.compile(rf",?\s*\b{_FILLER}(?=[.!?]|$)", _F)
# any remaining standalone filler
_FILLER_ANY = re.compile(rf"\s*\b{_FILLER}\b,?", _F)


def remove_fillers(text: str) -> str:
    text = _FILLER_BETWEEN_COMMAS.sub("", text)
    text = _FILLER_LEADING.sub(lambda m: m.group(1), text)
    text = _FILLER_TRAILING.sub("", text)
    text = _FILLER_ANY.sub("", text)
    return text


def _alias_pattern(alias: str) -> str:
    return r"[\s-]+".join(re.escape(part) for part in alias.split())


def build_corrector(entries: Iterable[DictEntry]):
    """Return a function that rewrites misheard words to their dictionary spelling."""
    mapping: dict[str, str] = {}
    for entry in entries:
        for form in (*entry.sounds_like, entry.word):
            mapping.setdefault(form.lower(), entry.word)
    if not mapping:
        return lambda text: text
    forms = sorted(mapping, key=len, reverse=True)
    pattern = re.compile(r"(?<![\w])(" + "|".join(_alias_pattern(f) for f in forms) + r")(?![\w])", _F)

    def canonical(match: re.Match) -> str:
        key = re.sub(r"[\s-]+", " ", match.group(0).lower())
        return mapping.get(key, match.group(0))

    return lambda text: pattern.sub(canonical, text)


def tidy(text: str) -> str:
    text = re.sub(r"\s+", " ", text).strip()
    text = re.sub(r"\s+([,.!?;:])", r"\1", text)
    text = re.sub(r"([,;:])(?=[^\s\d])", r"\1 ", text)
    text = re.sub(r",{2,}", ",", text)
    text = re.sub(r"^[,;:]\s*", "", text)
    # Capitalize the first letter of the text and of each sentence.
    text = re.sub(r"(^|[.!?]\s+)([a-z])", lambda m: m.group(1) + m.group(2).upper(), text)
    return text


def clean(text: str, entries: Iterable[DictEntry], fillers: bool = True) -> str:
    if fillers:
        text = remove_fillers(text)
    text = build_corrector(entries)(text)
    return tidy(text)
