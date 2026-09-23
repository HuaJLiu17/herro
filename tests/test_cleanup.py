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
    # Parakeet looping on a short clip: one spoken word came back four times.
    assert collapse_repeats("Jeff, Jeff, Jeff, Jeff.") == "Jeff."
    assert collapse_repeats("Hello, hello, hello.") == "Hello."
    assert collapse_repeats("What is that? What is that? What is that?") == "What is that?"
    # Speech that really repeats is left alone
    assert collapse_repeats("Yeah, yeah.") == "Yeah, yeah."
    assert collapse_repeats("Hello, hello.") == "Hello, hello."
    assert collapse_repeats("I said go go go now.") == "I said go go go now."
    assert collapse_repeats("Ta ta ta.") == "Ta ta ta."
    assert collapse_repeats("That is that is what it is.") == "That is that is what it is."
    # A loop in the middle of a sentence keeps the rest intact
    assert collapse_repeats("The plan is, no, no, no, we ship it.") == "The plan is, no, we ship it."
    assert collapse_repeats("") == ""


def test_clean_collapses_then_applies_dictionary():
    entry = D[0]  # Herro <- harrow
    assert clean("Harrow, harrow, harrow.", [entry]) == "Herro."


def test_punctuation_entries_do_not_pile_up():
    # A dictionary entry that inserts punctuation by voice ("dot" -> ".")
    dot = DictEntry(9, ".", ["dot", "ta"])
    assert clean("Ta ta ta.", [dot]) == "."
    assert clean("That is a lot, ta.", [dot]) == "That is a lot."
    assert clean("Put a dot there.", [dot]) == "Put a. There."
    assert clean("No dictionary here.", []) == "No dictionary here."
