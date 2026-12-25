"""Compare the Rust RPC executable with preserved Python behavior on synthetic data.

This is an oracle adapter, not an application runtime. It creates temporary
profiles, never opens the user's profile, and does not enable model loading,
microphone capture, desktop hooks or simulated input. Run with the app's venv.
"""
from __future__ import annotations

import argparse
from collections import deque
from dataclasses import asdict, is_dataclass
import importlib
import hashlib
import json
import math
import os
from pathlib import Path
import queue
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from types import ModuleType


ROOT = Path(__file__).resolve().parents[1]
ORACLE_PACKAGE = "_herro_parity_oracle"


def load_oracle(root: Path):
    """Load a separate package so current herro imports cannot replace the oracle."""
    package_path = root / "herro"
    if not (package_path / "cleanup.py").is_file():
        raise ValueError(f"Oracle package is missing: {package_path}")
    package = ModuleType(ORACLE_PACKAGE)
    package.__path__ = [str(package_path)]
    package.__package__ = ORACLE_PACKAGE
    sys.modules[ORACLE_PACKAGE] = package
    return {
        name: importlib.import_module(f"{ORACLE_PACKAGE}.{name}")
        for name in (
            "cleanup", "context", "engine", "audio", "store", "config",
            "writing", "learning", "accuracy", "app_context",
        )
    }


def plain(value):
    if is_dataclass(value):
        result = asdict(value)
        if hasattr(value, "corrected"):
            result["corrected"] = value.corrected
        return result
    if isinstance(value, dict):
        return {key: plain(item) for key, item in value.items()}
    if isinstance(value, (tuple, list)):
        return [plain(item) for item in value]
    return value


def equivalent(expected, actual, tolerance=0.0):
    if isinstance(expected, bool) or isinstance(actual, bool):
        return type(expected) is type(actual) and expected == actual
    if isinstance(expected, (int, float)) and isinstance(actual, (int, float)):
        return math.isclose(expected, actual, rel_tol=tolerance, abs_tol=tolerance)
    if isinstance(expected, list) and isinstance(actual, list):
        return len(expected) == len(actual) and all(
            equivalent(left, right, tolerance) for left, right in zip(expected, actual)
        )
    if isinstance(expected, dict) and isinstance(actual, dict):
        return expected.keys() == actual.keys() and all(
            equivalent(expected[key], actual[key], tolerance) for key in expected
        )
    return type(expected) is type(actual) and expected == actual


def build_cases(oracle):
    import numpy as np

    cases = []

    def add(name, op, args, expected, tolerance=0.0):
        cases.append({"name": name, "op": op, "args": plain(args),
                      "expected": plain(expected), "tolerance": tolerance})

    entry_sets = [
        [],
        [oracle["store"].DictEntry(1, "Herro", ["harrow", "herrow"]),
         oracle["store"].DictEntry(2, "Claude Code", ["cloud code", "claw code"]),
         oracle["store"].DictEntry(3, "API", [])],
        [oracle["store"].DictEntry(4, "iPhone", ["eye phone"]),
         oracle["store"].DictEntry(5, "onnx-asr", ["onnx asr"]),
         oracle["store"].DictEntry(6, "would", ["wood"]),
         oracle["store"].DictEntry(7, "GPT-4", ["gpt four", "gpt-four"])],
        [oracle["store"].DictEntry(8, ".", ["dot", "ta"]),
         oracle["store"].DictEntry(9, "Straße", ["strasse"]),
         oracle["store"].DictEntry(10, "café", ["cafe"])],
    ]
    clean_texts = [
        "", "  ", "hello , world .", "one.two", "price is 1,000 dollars",
        "Um, so I think this works.", "I, uh, think it works.", "It works, uh.",
        "We should umm ship it. Uh, tomorrow.", "Umbrella and humming are words.",
        "Um, uh, okay.", "This is a test of Harrow.", "harrow's hotkey works",
        "I use cloud  code daily and claw-code too.", "the api is fine", "Harrowing news",
        "Jeff, Jeff, Jeff, Jeff.", "Hello, hello, hello.",
        "What is that? What is that? What is that?", "No, no, no, that is wrong.",
        "Okay, okay, okay, I will do it.", "Wait, wait, wait, listen.",
        "My code is 7, 7, 7, 2.", "Yeah, yeah.", "I said go go go now.",
        "Harrow, harrow, harrow.", "I used gpt four today.", "I used gpt-four today.",
        "Ta ta ta.", "That is a lot, ta.", "Put a dot there.", "Mm-hmm.",
        "Mm-hmm, that works.", "Uh-huh, I see.", "And then and then write up the plan.",
        "Give me give me a second.", "Like, uh, like this.", "In in the folder.",
        "What what is that?", "I know that that works.", "I had had enough.",
        "Give her her book.", "Twenty twenty seven.", "Blah blah blah.", "F F M P E G.",
        "eye phone is ready. eye phone works.", "onnx asr runs fast.", "wood that work?",
        "strasse cafe café STRASSE.", "Σίσυφος και Straße.", "مرحبا بالعالم.",
        "Hello\n\nworld.\tUm, hello.", "don't remove 12.50 or https://example.com/a.",
    ]
    for group_index, entries in enumerate(entry_sets):
        for text_index, text in enumerate(clean_texts):
            for fillers in (False, True):
                for speech in (None, 0.6, 3.0):
                    add(f"cleanup/{group_index}/{text_index}/{fillers}/{speech}", "text.clean",
                        {"text": text, "entries": entries, "remove_fillers": fillers,
                         "speech": speech},
                        oracle["cleanup"].clean(text, entries, fillers=fillers, speech=speech))

    fit_rows = [
        ("Some words.", "if I mess up and have to change ", " by hand."),
        ("Most recent.", "doesn't have memory of the ", " sentence."),
        ("Or dictation.", "the most recent sentence", ""),
        ("From Herro.", "then use the dictation", "."),
        ("the next part.", "First sentence.", ""),
        ("the next part.", "First sentence. ", ""),
        ("Claude Code is great.", "I think ", " and fast"),
        ("API keys.", "store the ", " safely"), ("I think so.", "well, ", " anyway"),
        ("That works.", "Done. ", " Next item."), ("hello there.", "", ""),
        ("hello there.", "Line one\n", ""), ("For example.", "(", ")"),
        ("Are you sure?", 'She asked "', '"'), ("Quick.", "a ", "fox"),
        ("A quick fix.", "we need ", " here"), ("Google it.", "just ", " now"),
        ("Parakeet runs locally.", "and ", " on the GPU"),
        ("check the logs.", "- ", ""), ("second item.", "First\n  * ", ""),
        ("third item.", "• ", ""), ("iPhone is ready.", "Done. ", ""),
        ("would that work?", "Done. ", ""), ("Éclair.", "a ", " here"),
        ("", "prefix", "suffix"), ("Hello…", "Ready… “", "”"),
    ]
    ordinary = ["quick", "some", "most", "or", "from", "that", "the", "google", "parakeet", "hello"]
    for index, (text, before, after) in enumerate(fit_rows):
        for trailing in (False, True):
            for keep, words in (([], []), (["Parakeet", "iPhone"], ordinary)):
                ctx = oracle["context"].Surroundings(before, after)
                add(f"fit/{index}/{trailing}/{bool(words)}", "text.fit",
                    {"text": text, "context": asdict(ctx), "trailing_space": trailing,
                     "keep": keep, "ordinary": words},
                    oracle["context"].fit(text, ctx, trailing_space=trailing,
                        keep=set(keep), is_word=set(words).__contains__ if words else None))
    for text in ("Hello there.", "", "  test  "):
        for trailing in (False, True):
            add(f"fit/no-context/{text}/{trailing}", "text.fit",
                {"text": text, "context": None, "trailing_space": trailing,
                 "keep": [], "ordinary": []}, oracle["context"].fit(text, None, trailing))

    writing_rows = [
        "Um, harrow is ready.", "Email test@example.com and open https://example.com/a?q=1.",
        "First inspect the pump second call the vendor third write the report.",
        "Three tasks: first inspect the pump second call the vendor.",
        "Send sign off please.", "Set it to 5, actually 6.",
        "Book Tuesday, no, make that Thursday.", "Check January12th and unit 14.",
        "Use a new line between paragraphs.", "First part new paragraph second part.",
        "Say the phrase new line without changing it.", "", "cafe and strasse.",
    ]
    snippets = [oracle["store"].Snippet(1, "sign off", "Regards,\n  Example Person\nhttps://example.com"),
                oracle["store"].Snippet(2, "sign off please", "Exact  MULTILINE\n\nText!")]
    for mode in ("natural", "verbatim"):
        for index, raw in enumerate(writing_rows):
            for protected in (False, True):
                settings = oracle["config"].Settings(writing_style=mode)
                context = oracle["writing"].WritingContext(app="test-editor", protected=protected)
                result = oracle["writing"].WritingEngine().process(
                    raw, settings, entry_sets[1] + entry_sets[3], snippets, context, 1.5)
                add(f"writing/{mode}/{index}/{protected}", "text.process",
                    {"raw": raw, "settings": asdict(settings),
                     "entries": entry_sets[1] + entry_sets[3], "snippets": snippets,
                     "context": asdict(context), "speech": 1.5}, result)
    # Equal-length title rules exercise insertion order rather than map-key sorting.
    for rules in ({"test|abcd": "verbatim", "test|wxyz": "natural"},
                  {"test|wxyz": "natural", "test|abcd": "verbatim"}):
        settings = oracle["config"].Settings(app_styles=rules)
        context = oracle["writing"].WritingContext(app="test", title="abcd wxyz")
        result = oracle["writing"].WritingEngine().process("Um, hello.", settings, context=context)
        add(f"writing/insertion-order/{list(rules)}", "text.process",
            {"raw": "Um, hello.", "settings": asdict(settings), "entries": [],
             "snippets": [], "context": asdict(context), "speech": None}, result)

    classifications = [
        ("chrome", "Inbox - Gmail", ""), ("chrome", "Document", "https://docs.google.com/document/d/id/edit"),
        ("chrome", "Inbox", "https://mail.google.com/mail/u/0/"),
        ("chrome", "Gmail", "https://mail.google.com.evil.example/"),
        ("chrome", "GitHub", "https://github.com/owner/repo"),
        ("chrome", "ChatGPT", "chatgpt.com"), ("outlook", "", ""),
        ("olk", "", ""), ("thunderbird", "", ""), ("ms-teams", "", ""),
        ("slack", "", ""), ("Discord", "", ""), ("WhatsApp", "", ""),
        ("notepad", "", ""), ("WINWORD", "", ""), ("code", "", ""),
        ("chrome", "", "https://company.slack.com/client"), ("", "", ""),
    ]
    for index, (app, title, address) in enumerate(classifications):
        add(f"classify/{index}", "text.classify", {"app": app, "title": title, "address": address},
            oracle["app_context"].classify(app, title, address))

    corrections = [
        ("Ask Ruber to inspect it.", "Ask Rupert to inspect it."),
        ("Ask cloud code to inspect it.", "Ask Claude Code to inspect it."),
        ("The pump is running.", "The pump is not running."),
        ("Approve it.", "Do not approve it."), ("Go Tuesday.", "Go Thursday."),
        ("The pump is working.", "The pump was working."), ("Same text.", "Same text!"),
        ("", "New text"), ("Contact cafe now.", "Contact café now."),
        ("The price is 12.", "The price is 14."), ("Call Jen tomorrow.", "Call Jenn tomorrow."),
        ("Ask Apple Support.", "Ask Maple Support."), ("Move the document.", "Delete the document."),
        ("Send a report.", "Send the report."), ("red red red red", "red red blue red"),
    ]
    for index, (before, after) in enumerate(corrections):
        add(f"learning/{index}", "text.correction_pair", {"before": before, "after": after},
            oracle["learning"].correction_pair(before, after))

    wer_rows = [("", ""), ("", "one two"), ("a b", "a b"), ("a b", "a c"),
                ("Hello, world!", "hello world"), ("Straße café", "STRASSE CAFÉ"),
                ("one two three", "one four"), ("A_1 is 12.50", "a_1 is 1250")]
    for index, (reference, hypothesis) in enumerate(wer_rows):
        add(f"wer/{index}", "text.error_rate", {"reference": reference, "hypothesis": hypothesis},
            oracle["accuracy"].error_rate(reference, hypothesis), 1e-12)

    for index, parts in enumerate([
        [], [""], [" ", ""], ["First sentence.", "Second sentence."],
        ["Open the AI Video Studio.", "folder and check the slate."],
        ["And then and then", "Write up the plan for the recommendations."],
        ["We are trying to", "Have a clean pipeline."], ["Talk to", "Claude about it."],
        ["A.", "b.", "C."], [" Café ", "works."],
    ]):
        add(f"join/{index}", "speech.join_chunks", {"parts": parts}, oracle["engine"].join_chunks(parts))
    for sr in (8000, 16000, 22050, 48000):
        for length in (0, 1, 2, 3, 7, 100):
            audio = np.sin(np.arange(length) * 0.3).astype(np.float32)
            add(f"resample/{sr}/{length}", "speech.resample", {"audio": audio.tolist(), "sr": sr},
                oracle["engine"].resample(audio, sr).tolist(), 2e-6)
    for index in range(4):
        sr = 100
        audio = np.full((12 if index == 0 else 60) * sr, 0.2, dtype=np.float32)
        if index:
            audio[12 * sr:int(12.2 * sr)] = 0.01
            audio[18 * sr:int(18.1 * sr)] = 0.0
        add(f"split/{index}", "speech.split_long", {"audio": audio.tolist(), "sr": sr},
            [len(chunk) for chunk in oracle["engine"].split_long(audio, sr)])
    for index, audio in enumerate([
        np.zeros(0, np.float32), np.zeros(100, np.float32), np.full(100, 0.12, np.float32),
        np.concatenate((np.full(100, 0.12), np.zeros(400), np.full(100, 0.12))).astype(np.float32),
        np.concatenate((np.full(100, 0.12), np.zeros(10), np.full(100, 0.12))).astype(np.float32),
    ]):
        add(f"speech-duration/{index}", "speech.speech_seconds", {"audio": audio.tolist(), "sr": 100},
            oracle["audio"].speech_seconds(audio, 100), 1e-12)
    return cases


class RpcClient:
    def __init__(self, executable: Path, profile: Path, timeout: float):
        self.timeout = timeout
        self.serial = 0
        self.events = 0
        self.lines = queue.Queue()
        self.stderr = deque(maxlen=200)
        self.process = subprocess.Popen(
            [str(executable), "--rpc", "--profile", str(profile)],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            text=True, encoding="utf-8", bufsize=1, cwd=ROOT,
            creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0,
        )

        def read_stdout():
            try:
                for line in self.process.stdout:
                    self.lines.put(line)
            finally:
                self.lines.put(None)

        def read_stderr():
            for line in self.process.stderr:
                self.stderr.append(line.rstrip())

        threading.Thread(target=read_stdout, daemon=True).start()
        threading.Thread(target=read_stderr, daemon=True).start()

    def call(self, op, args):
        self.serial += 1
        request_id = self.serial
        request = {"id": request_id, "op": op, "args": args}
        self.process.stdin.write(json.dumps(request, ensure_ascii=False, allow_nan=False) + "\n")
        self.process.stdin.flush()
        deadline = time.monotonic() + self.timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"RPC timeout: {op}")
            try:
                line = self.lines.get(timeout=remaining)
            except queue.Empty as exc:
                raise TimeoutError(f"RPC timeout: {op}") from exc
            if line is None:
                raise RuntimeError(f"RPC EOF during {op}; exit={self.process.poll()}; stderr={list(self.stderr)}")
            response = json.loads(line)
            if "event" in response:
                self.events += 1
                continue
            if response.get("id") != request_id:
                raise RuntimeError(f"Out-of-order RPC response: expected {request_id}, got {response!r}")
            if not response.get("ok"):
                raise RuntimeError(f"RPC {op}: {response.get('error', response)!r}")
            return response.get("result")

    def close(self):
        if self.process.poll() is None:
            self.process.stdin.close()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)


def prepare_store(oracle, temp_root):
    legacy_path = temp_root / "legacy.db"
    legacy = oracle["store"].Store(legacy_path)
    legacy.close()
    db = sqlite3.connect(legacy_path)
    with db:
        db.executemany(
            "INSERT INTO history(id,created,raw,text,duration,latency,app,speech) VALUES(?,?,?,?,?,?,?,?)",
            [(101, 1700000000.0, "um hello", "Hello", 2.5, 0.12, "test", None),
             (102, 1700000001.0, "cafe", "café", 8.0, 0.25, "éditeur", 6.0),
             (103, 1700000002.0, "a b c d e", "A b c d e", 9.0, 0.31, "notepad", 5.0)],
        )
    db.close()
    rust_profile = temp_root / "rust-profile"
    rust_profile.mkdir()
    shutil.copy2(legacy_path, rust_profile / "herro.db")
    settings = asdict(oracle["config"].Settings())
    settings.update(hotkey="6", microphone="Synthetic parity microphone", trailing_space=False,
                    opaque_legacy_setting={"nested": ["kept", 17, None]})
    encoded_settings = json.dumps(settings, ensure_ascii=False)
    (rust_profile / "settings.json").write_text(encoded_settings, encoding="utf-8")
    legacy_settings = temp_root / "legacy.settings.json"
    legacy_settings.write_text(encoded_settings, encoding="utf-8")
    oracle["config"].SETTINGS_PATH = legacy_settings
    return legacy_path, rust_profile


def run_store_cases(client, oracle, legacy_path, report):
    store = oracle["store"].Store(legacy_path)
    operations = [
        ("history", {}), ("history", {"query": "café", "limit": 10}), ("stats", {}),
        ("dictionary", {}), ("snippets", {}), ("learned_terms", {}),
        ("upsert_word", {"word": "Straße", "sounds_like": "strasse, street"}),
        ("upsert_word", {"word": "API", "sounds_like": "a p i, api"}), ("dictionary", {}),
        ("save_snippet", {"trigger": "test signoff", "text": "Exact\n  multiline café"}),
        ("snippets", {}),
        ("remember_correction", {"scope": "slack", "old": "Ruber", "new": "Rupert"}),
        ("remember_correction", {"scope": "slack", "old": "Ruber", "new": "Different"}),
        ("correction_allowed", {"scope": "gmail", "old": "Ruber", "new": "Rupert"}),
        ("deny_correction", {"scope": "gmail", "old": "Ruber", "new": "Rupert"}),
        ("remember_correction", {"scope": "gmail", "old": "Ruber", "new": "Rupert"}),
        ("dictionary_for", {"scope": "slack"}), ("dictionary_for", {"scope": "gmail"}),
        ("learned_terms", {}), ("forget_term", {"term_id": 1}), ("learned_terms", {}),
        ("delete_snippet", {"entry_id": 1}), ("snippets", {}),
        ("delete_history", {"item_id": 101}), ("history", {}), ("stats", {}),
        ("delete_word", {"entry_id": 1}), ("dictionary", {}),
    ]
    try:
        for index, (method, args) in enumerate(operations):
            expected = plain(getattr(store, method)(**args))
            case = {"name": f"store/{index}/{method}", "op": "store." + method,
                    "args": args, "expected": expected, "tolerance": 0.0}
            check_case(client, case, report)
        for index, args in enumerate([
            {"trigger": "", "text": "invalid"},
            {"trigger": "x" * 121, "text": "invalid"},
            {"trigger": "valid trigger", "text": ""},
            {"trigger": "valid trigger", "text": "x" * 12001},
        ]):
            report["checked"] += 1
            try:
                store.save_snippet(**args)
            except ValueError:
                pass
            else:
                raise AssertionError("Invalid snippet fixture was not rejected by the Python oracle")
            try:
                client.call("store.save_snippet", args)
            except RuntimeError:
                report["passed"] += 1
            else:
                report["failures"].append({"name": f"store/reject-invalid-snippet/{index}",
                                           "error": "Rust accepted a snippet rejected by the oracle"})
    finally:
        store.close()


def database_snapshot(path):
    with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as database:
        result = {"integrity": database.execute("PRAGMA integrity_check").fetchall(), "tables": {}}
        table_names = sorted(row[0] for row in database.execute(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"))
        for table in table_names:
            # Table identifiers come from sqlite_master in these synthetic databases.
            escaped = '"' + table.replace('"', '""') + '"'
            columns = [row[1] for row in database.execute("PRAGMA table_info(" + escaped + ")")]
            rows = database.execute("SELECT * FROM " + escaped).fetchall()
            result["tables"][table] = {"columns": columns, "rows": sorted(rows, key=repr)}
        return plain(result)


def run_settings_cases(client, oracle, rust_profile, report):
    expected = asdict(oracle["config"].Settings.load())
    expected["opaque_legacy_setting"] = {"nested": ["kept", 17, None]}
    check_case(client, {"name": "settings/loaded-nondefault-and-opaque", "op": "settings.get",
                       "args": {}, "expected": expected}, report)
    changes = {"trailing_space": True, "remove_fillers": False, "microphone": "Another synthetic microphone",
               "learning_countdown": 17, "opaque_second_setting": ["still retained"]}
    expected.update(changes)
    check_case(client, {"name": "settings/update-preserves-existing-and-opaque", "op": "settings.update",
                       "args": {"changes": changes}, "expected": expected}, report)
    check_case(client, {"name": "settings/get-after-update", "op": "settings.get",
                       "args": {}, "expected": expected}, report)
    report["checked"] += 1
    saved = json.loads((rust_profile / "settings.json").read_text(encoding="utf-8-sig"))
    if equivalent(expected, saved):
        report["passed"] += 1
    else:
        report["failures"].append({"name": "settings/persisted-compatible-json", "expected": expected,
                                   "actual": saved})


def check_case(client, case, report):
    report["checked"] += 1
    try:
        actual = client.call(case["op"], case["args"])
        if equivalent(case["expected"], actual, case.get("tolerance", 0.0)):
            report["passed"] += 1
        else:
            report["failures"].append({"name": case["name"], "op": case["op"],
                "args": case["args"], "expected": case["expected"], "actual": actual})
    except Exception as exc:
        report["failures"].append({"name": case["name"], "op": case["op"], "error": str(exc)})


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--executable", type=Path, default=ROOT / "target" / "debug" / "herro.exe")
    parser.add_argument("--oracle-root", type=Path, default=ROOT)
    parser.add_argument("--report", type=Path)
    parser.add_argument("--write-fixtures", type=Path)
    parser.add_argument("--generate-only", action="store_true")
    parser.add_argument("--filter", default="", help="Only run matching case names; store is included when matching")
    parser.add_argument("--timeout", type=float, default=20.0)
    args = parser.parse_args(argv)
    started = time.monotonic()
    report = {"checked": 0, "passed": 0, "failures": [], "synthetic_data_only": True,
              "oracle_root": str(args.oracle_root.resolve()), "executable": str(args.executable.resolve()),
              "qualification": "Pure RPC parity only; no live microphone, model, hook or input qualification"}
    with tempfile.TemporaryDirectory(prefix="herro-rust-parity-") as temp_dir:
        temp_root = Path(temp_dir)
        # Set before importing the oracle config, which creates its APP_DIR.
        os.environ["APPDATA"] = str(temp_root / "oracle-appdata")
        os.environ["QT_QPA_PLATFORM"] = "offscreen"
        oracle = load_oracle(args.oracle_root.resolve())
        report["oracle_source_sha256"] = {
            name: hashlib.sha256(Path(module.__file__).read_bytes()).hexdigest()
            for name, module in oracle.items()
        }
        cases = build_cases(oracle)
        if args.filter:
            cases = [case for case in cases if args.filter in case["name"]]
        if args.write_fixtures:
            args.write_fixtures.parent.mkdir(parents=True, exist_ok=True)
            args.write_fixtures.write_text(json.dumps(cases, ensure_ascii=False, indent=2), encoding="utf-8")
        report["generated_cases"] = len(cases)
        if not args.generate_only:
            if not args.executable.is_file():
                raise SystemExit(f"Rust executable is missing: {args.executable}")
            report["executable_sha256"] = hashlib.sha256(args.executable.read_bytes()).hexdigest()
            legacy_path, rust_profile = prepare_store(oracle, temp_root)
            client = RpcClient(args.executable.resolve(), rust_profile, args.timeout)
            try:
                for case in cases:
                    check_case(client, case, report)
                if not args.filter or "store" in args.filter:
                    run_store_cases(client, oracle, legacy_path, report)
                    report["checked"] += 1
                    expected = database_snapshot(legacy_path)
                    actual = database_snapshot(rust_profile / "herro.db")
                    if equivalent(expected, actual):
                        report["passed"] += 1
                    else:
                        report["failures"].append({"name": "store/final-logical-database", "expected": expected,
                                                   "actual": actual})
                if not args.filter or "settings" in args.filter:
                    run_settings_cases(client, oracle, rust_profile, report)
                report["events_ignored"] = client.events
                report["stderr_tail"] = list(client.stderr)
            finally:
                client.close()
    report["elapsed_seconds"] = round(time.monotonic() - started, 3)
    report["failed"] = len(report["failures"])
    if args.report:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    summary = {key: report[key] for key in ("generated_cases", "checked", "passed", "failed", "elapsed_seconds")}
    print(json.dumps(summary))
    for failure in report["failures"][:12]:
        print(json.dumps(failure, ensure_ascii=False))
    return 1 if report["failures"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
