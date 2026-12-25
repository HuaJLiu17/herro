"""Fit a dictation into the text around the cursor.

Each dictation comes back from the model as its own sentence ("Some words."). When it's
inserted into the middle of existing text, or replaces a selected phrase, that produces
"change Some words. on the page". Given the text before and after the insertion point,
this adjusts capitalization, end punctuation and spacing so the words read as part of
the sentence they land in.
"""
from __future__ import annotations

import re
from dataclasses import dataclass


@dataclass
class Surroundings:
    before: str  # text before the caret/selection (up to a few hundred characters)
    after: str  # text after it
    selected: str = ""


# Words always treated as ordinary (lowercased mid-sentence), even without the Windows spell checker.
COMMON_WORDS = set("""
a about above after again against all almost also although always am an and another any anyone anything
are around as at back be because been before being below between both but by can could did do does doing
done down during each either else even ever every everything few for from further get gets getting give
go goes going gone good got had has have having he her here hers herself him himself his how however if
in instead into is it its itself just keep kind last least less let like likely made make makes many may
maybe me might mine more most much must my myself need never new next no nor not nothing now of off often
on once one only onto or other others otherwise our ours ourselves out over own perhaps please pretty
quite rather really right said same say says see seems she should since so some something sometimes soon
still such sure take than thank thanks that the their theirs them themselves then there these they thing
things think this those though through thus to together too toward towards under unless until up upon us
use used using usually very want wants was way we well were what whatever when where whether which while
who whom whose why will with within without would yeah yes yet you your yours yourself yourselves
actually again already anyway basically because currently definitely especially exactly finally first
generally hopefully instead just literally mostly obviously probably quickly really recently second
simply specifically suddenly then therefore third totally typically ultimately
add added adding adds ask asked asking asks build building builds built call called calling calls
change changed changes changing check checked checking checks close closed closes closing come came
comes coming create created creates creating delete deleted deletes deleting fail failed failing fails
find finding finds found fix fixed fixes fixing gave given gives giving help helped helping helps
keep keeping keeps kept knew know knowing known knows left look looked looking looks mean meaning
means meant move moved moves moving open opened opening opens pass passed passes passing play played
playing plays put puts putting ran read reading reads remove removed removes removing run running runs
send sending sends sent set sets setting show showed showing shows start started starting starts
stop stopped stopping stops take taken takes taking tell telling tells told test tested testing tests
tried tries try trying turn turned turning turns update updated updates updating wait waited waiting
waits work worked working works write writes writing written wrote
able available big different high important long low old possible short small
""".split())

_SENTENCE_END = re.compile(r"[.!?…][\"'”’)\]]*$")
_BULLET_START = re.compile(r"(?:^|\n)[ \t]*[-*•][ \t]+$")
_NO_SPACE_AFTER = set("([{\"'“‘/-–—\n\t ")
_ATTACHES_LEFT = set(",.;:!?)]}\"'”’%…")
_END_PUNCT = ".!?,;:"


def _starts_sentence(before: str) -> bool:
    if _BULLET_START.search(before):
        return True
    text = before.rstrip(" \t")
    return not text or text.endswith("\n") or bool(_SENTENCE_END.search(text))


def _capitalize(text: str, keep: set[str] = frozenset()) -> str:
    first = text.split()[0].rstrip(".,!?;:\"'”’)]}") if text.split() else ""
    if first and first in keep and first[0].islower() and not (first.isalpha() and first.islower()):
        return text
    return text[:1].upper() + text[1:]


def _lowercase_first_word(text: str, is_word, keep: set[str]) -> str:
    m = re.match(r"([A-Za-z]+)(.*)", text, re.S)
    if not m:
        return text
    word, rest = m.groups()
    if word == "A":
        return "a" + rest
    # Only "Title" case words (keeps I, API, ChatGPT), never your dictionary words, and only when the
    # lowercase form is an ordinary word (keeps names like Claude).
    if len(word) < 2 or not (word[0].isupper() and word[1:].islower()) or word in keep:
        return text
    lower = word.lower()
    if lower in COMMON_WORDS or (is_word is not None and is_word(lower)):
        return lower + rest
    return text


def fit(text: str, ctx: Surroundings | None, trailing_space: bool = True, is_word=None,
        keep: set[str] = frozenset()) -> str:
    """Return the text to paste. Without context, behaves as before (text plus optional space).

    is_word(lowercase) says whether a word is ordinary (see spell.py); keep holds words whose
    capitalization must not change (dictionary entries).
    """
    text = text.strip()
    if not text:
        return text
    if ctx is None:
        return text + (" " if trailing_space else "")

    before, after = ctx.before, ctx.after
    if _starts_sentence(before):
        text = _capitalize(text, keep)
    else:
        text = _lowercase_first_word(text, is_word, keep)

    rest = after.lstrip(" \t")
    if rest and rest[0] != "\n":
        continues = rest[0] in _ATTACHES_LEFT or rest[0].islower() or rest[0].isdigit()
        if continues:
            # The sentence carries on after the insertion: drop the model's closing period.
            # (Keep a question mark only if nothing but a closing bracket/quote follows.)
            text = text.rstrip(_END_PUNCT) if not text.endswith("?") or rest[0] in ".,;:!?" else text

    if before and before[-1] not in _NO_SPACE_AFTER:
        text = " " + text
    if not after:
        text += " " if trailing_space else ""
    elif after[0] not in " \t\n" and after[0] not in _ATTACHES_LEFT:
        text += " "
    return text
