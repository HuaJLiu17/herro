//! A small word diff for "View changes".

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    Same,
    Added,
    Removed,
}

/// Past this many differences the texts have little in common, and finding
/// the smallest diff would only cost time.
const MOST: usize = 1200;

/// Words, each with the space that follows it. Line breaks stay on their own.
fn words(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = 0;
    let mut spaced = false;
    for (index, character) in text.char_indices() {
        let space = character.is_whitespace();
        if (spaced && !space || character == '\n') && index > start {
            words.push(&text[start..index]);
            start = index;
        }
        spaced = space;
    }
    if start < text.len() {
        words.push(&text[start..]);
    }
    words
}

/// The path of Myers' greedy algorithm, as the furthest points per step.
fn trace(a: &[&str], b: &[&str]) -> Option<Vec<Vec<usize>>> {
    let most = (a.len() + b.len()).min(MOST);
    // `furthest[k + most + 1]` is how far diagonal `k` got in `a`.
    let mut furthest = vec![0; 2 * most + 3];
    let mut steps = Vec::new();
    for step in 0..=most {
        steps.push(furthest[most + 1 - step..=most + 1 + step].to_vec());
        for k in (0..=step).map(|index| most + 1 + 2 * index - step) {
            let down =
                k == most + 1 - step || (k != most + 1 + step && furthest[k - 1] < furthest[k + 1]);
            let mut x = if down {
                furthest[k + 1]
            } else {
                furthest[k - 1] + 1
            };
            let mut y = x + most + 1 - k;
            while x < a.len() && y < b.len() && a[x] == b[y] {
                x += 1;
                y += 1;
            }
            furthest[k] = x;
            if x >= a.len() && y >= b.len() {
                return Some(steps);
            }
        }
    }
    None
}

/// What changed from `before` to `after`, in reading order.
pub fn diff(before: &str, after: &str) -> Vec<(Change, String)> {
    let (a, b) = (words(before), words(after));
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (old, new) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut middle = Vec::new();
    if let Some(steps) = trace(old, new) {
        let (mut x, mut y) = (old.len(), new.len());
        for (step, reach) in steps.iter().enumerate().rev() {
            // `reach[k + step]` holds diagonal `k`, before this step ran.
            let k = x as isize - y as isize;
            let at = |k: isize| reach[(k + step as isize) as usize];
            let size = step as isize;
            let down = k == -size || (k != size && at(k - 1) < at(k + 1));
            let (from_x, from_y) = if step == 0 {
                (0, 0)
            } else {
                let from = if down { k + 1 } else { k - 1 };
                (at(from), (at(from) as isize - from) as usize)
            };
            while x > from_x && y > from_y {
                x -= 1;
                y -= 1;
                middle.push((Change::Same, old[x]));
            }
            if step > 0 {
                middle.push(if down {
                    (Change::Added, new[from_y])
                } else {
                    (Change::Removed, old[from_x])
                });
                (x, y) = (from_x, from_y);
            }
        }
        middle.reverse();
    } else {
        middle.extend(old.iter().map(|word| (Change::Removed, *word)));
        middle.extend(new.iter().map(|word| (Change::Added, *word)));
    }
    let same = |words: &[&'_ str]| -> Vec<(Change, String)> {
        words
            .iter()
            .map(|word| (Change::Same, (*word).to_owned()))
            .collect()
    };
    let all = same(&a[..head])
        .into_iter()
        .chain(
            middle
                .into_iter()
                .map(|(kind, word)| (kind, word.to_owned())),
        )
        .chain(same(&a[a.len() - tail..]));
    let mut parts: Vec<(Change, String)> = Vec::new();
    for (kind, word) in all {
        match parts.last_mut() {
            Some((last, text)) if *last == kind => text.push_str(&word),
            _ => parts.push((kind, word)),
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two texts must come back whole from the parts.
    fn check(before: &str, after: &str) -> Vec<(Change, String)> {
        let parts = diff(before, after);
        let side = |skip: Change| -> String {
            parts
                .iter()
                .filter(|(kind, _)| *kind != skip)
                .map(|(_, text)| text.as_str())
                .collect()
        };
        assert_eq!(side(Change::Added), before);
        assert_eq!(side(Change::Removed), after);
        parts
    }

    #[test]
    fn a_changed_word_is_the_only_difference() {
        use Change::*;
        assert_eq!(
            check("I love cloud code a lot", "I love Claude code a lot"),
            [
                (Same, "I love ".to_owned()),
                (Removed, "cloud ".into()),
                (Added, "Claude ".into()),
                (Same, "code a lot".into()),
            ]
        );
        assert_eq!(check("same text", "same text").len(), 1);
        assert!(check("", "").is_empty());
        assert_eq!(check("", "new"), [(Added, "new".to_owned())]);
        assert_eq!(check("old", ""), [(Removed, "old".to_owned())]);
    }

    #[test]
    fn mixed_edits_keep_both_texts_whole() {
        check("a b c a b b a", "c b a b a c");
        check("um, so the the plan\nis ready", "The plan\n\nis ready now");
        check("one\ntwo\nthree", "one\n2\nthree\nfour");
        // Small texts over a tiny alphabet reach every branch.
        for seed in 0..400u32 {
            let text = |salt: u32| -> String {
                (0..(seed + salt) % 9)
                    .map(|index| ["a ", "b ", "c\n"][((seed * salt + index * index) % 3) as usize])
                    .collect()
            };
            check(&text(7), &text(13));
        }
    }

    #[test]
    fn long_unrelated_texts_do_not_hold_up_the_window() {
        let before: String = (0..6000)
            .map(|n| if n % 7 == 0 { "x " } else { "a " })
            .collect();
        let after: String = (0..6000)
            .map(|n| if n % 5 == 0 { "y " } else { "b " })
            .collect();
        let started = std::time::Instant::now();
        check(&before, &after);
        // Generous for a debug build. A release build needs a few milliseconds.
        assert!(started.elapsed().as_millis() < 1000);
    }
}
