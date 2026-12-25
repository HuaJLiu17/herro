//! Synthetic numeric and seam comparisons against the unchanged Python oracle.
//! No model, microphone, production profile, or desktop input is used.
use herro_core::speech;
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn audio(case: &Value) -> Vec<f32> {
    if let Some(values) = case["audio"].as_array() {
        return values.iter().map(|x| x.as_f64().unwrap() as f32).collect();
    }
    let mut samples = vec![
        case["base"].as_f64().unwrap_or(0.0) as f32;
        case["length"].as_u64().unwrap() as usize
    ];
    if let Some(edits) = case["edits"].as_array() {
        for edit in edits {
            samples[edit[0].as_u64().unwrap() as usize..edit[1].as_u64().unwrap() as usize]
                .fill(edit[2].as_f64().unwrap() as f32);
        }
    }
    samples
}

#[test]
fn speech_algorithms_match_legacy_numeric_and_text_oracles() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let python = root.join(".venv/Scripts/python.exe");
    if !python.is_file() {
        return;
    }
    let mut cases = Vec::new();
    for rate in [
        8_000_u32, 11_025, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000,
    ] {
        for length in [0_usize, 1, 2, 3, 7, 11, 200, 1001] {
            let samples: Vec<f32> = (0..length)
                .map(|i| (((i * 1709 + 23) % 65521) as f64 / 32768.0 - 1.0) as f32)
                .collect();
            cases.push(json!({"kind":"resample","sr":rate,"audio":samples}));
        }
        let frame = rate as usize * 20 / 1000;
        for amplitude in [0.0, 0.0039, 0.004, 0.0040001, 0.1] {
            for frames in [0_usize, 1, 3, 20, 51] {
                cases.push(
                    json!({"kind":"speech","sr":rate,"base":amplitude,"length":frame*frames}),
                );
            }
        }
        let length = rate as usize * 3;
        for gap in [frame * 3, frame * 12, frame * 13, rate as usize] {
            cases.push(json!({"kind":"speech","sr":rate,"base":0.1,"length":length,
                "edits":[[rate as usize,rate as usize+gap,0.0001]]}));
        }
    }
    for rate in [100_u32, 8_000, 16_000, 44_100, 48_000] {
        let sr = rate as usize;
        for seconds in [0_usize, 10, 24, 25, 30, 61] {
            cases.push(json!({"kind":"split","sr":rate,"base":0.2,"length":seconds*sr}));
        }
        cases.push(json!({"kind":"split","sr":rate,"base":0.2,"length":30*sr,
            "edits":[[18*sr,18*sr+sr/10,0.0],[12*sr,12*sr+sr/5,0.01]]}));
    }
    for parts in [
        vec!["Open the studio.", "folder and check."],
        vec!["We are trying to", "Have a clean pipeline."],
        vec!["Talk to", "Claude about it."],
        vec!["First sentence.", "Second sentence."],
        vec!["  ", "hello", "", "World"],
        vec![" A line.\u{001c}", "\u{001c}and another. "],
        vec!["An unfinished", "Write-up"],
        vec!["An unfinished", "Write, more"],
        vec!["¡Hola!", "Ésta es otra."],
        vec!["前の文。", "次の文。"],
    ] {
        cases.push(json!({"kind":"join","parts":parts}));
    }
    let profile = std::env::temp_dir().join(format!("herro-speech-oracle-{}", std::process::id()));
    let script = r#"
import json,sys,numpy as np
from herro.engine import resample,split_long,join_chunks
from herro.audio import speech_seconds
def audio(c):
    if 'audio' in c: return np.array(c['audio'],dtype=np.float32)
    a=np.full(c['length'],c.get('base',0),np.float32)
    for lo,hi,value in c.get('edits',[]): a[lo:hi]=value
    return a
results=[]
for c in json.load(sys.stdin):
    kind=c['kind']
    if kind=='resample': results.append(resample(audio(c),c['sr']).tolist())
    elif kind=='speech': results.append(speech_seconds(audio(c),c['sr']))
    elif kind=='split': results.append([len(x) for x in split_long(audio(c),c['sr'])])
    else: results.append(join_chunks(c['parts']))
json.dump(results,sys.stdout,ensure_ascii=False,allow_nan=False)
"#;
    let mut child = Command::new(python)
        .args(["-B", "-c", script])
        .current_dir(&root)
        .env("APPDATA", &profile)
        .env("HERRO_PROFILE", profile.join("Herro"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("launch isolated legacy speech oracle");
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(&serde_json::to_vec(&cases).unwrap())
        .unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "legacy oracle failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected: Vec<Value> = serde_json::from_slice(&output.stdout).expect("oracle JSON");
    assert_eq!(cases.len(), expected.len());
    let mut failures = Vec::new();
    for (index, (case, expected)) in cases.iter().zip(&expected).enumerate() {
        let rate = case["sr"].as_u64().unwrap_or(16_000) as u32;
        let kind = case["kind"].as_str().unwrap();
        let actual = match kind {
            "resample" => json!(speech::resample(&audio(case), rate).unwrap()),
            "speech" => json!(speech::speech_seconds(&audio(case), rate)),
            "split" => json!(
                speech::split_long(&audio(case), rate)
                    .unwrap()
                    .iter()
                    .map(|r| r.len())
                    .collect::<Vec<_>>()
            ),
            _ => json!(speech::join_chunks(
                &case["parts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s.as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            )),
        };
        let equal = if kind == "resample" {
            let left = actual.as_array().unwrap();
            let right = expected.as_array().unwrap();
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(a, b)| (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() <= 1e-6)
        } else if kind == "speech" {
            (actual.as_f64().unwrap() - expected.as_f64().unwrap()).abs() <= 1e-12
        } else {
            actual == *expected
        };
        if !equal {
            let description = if kind == "resample" {
                format!(
                    "resample length={}",
                    case["audio"].as_array().unwrap().len()
                )
            } else {
                case.to_string()
            };
            failures.push(format!(
                "case {index} {description}: Rust={actual}; Python={expected}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches among {} cases:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    eprintln!("{} speech numeric/text oracle cases passed", cases.len());
}
