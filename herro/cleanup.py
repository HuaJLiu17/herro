"""Rule-based transcript cleanup: filler removal, dictionary corrections, spacing."""
from __future__ import annotations

import functools
import re
from collections.abc import Iterable

from .store import DictEntry

# Do not match across hyphens, so "Mm-hmm" and "uh-huh" are kept intact.
_FILLER = r"(?<![\w-])(?:u+m+|u+h+m*|e+r+m+|h+m+)(?![\w-])"
_F = re.IGNORECASE

# ", uh," inside a sentence -> nothing (keeps the surrounding words joined)
_FILLER_BETWEEN_COMMAS = re.compile(rf",\s*{_FILLER}\s*,", _F)
# "Um, so" at the start of the text or a sentence
_FILLER_LEADING = re.compile(rf"(^|[.!?]\s+){_FILLER}[,.]?\s*", _F)
# "done, uh." before sentence punctuation
_FILLER_TRAILING = re.compile(rf",?\s*{_FILLER}(?=[.!?]|$)", _F)
# any remaining standalone filler
_FILLER_ANY = re.compile(rf"\s*{_FILLER},?", _F)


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

# Closed set of function words/pronouns that never legitimately double without punctuation in English
# (excludes "that", "had", "her", "can", "do", "is", intensifiers like "very"/"so", and interjections).
_STUTTER_WORDS = frozenset({
    "a", "an", "the", "to", "in", "on", "of", "for", "at", "by", "with", "from", "into", "onto", "about",
    "and", "or", "but", "if", "then", "just", "like", "not",
    "i", "you", "we", "they", "he", "she", "it", "my", "our", "your", "their", "his", "its",
    "this", "these", "those", "what", "where", "when", "why", "how", "who", "which",
    "could", "would", "should", "will", "shall", "may", "might", "must",
    "am", "are", "was", "were", "be", "been", "has", "have",
    "i'm", "i'll", "i'd", "i've", "we're", "we'll", "we've", "you're", "they're",
    "it's", "that's", "there's", "don't", "doesn't", "didn't", "won't", "can't",
})
_STUTTER_PHRASE_WORDS = _STUTTER_WORDS | {"is", "can", "do", "me", "us", "him", "them", "her", "there", "here"}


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


def collapse_stutters(text: str) -> str:
    """Collapse un-punctuated spoken stutters on function words ('in in', 'And then and then').

    Runs after filler removal so filler-bridged stutters ('like uh like') are caught too. Never
    touches punctuated repeats ('Yeah, yeah.'), chants ('go go go'), numbers ('twenty twenty'),
    spelled-out letters ('F F M P E G'), or valid English double words ('that that', 'had had').
    """
    tokens = _TOKEN.findall(text)
    if len(tokens) < 2:
        return text
    keys = [t.strip(_STRIP).lower() for t in tokens]

    # 1. Two-word un-punctuated stutters ("And then and then", "Give me give me").
    i = 0
    while i + 4 <= len(tokens):
        phrase = keys[i:i + 2]
        if (
            all(phrase)
            and phrase[0] != phrase[1]
            and any(w in _STUTTER_PHRASE_WORDS for w in phrase)
            and not any(any(ch.isdigit() for ch in w) for w in phrase)
        ):
            repeats = 1
            while (
                i + (repeats + 1) * 2 <= len(tokens)
                and keys[i + repeats * 2:i + (repeats + 1) * 2] == phrase
                and all(tokens[i + (repeats - 1) * 2 + k].rstrip()[-1:] not in _STRIP for k in range(2))
            ):
                repeats += 1
            if repeats >= 2:
                last = tokens[i + repeats * 2 - 1]
                tail = last[len(last.rstrip(_STRIP)):]
                kept = tokens[i:i + 2]
                kept[-1] = kept[-1].rstrip(_STRIP) + tail
                tokens[i:i + repeats * 2] = kept
                keys[i:i + repeats * 2] = phrase
                continue
        i += 1

    # 2. Single-word un-punctuated stutters ("in in", "the the", "like like").
    i = 0
    while i + 2 <= len(tokens):
        word = keys[i]
        if word in _STUTTER_WORDS:
            repeats = 1
            while (
                i + repeats < len(tokens)
                and keys[i + repeats] == word
                and tokens[i + repeats - 1].rstrip()[-1:] not in _STRIP
            ):
                repeats += 1
            if repeats >= 2:
                last = tokens[i + repeats - 1]
                tail = last[len(last.rstrip(_STRIP)):]
                kept = tokens[i].rstrip(_STRIP) + tail
                tokens[i:i + repeats] = [kept]
                keys[i:i + repeats] = [word]
                continue
        i += 1

    return " ".join(tokens)


def _alias_pattern(alias: str) -> str:
    return r"[\s-]+".join(re.escape(part) for part in alias.split())


@functools.lru_cache(maxsize=16)
def _compile_corrector(spec: tuple[tuple[str, tuple[str, ...]], ...]):
    mapping: dict[str, str] = {}
    for word, sounds_like in spec:
        for form in (*sounds_like, word):
            # Keys are normalized the way lookups are, so a hyphenated alias can actually match.
            mapping.setdefault(re.sub(r"[\s-]+", " ", form.lower()).strip(), word)
    if not mapping:
        return lambda text: text
    forms = sorted(mapping, key=len, reverse=True)
    pattern = re.compile(r"(?<![\w])(" + "|".join(_alias_pattern(f) for f in forms) + r")(?![\w])", _F)

    def canonical(match: re.Match) -> str:
        key = re.sub(r"[\s-]+", " ", match.group(0).lower())
        return mapping.get(key, match.group(0))

    return lambda text: pattern.sub(canonical, text)


def build_corrector(entries: Iterable[DictEntry]):
    """Return a function that rewrites misheard words to their dictionary spelling."""
    spec = tuple((e.word, tuple(e.sounds_like)) for e in entries)
    return _compile_corrector(spec)


def _keep_lower_words(entries: Iterable[DictEntry]) -> set[str]:
    """Leading dictionary tokens whose intentional lowercase start ('iPhone', 'onnx-asr') should survive tidy()."""
    keep: set[str] = set()
    for e in entries:
        parts = e.word.split()
        if parts:
            first = parts[0]
            if first[0].islower() and not (first.isalpha() and first.islower()):
                keep.add(first)
    return keep


def tidy(text: str, keep_lower: set[str] | None = None) -> str:
    text = re.sub(r"\s+", " ", text).strip()
    text = re.sub(r"\s+([,.!?;:])", r"\1", text)
    text = re.sub(r"([,;:])(?=[^\s\d])", r"\1 ", text)
    text = re.sub(r",{2,}", ",", text)
    # A dictionary entry whose word is punctuation (e.g. "dot" -> ".") can land next to punctuation
    # the model already produced: keep the first mark, drop the pile-up.
    text = re.sub(r"([.!?])[ \t]*[.!?,;:]+", r"\1", text)
    text = re.sub(r"[,;:][ \t]*([.!?])", r"\1", text)
    text = re.sub(r"^[,;:]\s*", "", text)

    # Capitalize the first letter of the text and of each sentence, except mixed-case dictionary
    # tokens that intentionally start lowercase (e.g. "iPhone", "macOS", "onnx-asr").
    def cap_match(m: re.Match) -> str:
        prefix, word = m.group(1), m.group(2)
        if keep_lower and word.rstrip(_STRIP) in keep_lower:
            return prefix + word
        return prefix + word[0].upper() + word[1:]

    text = re.sub(r"(^|[.!?]\s+)([a-z]\S*)", cap_match, text)
    return text


def clean(text: str, entries: Iterable[DictEntry], fillers: bool = True,
          speech: float | None = None) -> str:
    """speech: measured seconds of actual speech, used to tell a model loop from real repetition."""
    entry_list = list(entries)
    if fillers:
        text = remove_fillers(text)
    text = collapse_repeats(text, speech)
    text = collapse_stutters(text)
    text = build_corrector(entry_list)(text)
    return tidy(text, _keep_lower_words(entry_list))

