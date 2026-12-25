"""Detect small, explicit user corrections, not arbitrary document rewrites."""
import difflib
import re


def correction_pair(before, after):
    if not before or not after or before == after or max(len(before), len(after)) > 12000:
        return None
    a, b = before.split(), after.split()
    changes = [op for op in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes() if op[0] != 'equal']
    if len(changes) != 1:
        return None
    tag, i, j, k, l = changes[0]
    if tag != 'replace' or not (1 <= j-i <= 3 and 1 <= l-k <= 3):
        return None
    old, new = ' '.join(a[i:j]).strip('.,;:!?"'), ' '.join(b[k:l]).strip('.,;:!?"')
    if old.casefold() == new.casefold() or max(len(old), len(new)) > 120:
        return None
    if not re.fullmatch(r"[^\W\d_][\w'’ -]*", old) or not re.fullmatch(r"[^\W\d_][\w'’ -]*", new):
        return None
    # Do not turn intent, grammatical edits, or polarity changes into vocabulary aliases.
    grammar = {'a','an','the','is','was','were','are','am','be','been','not','no','yes','never','do','did','does',
               'can','cannot','could','would','should','will','may','might','must','have','has','had','i','we','you','it',
               'monday','tuesday','wednesday','thursday','friday','saturday','sunday',
               'january','february','march','april','june','july','august','september','october','november','december',
               'working','broken','approved','denied','before','after','until','unless'}
    if set(old.casefold().split()) & grammar or set(new.casefold().split()) & grammar:
        return None
    if difflib.SequenceMatcher(None, old.casefold(), new.casefold()).ratio() < .45:
        return None
    return old, new
