//! Tells which episode a video is by when its subtitles appear.
//!
//! The pauses between the lines are different in every episode. The times in
//! the file are laid over those of a reference subtitle for each episode; for
//! the right one a large part of the lines falls together. No text is
//! compared, so it does not matter that Blu-ray subtitles are pictures, and
//! the reference may even be in another language.

use serde::Serialize;

/// Lines this close to each other count as the same (seconds).
const TOLERANCE: f64 = 0.3;
/// How far file and reference may be shifted against each other (seconds).
const MAX_SHIFT: f64 = 180.0;
/// Width of a step when the shift is looked for (seconds).
const STEP: f64 = 0.1;
/// Files with fewer lines, such as trailers, are not judged.
pub const MIN_LINES: usize = 40;
/// From this score on, and this much ahead of the next episode, a match is sure.
const SURE: f64 = 0.25;
const AHEAD: f64 = 2.0;

/// The speeds a picture is shown at: 25, 24 and 23.976 frames per second.
/// A disc and a reference for the same episode may differ in them.
fn speeds() -> [f64; 7] {
    let film = 24000.0 / 1001.0;
    [
        1.0,
        25.0 / film,
        film / 25.0,
        25.0 / 24.0,
        24.0 / 25.0,
        24.0 / film,
        film / 24.0,
    ]
}

/// How well two sets of times fit.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Fit {
    /// 0: no better than chance; 1: every line falls together.
    pub score: f64,
    /// Seconds the reference is behind the file.
    pub shift: f64,
    /// What the times of the reference are multiplied with.
    pub speed: f64,
}

/// Lays `reference` over `file` at every speed and shift and keeps the best.
/// Both are sorted.
pub fn fit(file: &[f64], reference: &[f64]) -> Fit {
    if file.len() < MIN_LINES || reference.len() < MIN_LINES {
        return Fit::default();
    }
    let steps = (2.0 * MAX_SHIFT / STEP) as usize + 1;
    let around = (TOLERANCE / STEP).round() as usize;
    let mut best = Fit::default();
    for speed in speeds() {
        let other: Vec<f64> = reference.iter().map(|t| t * speed).collect();
        // How often each shift brings two lines together.
        let mut counts = vec![0u32; steps];
        let mut from = 0;
        for time in file {
            while other.get(from).is_some_and(|o| *o < time - MAX_SHIFT) {
                from += 1;
            }
            for o in other[from..].iter().take_while(|o| **o <= time + MAX_SHIFT) {
                let step = ((time - o + MAX_SHIFT) / STEP).round() as usize;
                counts[step.min(steps - 1)] += 1;
            }
        }
        let peak = (0..steps)
            .max_by_key(|at| {
                let end = (at + around + 1).min(steps);
                let near: u32 = counts[at.saturating_sub(around)..end].iter().sum();
                (near, counts[*at])
            })
            .unwrap_or(0);
        let shift = peak as f64 * STEP - MAX_SHIFT;
        let score = score(file, &other, shift);
        if score > best.score {
            best = Fit {
                score,
                shift,
                speed,
            };
        }
    }
    best
}

/// The share of lines that fall together, less what chance alone brings.
fn score(file: &[f64], other: &[f64], shift: f64) -> f64 {
    let (mut a, mut b, mut together) = (0, 0, 0usize);
    while a < file.len() && b < other.len() {
        let apart = file[a] - (other[b] + shift);
        if apart.abs() <= TOLERANCE {
            together += 1;
            a += 1;
            b += 1;
        } else if apart < 0.0 {
            a += 1;
        } else {
            b += 1;
        }
    }
    let share = 2.0 * together as f64 / (file.len() + other.len()) as f64;
    let length = |times: &[f64]| times[times.len() - 1] - times[0];
    let span = length(file).max(length(other)).max(1.0);
    let fewer = file.len().min(other.len()) as f64;
    let more = file.len().max(other.len()) as f64;
    let by_chance = 2.0 * fewer * (1.0 - (-more / span * 2.0 * TOLERANCE).exp())
        / (file.len() + other.len()) as f64;
    ((share - by_chance) / (1.0 - by_chance)).max(0.0)
}

/// What is said about one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Sure,
    /// The best episode is not clearly ahead, or fits poorly.
    Unsure,
    /// Another file fits the same episode better or as well.
    Twice,
    /// No subtitles, or too few to judge by.
    NoTimes,
}

/// The episode a file fits best. `episode` is an index into the references.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Match {
    pub episode: Option<usize>,
    pub fit: Fit,
    /// The score of the episode that fits second best.
    pub next: f64,
    pub verdict: Verdict,
}

/// Compares every file with every reference. A file gives the times of each
/// of its subtitle tracks; the best one counts.
pub fn assign(files: &[Vec<Vec<f64>>], references: &[Vec<f64>]) -> Vec<Match> {
    let mut matches: Vec<Match> = files
        .iter()
        .map(|tracks| {
            if tracks.iter().all(|track| track.len() < MIN_LINES) {
                return Match {
                    episode: None,
                    fit: Fit::default(),
                    next: 0.0,
                    verdict: Verdict::NoTimes,
                };
            }
            let mut fits: Vec<(usize, Fit)> = references
                .iter()
                .enumerate()
                .map(|(index, reference)| {
                    let best = tracks
                        .iter()
                        .map(|track| fit(track, reference))
                        .max_by(|a, b| a.score.total_cmp(&b.score));
                    (index, best.unwrap_or_default())
                })
                .collect();
            fits.sort_by(|(_, a), (_, b)| b.score.total_cmp(&a.score));
            let (episode, best) = fits
                .first()
                .filter(|(_, best)| best.score > 0.0)
                .map_or((None, Fit::default()), |(index, best)| {
                    (Some(*index), *best)
                });
            let next = fits.get(1).map_or(0.0, |(_, fit)| fit.score);
            let sure = best.score >= SURE && best.score >= next * AHEAD;
            Match {
                episode,
                fit: best,
                next,
                verdict: if sure { Verdict::Sure } else { Verdict::Unsure },
            }
        })
        .collect();
    // Two files that are the same episode: a person has to say which to keep.
    let claims: Vec<usize> = matches
        .iter()
        .filter(|m| m.verdict == Verdict::Sure)
        .filter_map(|m| m.episode)
        .collect();
    for found in &mut matches {
        let claimed = |e| claims.iter().filter(|c| **c == e).count() > 1;
        if found.verdict == Verdict::Sure && found.episode.is_some_and(claimed) {
            found.verdict = Verdict::Twice;
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small and repeatable, which is all a test needs of chance.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 40) as f64 / (1u64 << 24) as f64
        }
    }

    /// An episode of 45 minutes with a line every one to eight seconds.
    fn episode(seed: u64) -> Vec<f64> {
        let mut dice = Dice(seed * 7919 + 13);
        let mut time = 60.0 * dice.roll();
        let mut lines = Vec::new();
        while time < 2700.0 {
            lines.push(time);
            time += 1.0 + 7.0 * dice.roll() * dice.roll() + dice.roll();
        }
        lines
    }

    /// The same episode as somebody else subtitled it: some lines joined or
    /// left out, others added, all a little early or late.
    fn retold(lines: &[f64], seed: u64, missing: f64, late: f64) -> Vec<f64> {
        let mut dice = Dice(seed + 99);
        let mut told: Vec<f64> = Vec::new();
        for line in lines {
            if dice.roll() >= missing {
                told.push(line + late * (dice.roll() - 0.5));
            }
            if dice.roll() < missing / 2.0 {
                told.push(line + 1.5 * dice.roll());
            }
        }
        told.sort_by(f64::total_cmp);
        told
    }

    #[test]
    fn the_right_episode_is_found_at_another_speed_and_shift() {
        let references: Vec<Vec<f64>> = (0..13).map(episode).collect();
        // The disc has them in another order.
        let order = [4, 0, 12, 7, 1, 9, 2, 11, 3, 8, 5, 10, 6];
        let slow = 25.0 * 1001.0 / 24000.0;
        let files: Vec<Vec<Vec<f64>>> = order
            .iter()
            .map(|e| {
                let disc: Vec<f64> = references[*e].iter().map(|t| t * slow + 11.3).collect();
                vec![retold(&disc, *e as u64, 0.3, 0.4)]
            })
            .collect();
        let found = assign(&files, &references);
        for (found, wanted) in found.iter().zip(order) {
            assert_eq!(found.episode, Some(wanted));
            assert_eq!(found.verdict, Verdict::Sure, "{found:?}");
            assert!((found.fit.speed - slow).abs() < 1e-9);
            assert!((found.fit.shift - 11.3).abs() < 0.4, "{found:?}");
        }
    }

    #[test]
    fn a_file_without_its_reference_is_not_called_sure() {
        let references: Vec<Vec<f64>> = (0..13).map(episode).collect();
        let files: Vec<Vec<Vec<f64>>> = (100..130).map(|e| vec![episode(e)]).collect();
        for found in assign(&files, &references) {
            assert_eq!(found.verdict, Verdict::Unsure, "{found:?}");
            assert!(found.fit.score < 0.15, "{found:?}");
        }
    }

    #[test]
    fn copies_and_files_without_subtitles_are_pointed_out() {
        let references: Vec<Vec<f64>> = (0..3).map(episode).collect();
        let files = vec![
            vec![references[1].clone()],
            vec![vec![1.0, 2.0], references[1].clone()],
            vec![references[2].clone()],
            vec![vec![5.0; 3]],
            vec![],
        ];
        let verdicts: Vec<Verdict> = assign(&files, &references)
            .iter()
            .map(|m| m.verdict)
            .collect();
        use Verdict::*;
        assert_eq!(verdicts, [Twice, Twice, Sure, NoTimes, NoTimes]);
    }
}
