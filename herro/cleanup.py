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


_TOKEN = re.compile(r"\S+")
_STRIP = "\"'“”‘’(),.!?;:…-"
MAX_LOOP_PHRASE = 4  # longest repeated phrase we collapse
MIN_LOOP_REPEATS = 3  # "yeah, yeah" is speech; three or more in a row can be the model looping
MAX_HUMAN_WPS = 4.5  # words per second of measured speech; above this nobody actually said them


def collapse_repeats(text: str, speech: float | None = None) -> str:
    """Collapse a word or short phrase the model looped on.

    Parakeet sometimes loops on short or noisy clips ("Jeff, Jeff, Jeff, Jeff."), which looks like
    Herro typed four words for one spoken word. Real speech repeats too ("no, no, no, that's
    wrong"), so this only fires when the transcript holds more words than the measured speech time
    could carry. Without a measurement nothing is collapsed.
    """
    tokens = _TOKEN.findall(text)
    if len(tokens) < MIN_LOOP_REPEATS:
        return text
    if not speech or len(tokens) / speech <= MAX_HUMAN_WPS:
        return text
    keys = [t.strip(_STRIP).lower() for t in tokens]
    for size in range(MAX_LOOP_PHRASE, 0, -1):
        i = 0
        while i + size * MIN_LOOP_REPEATS <= len(tokens):
            phrase = keys[i:i + size]
            # Never touch digit runs: "7, 7, 7, 2" is a code, not a loop.
            if not all(phrase) or any(any(ch.isdigit() for ch in w) for w in phrase):
                i += 1
                continue
            repeats = 1
            while keys[i + repeats * size:i + (repeats + 1) * size] == phrase:
                repeats += 1
            # The model's loops come out punctuated ("Jeff, Jeff, Jeff."); a chant the speaker
            # actually said ("go go go") is left alone.
            punctuated = all(
                tokens[i + k * size + size - 1].rstrip()[-1:] in _STRIP for k in range(repeats - 1)
            )
            if repeats >= MIN_LOOP_REPEATS and punctuated:
                last = tokens[i + repeats * size - 1]
                tail = last[len(last.rstrip(_STRIP)):]  # punctuation that ended the run
                kept = tokens[i:i + size]
                kept[-1] = kept[-1].rstrip(_STRIP) + tail
                tokens[i:i + repeats * size] = kept
                keys[i:i + repeats * size] = phrase
            i += size if repeats >= MIN_LOOP_REPEATS and punctuated else 1
    return " ".join(tokens)


def _alias_pattern(alias: str) -> str:
    return r"[\s-]+".join(re.escape(part) for part in alias.split())


def build_corrector(entries: Iterable[DictEntry]):
    """Return a function that rewrites misheard words to their dictionary spelling."""
    mapping: dict[str, str] = {}
    for entry in entries:
        for form in (*entry.sounds_like, entry.word):
            # Keys are normalized the way lookups are, so a hyphenated alias can actually match.
            mapping.setdefault(re.sub(r"[\s-]+", " ", form.lower()).strip(), entry.word)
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
    # A dictionary entry whose word is punctuation (e.g. "dot" -> ".") can land next to punctuation
    # the model already produced: keep the first mark, drop the pile-up.
    text = re.sub(r"([.!?])[ \t]*[.!?,;:]+", r"\1", text)
    text = re.sub(r"[,;:][ \t]*([.!?])", r"\1", text)
    text = re.sub(r"^[,;:]\s*", "", text)
    # Capitalize the first letter of the text and of each sentence.
    text = re.sub(r"(^|[.!?]\s+)([a-z])", lambda m: m.group(1) + m.group(2).upper(), text)
    return text


def clean(text: str, entries: Iterable[DictEntry], fillers: bool = True,
          speech: float | None = None) -> str:
    """speech: measured seconds of actual speech, used to tell a model loop from real repetition."""
    if fillers:
        text = remove_fillers(text)
    text = collapse_repeats(text, speech)
    text = build_corrector(entries)(text)
    return tidy(text)
