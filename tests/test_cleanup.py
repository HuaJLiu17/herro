from herro.cleanup import clean, remove_fillers, tidy
from herro.engine import split_long
from herro.store import DictEntry
import numpy as np

D = [
    DictEntry(1, "Herro", ["harrow", "herrow"]),
    DictEntry(2, "Claude Code", ["cloud code", "claw code"]),
    DictEntry(3, "API", []),
]


def test_fillers():
    assert clean("Um, so I think this works.", []) == "So I think this works."
    assert clean("I, uh, think it works.", []) == "I think it works."
    assert clean("It works, uh.", []) == "It works."
    assert clean("We should umm ship it. Uh, tomorrow.", []) == "We should ship it. Tomorrow."
    assert clean("Umbrella and humming are words.", []) == "Umbrella and humming are words."
    assert clean("Um, uh, okay.", []) == "Okay."


def test_fillers_can_be_kept():
    assert clean("Um, so yes.", [], fillers=False) == "Um, so yes."


def test_dictionary():
    assert clean("This is a test of Harrow.", D) == "This is a test of Herro."
    assert clean("harrow's hotkey works", D) == "Herro's hotkey works"
    assert clean("I use cloud  code daily and claw-code too.", D) == "I use Claude Code daily and Claude Code too."
    assert clean("the api is fine", D) == "The API is fine"
    assert clean("Harrowing news", D) == "Harrowing news"


def test_tidy():
    assert tidy("hello , world .") == "Hello, world."
    assert tidy("one.two") == "One.two"
    assert tidy("price is 1,000 dollars") == "Price is 1,000 dollars"


def test_split_long():
    sr = 16000
    audio = np.random.default_rng(0).normal(0, 0.1, 60 * sr).astype(np.float32)
    audio[20 * sr : 20 * sr + sr // 5] = 0  # a pause at 20 s
    chunks = split_long(audio, sr)
    assert sum(len(c) for c in chunks) == len(audio)
    assert all(len(c) <= 24 * sr for c in chunks)
    assert abs(len(chunks[0]) - 20.1 * sr) < 0.2 * sr


def test_collapse_model_loops():
    from herro.cleanup import collapse_repeats
    # A loop: four words out of 0.6 s of measured speech is physically impossible.
    assert collapse_repeats("Jeff, Jeff, Jeff, Jeff.", speech=0.6) == "Jeff."
    assert collapse_repeats("Hello, hello, hello.", speech=0.5) == "Hello."
    assert collapse_repeats("What is that? What is that? What is that?", speech=1.0) == "What is that?"

    # Real speech that repeats takes real time, so it is left alone.
    assert collapse_repeats("No, no, no, that is wrong.", speech=2.0) == "No, no, no, that is wrong."
    assert collapse_repeats("Okay, okay, okay, I will do it.", speech=2.2) == "Okay, okay, okay, I will do it."
    assert collapse_repeats("Wait, wait, wait, listen.", speech=1.8) == "Wait, wait, wait, listen."
    # Digits are never collapsed: a repeated digit is a code, not a loop.
    assert collapse_repeats("My code is 7, 7, 7, 2.", speech=0.8) == "My code is 7, 7, 7, 2."
    # Without a measurement, nothing is collapsed.
    assert collapse_repeats("Jeff, Jeff, Jeff, Jeff.") == "Jeff, Jeff, Jeff, Jeff."
    # Two repeats are normal speech at any speed
    assert collapse_repeats("Yeah, yeah.", speech=0.4) == "Yeah, yeah."
    assert collapse_repeats("I said go go go now.", speech=0.5) == "I said go go go now."
    assert collapse_repeats("", speech=1.0) == ""


def test_clean_collapses_then_applies_dictionary():
    assert clean("Harrow, harrow, harrow.", [D[0]], speech=0.6) == "Herro."
    assert clean("Harrow, harrow, harrow.", [D[0]], speech=3.0) == "Herro, Herro, Herro."


def test_hyphenated_aliases_match():
    entry = DictEntry(7, "GPT-4", ["gpt four", "gpt-four"])
    assert clean("I used gpt four today.", [entry]) == "I used GPT-4 today."
    assert clean("I used gpt-four today.", [entry]) == "I used GPT-4 today."


def test_punctuation_entries_do_not_pile_up():
    # A dictionary entry that inserts punctuation by voice ("dot" -> ".")
    dot = DictEntry(9, ".", ["dot", "ta"])
    assert clean("Ta ta ta.", [dot]) == "."
    assert clean("That is a lot, ta.", [dot]) == "That is a lot."
    assert clean("Put a dot there.", [dot]) == "Put a. There."
    assert clean("No dictionary here.", []) == "No dictionary here."


def test_hyphenated_words_survive_filler_removal():
    assert clean("Mm-hmm.", []) == "Mm-hmm."
    assert clean("Mm-hmm, that works.", []) == "Mm-hmm, that works."
    assert clean("Uh-huh, I see.", []) == "Uh-huh, I see."


def test_collapse_stutters():
    assert clean("And then and then write up the plan.", []) == "And then write up the plan."
    assert clean("Give me give me a second.", []) == "Give me a second."
    assert clean("Like, uh, like this.", []) == "Like this."
    assert clean("In in the folder.", []) == "In the folder."
    assert clean("What what is that?", []) == "What is that?"
    # Legitimate English double words, chants, numbers, and spelled letters are untouched.
    assert clean("I know that that works.", []) == "I know that that works."
    assert clean("I had had enough.", []) == "I had had enough."
    assert clean("Give her her book.", []) == "Give her her book."
    assert clean("Twenty twenty seven.", []) == "Twenty twenty seven."
    assert clean("Blah blah blah.", []) == "Blah blah blah."
    assert clean("F F M P E G.", []) == "F F M P E G."
    assert clean("Yeah, yeah.", []) == "Yeah, yeah."
    assert clean("I said go go go now.", []) == "I said go go go now."


def test_mixed_case_dictionary_keeps_leading_lowercase_at_sentence_start():
    entries = [
        DictEntry(11, "iPhone", ["eye phone"]),
        DictEntry(12, "onnx-asr", ["onnx asr"]),
        DictEntry(13, "would", ["wood"]),
    ]
    assert clean("eye phone is ready. eye phone works.", entries) == "iPhone is ready. iPhone works."
    assert clean("onnx asr runs fast.", entries) == "onnx-asr runs fast."
    assert clean("wood that work?", entries) == "Would that work?"

