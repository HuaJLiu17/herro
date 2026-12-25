//! Deterministic audio preparation previously provided by `engine.py`/`audio.py`.
use std::ops::Range;

pub const SAMPLE_RATE: u32 = 16_000;
pub const MAX_CHUNK_SECONDS: usize = 24;
pub const MAX_CAPTURE_SECONDS: usize = 600;

fn python_whitespace(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

// Use a balanced f32 reduction rather than a linear fold. The order matches the
// pinned NumPy oracle (2.4.6), including at the existing 0.004 silence boundary.
// Reference: numpy/_core/src/umath/loops_utils.h.src, FLOAT_pairwise_sum.
fn sum_squares(samples: &[f32]) -> f32 {
    if samples.len() < 8 {
        return samples.iter().fold(-0.0, |sum, value| sum + value * value);
    }
    if samples.len() > 128 {
        let middle = (samples.len() / 2) & !7;
        return sum_squares(&samples[..middle]) + sum_squares(&samples[middle..]);
    }
    let mut lanes: [f32; 8] = std::array::from_fn(|index| samples[index] * samples[index]);
    let complete = samples.len() & !7;
    for block in samples[8..complete].as_chunks::<8>().0 {
        for (sum, sample) in lanes.iter_mut().zip(block) {
            *sum += sample * sample;
        }
    }
    let combined = ((lanes[0] + lanes[1]) + (lanes[2] + lanes[3]))
        + ((lanes[4] + lanes[5]) + (lanes[6] + lanes[7]));
    samples[complete..]
        .iter()
        .fold(combined, |sum, sample| sum + sample * sample)
}

pub fn resample(audio: &[f32], sr: u32) -> Result<Vec<f32>, String> {
    if sr == 0 || sr > 384_000 || audio.iter().any(|x| !x.is_finite()) {
        return Err("audio has an invalid sample rate or nonfinite samples".into());
    }
    let n = (audio.len() as u64)
        .checked_mul(u64::from(SAMPLE_RATE))
        .ok_or("audio resampling length overflow")?
        / u64::from(sr);
    if n > (MAX_CAPTURE_SECONDS * SAMPLE_RATE as usize) as u64 {
        return Err("audio exceeds the 600-second capture limit".into());
    }
    if audio.is_empty() || sr == SAMPLE_RATE {
        return Ok(audio.to_vec());
    }
    let n = n as usize;
    if n == 0 {
        return Ok(Vec::new());
    }
    if audio.len() == 1 {
        return Ok(vec![audio[0]; n]);
    }
    let mut result = Vec::with_capacity(n);
    for index in 0..n {
        let pos = if n == 1 {
            0.0
        } else {
            index as f64 * (audio.len() - 1) as f64 / (n - 1) as f64
        };
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(audio.len() - 1);
        let frac = pos - lo as f64;
        result.push(
            (f64::from(audio[lo]) + frac * (f64::from(audio[hi]) - f64::from(audio[lo]))) as f32,
        );
    }
    Ok(result)
}

pub fn split_long(audio: &[f32], sr: u32) -> Result<Vec<Range<usize>>, String> {
    if !(10..=384_000).contains(&sr) || audio.iter().any(|x| !x.is_finite()) {
        return Err("invalid sample rate or samples for audio splitting".into());
    }
    let sr = sr as usize;
    let max_len = MAX_CHUNK_SECONDS * sr;
    let win = sr / 10;
    let mut result = Vec::new();
    let mut start = 0;
    while audio.len() - start > max_len {
        let lo = start + 10 * sr;
        let n = (max_len - 10 * sr) / win;
        let mut energy = Vec::with_capacity(n);
        for frame in audio[lo..lo + n * win].chunks_exact(win) {
            energy.push(sum_squares(frame) / win as f32);
        }
        let cut = if energy.len() >= 2 {
            let mut best = 0;
            let mut score = energy[0] + energy[1];
            for i in 1..energy.len() - 1 {
                let candidate = energy[i] + energy[i + 1];
                if candidate < score {
                    best = i;
                    score = candidate;
                }
            }
            lo + (best + 1) * win
        } else {
            lo + win / 2
        };
        result.push(start..cut);
        start = cut;
    }
    result.push(start..audio.len());
    Ok(result)
}

pub fn join_chunks(parts: &[String]) -> String {
    let mut parts = parts
        .iter()
        .map(|s| s.trim_matches(python_whitespace))
        .filter(|s| !s.is_empty());
    let Some(first) = parts.next() else {
        return String::new();
    };
    let mut out = first.to_owned();
    for next in parts {
        let first_char = next.chars().next().unwrap_or(' ');
        let mut next = next.to_owned();
        if out.ends_with('.') && first_char.is_lowercase() {
            out.pop();
            out = out.trim_end_matches(python_whitespace).to_owned();
        } else if !out.ends_with(['.', '!', '?']) && first_char.is_uppercase() {
            let first_word = next
                .split(python_whitespace)
                .find(|part| !part.is_empty())
                .unwrap_or("");
            let bare = first_word.trim_matches(|c| "\"'“”‘’(),.!?;:…-".contains(c));
            let title_case = first_word.chars().next().is_some_and(char::is_uppercase)
                && first_word.chars().skip(1).any(char::is_lowercase)
                && first_word.chars().skip(1).all(|c| !c.is_uppercase());
            if title_case && crate::context::common_words().contains(&bare.to_lowercase()) {
                next =
                    first_char.to_lowercase().collect::<String>() + &next[first_char.len_utf8()..];
            }
        }
        out.push(' ');
        out.push_str(&next);
    }
    out
}

pub fn speech_seconds(audio: &[f32], sr: u32) -> f64 {
    if sr == 0 {
        return 0.0;
    }
    let frame = (sr as usize * 20 / 1000).max(1);
    let mut rms: Vec<f32> = audio
        .chunks_exact(frame)
        .map(|chunk| (sum_squares(chunk) / frame as f32).sqrt())
        .collect();
    if rms.is_empty() || rms.iter().any(|x| !x.is_finite()) {
        return 0.0;
    }
    let peak = f64::from(rms.iter().copied().fold(0.0_f32, f32::max));
    if peak < 0.004 {
        return 0.0;
    }
    let mut sorted = rms.clone();
    sorted.sort_by(f32::total_cmp);
    let position = (sorted.len() - 1) as f64 * 0.1;
    let lo = position.floor() as usize;
    let hi = position.ceil() as usize;
    let noise = f64::from(sorted[lo])
        + (position - lo as f64) * (f64::from(sorted[hi]) - f64::from(sorted[lo]));
    let threshold = (noise * 3.0).min(peak * 0.2).max(peak * 0.06).max(0.003);
    let mut gap = 0;
    for i in 0..rms.len() {
        if f64::from(rms[i]) > threshold {
            rms[i] = 1.0;
            if gap > 0 && gap <= 250 / 20 && i > gap {
                rms[i - gap..i].fill(1.0);
            }
            gap = 0;
        } else {
            rms[i] = 0.0;
            gap += 1;
        }
    }
    rms.iter().map(|x| f64::from(*x)).sum::<f64>() * frame as f64 / f64::from(sr)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_rate_normalization_and_limits() {
        assert_eq!(resample(&[], 48_000).unwrap(), Vec::<f32>::new());
        assert_eq!(
            resample(&vec![0.25; 48_000], 48_000).unwrap(),
            vec![0.25; 16_000]
        );
        assert!(resample(&[f32::NAN], 16_000).is_err());
        assert!(resample(&[], 0).is_err());
    }
    #[test]
    fn two_frame_pause_beats_single_stop_consonant() {
        let mut audio = vec![0.2; 30 * 16_000];
        audio[18 * 16_000..18 * 16_000 + 1600].fill(0.0);
        audio[12 * 16_000..12 * 16_000 + 3200].fill(0.01);
        let chunks = split_long(&audio, 16_000).unwrap();
        assert_eq!(chunks[0].end, 12 * 16_000 + 1600);
        assert_eq!(chunks.last().unwrap().end, audio.len());
    }
    #[test]
    fn seams_keep_names_and_drop_artificial_sentence_breaks() {
        assert_eq!(
            join_chunks(&["Open the studio.".into(), "folder and check.".into()]),
            "Open the studio folder and check."
        );
        assert_eq!(
            join_chunks(&["We are trying to".into(), "Have a clean pipeline.".into()]),
            "We are trying to have a clean pipeline."
        );
        assert_eq!(
            join_chunks(&["Talk to".into(), "Claude about it.".into()]),
            "Talk to Claude about it."
        );
        assert_eq!(
            join_chunks(&["First sentence.".into(), "Second sentence.".into()]),
            "First sentence. Second sentence."
        );
    }
    #[test]
    fn speech_duration_ignores_long_gaps_and_bridges_short_ones() {
        let mut audio = vec![0.1; 16_000];
        audio.extend(vec![0.0001; 64_000]);
        audio.extend(vec![0.1; 16_000]);
        assert!((speech_seconds(&audio, 16_000) - 2.0).abs() < 0.05);
        let mut audio = vec![0.1; 16_000];
        audio.extend(vec![0.0001; 1600]);
        audio.extend(vec![0.1; 16_000]);
        assert!(speech_seconds(&audio, 16_000) > 2.0);
        assert_eq!(speech_seconds(&vec![0.0; 16_000], 16_000), 0.0);
    }
}
