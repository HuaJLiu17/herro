"""Deterministic local cleanup, scoped vocabulary, snippets and review context."""
from __future__ import annotations

import re
from collections import Counter
from dataclasses import dataclass

from .cleanup import clean
from .fidelity import detail_problem, resolve_numeric_corrections
from .app_context import classify

STYLES = {
    "natural": "Standard cleanup, dictionary replacements and spoken formatting.",
    "verbatim": "Keep the recognized wording without cleanup or snippets.",
}


@dataclass
class WritingContext:
    before: str = ""
    after: str = ""
    selected: str = ""
    app: str = ""
    title: str = ""
    hwnd: int = 0
    focus_id: tuple = ()
    protected: bool = False
    site: str = ""
    category: str = "other"
    visible: str = ""

    def prompt_data(self):
        return "\n".join(part for part in (
            self.before[-1600:], self.selected[:4000], self.after[:600],
            f"App: {self.app[:80]}" if self.app else "",
            f"Window: {self.title[:180]}" if self.title else "") if part)


@dataclass
class EditResult:
    text: str
    source: str
    edited: bool = False
    seconds: float = 0
    warning: str = ""
    style: str = "natural"


def spoken_format(text: str) -> str:
    """Unambiguous spoken structure is handled before the probabilistic editor."""
    text = resolve_numeric_corrections(text)
    text = re.sub(r'\b(January|February|March|April|May|June|July|August|September|October|November|December)(\d+)\s*(st|nd|rd|th)?\b',
                  lambda match: match[1] + ' ' + match[2] + (match[3] or ''), text, flags=re.I)
    markers = list(re.finditer(r"\b(first|second|third|fourth|fifth|sixth)\b[:,]?\s*", text, re.I))
    order = [match.group(1).lower() for match in markers]
    if len(markers) >= 2 and order[:2] == ["first", "second"] and len(set(order)) == len(order):
        prefix = text[:markers[0].start()].strip(" ,:.")
        if not prefix or re.search(r"\b(things|tasks|steps|items|points|reasons|priorities)\b", prefix, re.I):
            items = [text[m.end():markers[i+1].start() if i+1 < len(markers) else len(text)].strip(" ,;.")
                     for i, m in enumerate(markers)]
            if all(items):
                return ((prefix + ":\n") if prefix else "") + "\n".join("• " + item for item in items)
    # Only recognize paragraph cues between text, not a discussion of the phrase itself.
    if not re.search(r"\b(?:say|saying|phrase|words?)\s+[\"']?new (?:line|paragraph)\b", text, re.I):
        text = re.sub(r"\s*\bnew paragraph\b[,.]?\s*", "\n\n", text, flags=re.I)
        text = re.sub(r"\s*\bnew line\b[,.]?\s*", "\n", text, flags=re.I)
    return text.strip()


def style_for(settings, app: str, title: str = "", site=None, category=None) -> str:
    profiles = settings.app_styles if isinstance(settings.app_styles, dict) else {}
    inferred_site, inferred_category = classify(app, title)
    site, category = site or inferred_site, category if category and category != 'other' else inferred_category
    style = profiles.get('category:' + category, settings.writing_style)
    style = profiles.get(app.casefold(), style)
    style = profiles.get('site:' + site, style)
    for rule, value in sorted(profiles.items(), key=lambda pair: len(pair[0])):
        if "|" in rule:
            process, contains = rule.split("|", 1)
            if process == app.casefold() and contains and contains in title.casefold():
                style = value
    return style if style in STYLES else "natural"


def mask_snippets(text: str, snippets) -> tuple[str, dict[str, str]]:
    replacements = {}
    for snippet in sorted(snippets, key=lambda s: len(s.trigger), reverse=True):
        trigger = snippet.trigger.strip()
        if not trigger:
            continue
        pattern = re.compile(r"(?<![\w])" + re.escape(trigger) + r"(?![\w])", re.I)

        def substitute(match):
            key = f"HERROSNIPPET{len(replacements)}TOKEN"
            replacements[key] = snippet.text
            return key

        text = pattern.sub(substitute, text)
    return text, replacements


def restore_snippets(text: str, replacements: dict[str, str]) -> str:
    for key, value in replacements.items():
        if text.count(key) != 1:
            raise ValueError("A snippet was changed by the writer")
        text = text.replace(key, value)
    return text


def mask_literals(text: str) -> tuple[str, dict[str, str]]:
    replacements = {}
    def substitute(match):
        value = match.group().rstrip(".,;!?")
        key = f"HERROLITERAL{len(replacements)}TOKEN"
        replacements[key] = value
        return key + match.group()[len(value):]
    text = re.sub(r"https?://[^\s]+|[\w.+-]+@[\w.-]+\.[A-Za-z]{2,}", substitute, text)
    return text, replacements


def safe_dictation(source: str, candidate: str) -> bool:
    if detail_problem(source, candidate, corrections=True):
        return False
    if not candidate.strip() or len(candidate) > max(600, len(source) * 3 + 200):
        return False
    # A model can format an ordered list, but cannot invent quantities.
    without_list_numbers = re.sub(r"(?m)^\s*\d+[.)]\s+", "", candidate)
    numbers = lambda value: Counter(x.replace(",", "") for x in re.findall(r"\d+(?:[.,:]\d+)*", value))
    for literal in re.findall(r"https?://[^\s]+|[\w.+-]+@[\w.-]+\.[A-Za-z]{2,}", source):
        if literal.rstrip(".,;!?") not in candidate:
            return False
    if re.search(r"\b(?:do not|don't|cannot|can't|never|not)\b", source, re.I):
        if not re.search(r"\b(?:do not|don't|cannot|can't|never|not|no)\b", candidate, re.I):
            return False
    words = lambda text: Counter(re.findall(r"[^\W\d_]+", text.casefold()))
    source_words, candidate_words = words(source), words(candidate)
    if sum(source_words.values()) >= 3 and sum(candidate_words.values()) >= 3:
        overlap = sum((source_words & candidate_words).values()) / sum(candidate_words.values())
        if overlap < 0.4:
            return False
    return True


class WritingEngine:
    """Apply rules only. No model, service, background process or network request."""

    def process(self, raw: str, settings, entries=(), snippets=(), context=None, speech=None) -> EditResult:
        context = context or WritingContext()
        style = style_for(settings, context.app, context.title, context.site, context.category)
        if style == "verbatim" or context.protected:
            return EditResult(raw.strip(), raw, style=style)
        literal_masked, literals = mask_literals(raw)
        cleaned = spoken_format(clean(literal_masked, entries, settings.remove_fillers, speech))
        baseline = restore_snippets(cleaned, literals)
        masked, replacements = mask_snippets(cleaned, snippets)
        replacements.update(literals)
        text = restore_snippets(masked, replacements)
        return EditResult(text, baseline, edited=text != baseline, style=style)
