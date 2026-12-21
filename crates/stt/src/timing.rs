//! The arithmetic of word timing: standardising and smoothing attention, the warping path through
//! it, grouping tokens into words, where the next window starts, and resampling to 16 kHz.

/// Each column scaled to zero mean and unit spread across the rows.
pub fn standardize(mut rows: Vec<Vec<f32>>) -> Vec<Vec<f32>> {
    let (count, width) = (rows.len(), rows.first().map_or(0, Vec::len));
    if count == 0 {
        return rows;
    }
    for column in 0..width {
        let mean = rows.iter().map(|r| r[column]).sum::<f32>() / count as f32;
        let spread =
            (rows.iter().map(|r| (r[column] - mean).powi(2)).sum::<f32>() / count as f32).sqrt();
        for row in &mut rows {
            row[column] = if spread > 0.0 {
                (row[column] - mean) / spread
            } else {
                0.0
            };
        }
    }
    rows
}

/// A running median of `width` (odd) along each row, reflecting at the ends.
pub fn median_filter(rows: &[Vec<f32>], width: usize) -> Vec<Vec<f32>> {
    let half = width / 2;
    rows.iter()
        .map(|row| {
            let n = row.len() as isize;
            let at = |i: isize| -> f32 {
                let mut i = i;
                if n > 1 {
                    if i < 0 {
                        i = -i;
                    }
                    if i >= n {
                        i = 2 * (n - 1) - i;
                    }
                }
                row[i.clamp(0, n - 1) as usize]
            };
            (0..n)
                .map(|centre| {
                    let mut window: Vec<f32> = (centre - half as isize..=centre + half as isize)
                        .map(at)
                        .collect();
                    window.sort_by(f32::total_cmp);
                    window[window.len() / 2]
                })
                .collect()
        })
        .collect()
}

/// The cheapest monotonic path from the first cell to the last through `cost` (rows × columns),
/// moving down, right or diagonally, as (row, column) pairs.
pub fn dtw(cost: &[Vec<f32>]) -> Vec<(usize, usize)> {
    let rows = cost.len();
    let columns = cost.first().map_or(0, Vec::len);
    if rows == 0 || columns == 0 {
        return Vec::new();
    }
    let mut total = vec![vec![f32::INFINITY; columns + 1]; rows + 1];
    let mut trace = vec![vec![0u8; columns + 1]; rows + 1];
    total[0][0] = 0.0;
    for j in 1..=columns {
        for i in 1..=rows {
            let (diagonal, up, left) = (total[i - 1][j - 1], total[i - 1][j], total[i][j - 1]);
            let (best, step) = if diagonal < up && diagonal < left {
                (diagonal, 0)
            } else if up < diagonal && up < left {
                (up, 1)
            } else {
                (left, 2)
            };
            total[i][j] = cost[i - 1][j - 1] + best;
            trace[i][j] = step;
        }
    }
    let (mut i, mut j) = (rows, columns);
    let mut path = Vec::new();
    while i > 0 && j > 0 {
        path.push((i - 1, j - 1));
        match trace[i][j] {
            0 => (i, j) = (i - 1, j - 1),
            1 => i -= 1,
            _ => j -= 1,
        }
    }
    // Off the edge of the table only one way remains.
    while i > 0 {
        i -= 1;
        path.push((i, 0));
    }
    path.reverse();
    path
}

/// The time each row is first reached along `path`, in seconds.
pub fn jump_times(path: &[(usize, usize)], rows: usize, per_second: f64) -> Vec<f64> {
    let mut starts = vec![f64::NAN; rows];
    for &(row, column) in path {
        if starts[row].is_nan() {
            starts[row] = column as f64 / per_second;
        }
    }
    let mut last = 0.0;
    for start in &mut starts {
        if start.is_nan() {
            *start = last;
        }
        last = *start;
    }
    starts
}

/// The text of each run of tokens that decodes to whole characters, with how many tokens it took.
pub fn pieces(tokens: &[u32], decode: impl Fn(&[u32]) -> String) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for end in 1..=tokens.len() {
        let text = decode(&tokens[start..end]);
        if !text.contains('\u{fffd}') || end == tokens.len() {
            out.push((text, end - start));
            start = end;
        }
    }
    out
}

/// Words from pieces: a new word at each leading space (or each piece, for languages written
/// without spaces), timed from the start of its first token to the start of the next word's.
/// `starts` has one time per token plus one for the end of text.
pub fn words(pieces: &[(String, usize)], starts: &[f64], spaced: bool) -> Vec<(String, f64, f64)> {
    let mut groups: Vec<(String, usize, usize)> = Vec::new();
    let mut token = 0;
    for (text, count) in pieces {
        let begins = !spaced || text.starts_with(' ') || groups.is_empty();
        if begins {
            groups.push((text.clone(), token, token + count));
        } else if let Some(last) = groups.last_mut() {
            last.0.push_str(text);
            last.2 += count;
        }
        token += count;
    }
    let at = |i: usize| starts.get(i).or(starts.last()).copied().unwrap_or(0.0);
    let mut timed: Vec<(String, f64, f64)> = groups
        .into_iter()
        .filter_map(|(text, first, end)| {
            let text = text.trim();
            (!text.is_empty()).then(|| (text.to_owned(), at(first), at(end)))
        })
        .collect();
    shorten_before_pauses(&mut timed);
    timed
}

/// A word ending a clause runs to the next word's start, pause included; cut it to twice the
/// median word length (at most 0.7 s median), as `OpenAI`'s word timestamps do.
fn shorten_before_pauses(words: &mut [(String, f64, f64)]) {
    let mut lengths: Vec<f64> = words
        .iter()
        .map(|w| w.2 - w.1)
        .filter(|d| *d > 0.0)
        .collect();
    if lengths.is_empty() {
        return;
    }
    lengths.sort_by(f64::total_cmp);
    let longest = 2.0 * lengths[lengths.len() / 2].min(0.7);
    for word in words {
        let pauses = word
            .0
            .ends_with(['.', ',', '!', '?', ';', ':', '。', '，', '！', '？']);
        if pauses && word.2 - word.1 > longest {
            word.2 = word.1 + longest;
        }
    }
}

/// Where sound first rises in `audio` (16 kHz), in seconds: the first 10 ms frame within 30 dB of
/// the loudest and well above the quietest. `None` when it is all one level, such as silence.
pub fn sound_begins(audio: &[f32]) -> Option<f64> {
    let levels: Vec<f32> = audio
        .chunks(160)
        .map(|frame| (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt())
        .collect();
    let mut sorted = levels.clone();
    sorted.sort_by(f32::total_cmp);
    let (quiet, loud) = (sorted.get(sorted.len() / 10)?, sorted.last()?);
    let threshold = (loud * 0.03).max(quiet * 3.0);
    if *loud <= threshold {
        return None;
    }
    levels
        .iter()
        .position(|level| *level > threshold)
        .map(|frame| frame as f64 / 100.0)
}

/// A window's first word is timed from the window's start, any silence before it included. Start
/// it just before the sound does, when that is later and still inside the word.
pub fn start_at_sound(words: &mut [(String, f64, f64)], sound: Option<f64>) {
    const LEAD: f64 = 0.05;
    if let (Some(first), Some(at)) = (words.first_mut(), sound) {
        let start = at - LEAD;
        if start > first.1 && start < first.2 {
            first.1 = start;
        }
    }
}

/// Where the next window starts, in mel frames. A window that does not reach the end of the audio
/// gives back its last word, which may have been cut off, unless that would not move forward.
pub fn next_seek(
    seek: usize,
    window: usize,
    content: usize,
    heard: &mut Vec<(String, f64, f64)>,
) -> usize {
    if seek + window >= content {
        return content;
    }
    if heard.len() >= 2
        && let Some(last) = heard.pop()
    {
        let resume = seek + (last.1 * 100.0).floor() as usize;
        if resume > seek {
            return resume;
        }
        heard.push(last);
    }
    seek + window
}

/// `samples` at `rate` Hz, resampled to 16 kHz through a Hann-windowed sinc low-pass.
pub fn resample(samples: &[f32], rate: u32) -> Vec<f32> {
    const TARGET: f64 = 16_000.0;
    if rate == 16_000 || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = TARGET / f64::from(rate);
    let cutoff = ratio.min(1.0) * 0.95;
    let reach = (16.0 / cutoff).ceil() as isize;
    let count = (samples.len() as f64 * ratio).floor() as usize;
    (0..count)
        .map(|n| {
            let t = n as f64 / ratio;
            let centre = t.floor() as isize;
            let mut sum = 0.0;
            for k in centre - reach + 1..=centre + reach {
                let Some(&x) = usize::try_from(k).ok().and_then(|k| samples.get(k)) else {
                    continue;
                };
                let d = t - k as f64;
                let window = f64::midpoint(1.0, (std::f64::consts::PI * d / reach as f64).cos());
                let arg = std::f64::consts::PI * cutoff * d;
                let sinc = if arg.abs() < 1e-9 {
                    1.0
                } else {
                    arg.sin() / arg
                };
                sum += f64::from(x) * cutoff * sinc * window;
            }
            sum as f32
        })
        .collect()
}
