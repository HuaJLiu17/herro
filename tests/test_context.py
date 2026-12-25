import pytest

from herro.context import Surroundings as S
from herro.context import fit

WORDS = {"quick", "some", "most", "or", "from", "that", "the", "google", "parakeet", "hello"}


@pytest.mark.parametrize("dictated, before, after, expected", [
    # Replacing a selected phrase mid-sentence (the reported bug)
    ("Some words.", "if I mess up and have to change ", " by hand.", "some words"),
    ("Most recent.", "doesn't have memory of the ", " sentence.", "most recent"),
    # Continuing a sentence at the end of a field
    ("Or dictation.", "the most recent sentence", "", " or dictation. "),
    # Before existing punctuation: no double period
    ("From Herro.", "then use the dictation", ".", " from Herro"),
    # New sentence after a finished one
    ("the next part.", "First sentence.", "", " The next part. "),
    ("the next part.", "First sentence. ", "", "The next part. "),
    # Names, acronyms and I keep their capitals mid-sentence
    ("Claude Code is great.", "I think ", " and fast", "Claude Code is great"),
    ("API keys.", "store the ", " safely", "API keys"),
    ("I think so.", "well, ", " anyway", "I think so"),
    # Inserting before a word that starts a new sentence keeps the period
    ("That works.", "Done. ", " Next item.", "That works."),
    # Empty field / start of a line
    ("hello there.", "", "", "Hello there. "),
    ("hello there.", "Line one\n", "", "Hello there. "),
    # Right after an opening bracket or quote: no leading space
    ("For example.", "(", ")", "for example"),
    # Question kept when it ends the text before a closing quote
    ("Are you sure?", 'She asked "', '"', "are you sure?"),
    # Directly followed by a word (no space in between)
    ("Quick.", "a ", "fox", "quick "),
])
def test_fit(dictated, before, after, expected):
    assert fit(dictated, S(before, after), is_word=WORDS.__contains__) == expected


def test_no_context_keeps_old_behaviour():
    assert fit("Hello there.", None) == "Hello there. "
    assert fit("Hello there.", None, trailing_space=False) == "Hello there."


def test_a_lowercased_mid_sentence():
    assert fit("A quick fix.", S("we need ", " here")) == "a quick fix"


def test_names_and_dictionary_words_keep_capitals():
    is_word = WORDS.__contains__
    assert fit("Google it.", S("just ", " now"), is_word=is_word) == "google it"
    assert fit("Parakeet runs locally.", S("and ", " on the GPU"), is_word=is_word,
               keep={"Parakeet"}) == "Parakeet runs locally"
    assert fit("Wispr Flow does that.", S("and ", " too"), is_word=is_word) == "Wispr Flow does that"


def test_without_spell_checker_only_common_words_change():
    assert fit("Quick fix.", S("a ", " here")) == "Quick fix"
    assert fit("Some fix.", S("a ", " here")) == "some fix"


def test_bullet_list_starts_sentence():
    assert fit("check the logs.", S("- ", "")) == "Check the logs. "
    assert fit("second item.", S("First\n  * ", "")) == "Second item. "
    assert fit("third item.", S("• ", "")) == "Third item. "


def test_mixed_case_dictionary_word_at_sentence_start():
    assert fit("iPhone is ready.", S("Done. ", ""), keep={"iPhone"}) == "iPhone is ready. "
    assert fit("would that work?", S("Done. ", ""), keep={"would"}) == "Would that work? "

