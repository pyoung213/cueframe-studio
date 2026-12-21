use super::timing::{
    jump_times, next_seek, pieces, sound_begins, standardize, start_at_sound, words,
};
use super::*;

#[test]
fn the_warping_path_follows_the_cheapest_diagonal() {
    // Two tokens over six frames: the first is heard in frames 0-2, the second in 3-5.
    let cost: Vec<Vec<f32>> = (0..2)
        .map(|row| {
            (0..6)
                .map(|frame| if frame / 3 == row { -1.0 } else { 1.0 })
                .collect()
        })
        .collect();
    let path = dtw(&cost);
    assert_eq!(path.first(), Some(&(0, 0)));
    assert_eq!(path.last(), Some(&(1, 5)));
    assert!(
        path.windows(2)
            .all(|w| w[1].0 >= w[0].0 && w[1].1 >= w[0].1)
    );
    assert_eq!(jump_times(&path, 2, 50.0), vec![0.0, 3.0 / 50.0]);
}

#[test]
fn smoothing_removes_a_lone_spike_and_standardizing_centres_columns() {
    let rows = vec![vec![0.0, 0.0, 9.0, 0.0, 0.0, 1.0, 1.0]];
    assert_eq!(
        median_filter(&rows, 3)[0],
        vec![0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0]
    );
    let short = median_filter(&[vec![2.0]], 7);
    assert_eq!(short, vec![vec![2.0]]);
    let even = standardize(vec![vec![1.0, 5.0], vec![3.0, 5.0]]);
    assert_eq!(even, vec![vec![-1.0, 0.0], vec![1.0, 0.0]]);
}

#[test]
fn tokens_group_into_words_at_spaces_with_punctuation_kept() {
    let starts = [0.0, 0.3, 0.4, 0.9, 1.2, 1.5];
    let spoken = vec![
        (" Hello".to_owned(), 1),
        (",".to_owned(), 1),
        (" wor".to_owned(), 1),
        ("ld".to_owned(), 1),
        (".".to_owned(), 1),
    ];
    assert_eq!(
        words(&spoken, &starts, true),
        vec![
            ("Hello,".to_owned(), 0.0, 0.4),
            ("world.".to_owned(), 0.4, 1.5)
        ]
    );
    // A word before a pause stops at twice the median word length, not at the next word.
    let paused: Vec<(String, usize)> = [" one", " two", " three.", " four"]
        .iter()
        .map(|w| ((*w).to_owned(), 1))
        .collect();
    let heard = words(&paused, &[0.0, 0.2, 0.4, 2.0, 2.2], true);
    assert_eq!((heard[2].0.as_str(), heard[2].1), ("three.", 0.4));
    assert!((heard[2].2 - 0.8).abs() < 1e-9, "{heard:?}");
    // Without spaces each piece is its own word.
    let unspaced = vec![("你".to_owned(), 1), ("好".to_owned(), 2)];
    assert_eq!(
        words(&unspaced, &[0.0, 0.5, 0.6, 1.0], false),
        vec![("你".to_owned(), 0.0, 0.5), ("好".to_owned(), 0.5, 1.0)]
    );
    // Tokens that are only part of a character wait for the rest of it.
    let decode = |ids: &[u32]| match ids {
        [1] => "\u{fffd}".to_owned(),
        [1, 2] => "é".to_owned(),
        _ => " x".to_owned(),
    };
    assert_eq!(
        pieces(&[1, 2, 3], decode),
        vec![("é".to_owned(), 2), (" x".to_owned(), 1)]
    );
}

#[test]
fn a_window_that_stops_short_gives_back_its_last_word() {
    let word = |text: &str, start| (text.to_owned(), start, start + 0.4);
    let mut heard = vec![word("one", 1.0), word("two", 29.5)];
    assert_eq!(next_seek(0, 3000, 9000, &mut heard), 2950);
    assert_eq!(heard.len(), 1);
    // The last window ends at the end of the audio.
    let mut last = vec![word("three", 1.0), word("four", 2.0)];
    assert_eq!(next_seek(6000, 1200, 7200, &mut last), 7200);
    assert_eq!(last.len(), 2);
    // A word at the very start cannot be given back without stalling.
    let mut stuck = vec![word("a", 0.0), word("b", 0.0)];
    assert_eq!(next_seek(0, 3000, 9000, &mut stuck), 3000);
    assert_eq!(stuck.len(), 2);
}

#[test]
fn resampling_keeps_speech_frequencies_and_drops_what_16_khz_cannot_hold() {
    let tone = |hz: f64| -> Vec<f32> {
        (0..48_000)
            .map(|n| (std::f64::consts::TAU * hz * f64::from(n) / 48_000.0).sin() as f32)
            .collect()
    };
    let rms = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
    let kept = resample(&tone(1000.0), 48_000);
    assert_eq!(kept.len(), 16_000);
    assert!(
        (rms(&kept[200..15_800]) - 0.707).abs() < 0.02,
        "{}",
        rms(&kept)
    );
    let dropped = resample(&tone(12_000.0), 48_000);
    assert!(rms(&dropped[200..15_800]) < 0.01);
}

#[test]
fn repeated_text_compresses_far_more_than_speech() {
    assert!(compression_ratio(&"sats ".repeat(60)) > m::COMPRESSION_RATIO_THRESHOLD);
    assert!(
        compression_ratio("Open the project panel, then choose Make dub and type a language.")
            < m::COMPRESSION_RATIO_THRESHOLD
    );
}

#[test]
fn a_missing_model_is_an_error_naming_its_files() {
    let dir = std::env::temp_dir().join("cueframe-stt-missing");
    let Err(Error::Missing(files)) = Model::load(&dir) else {
        panic!("loaded a model from nothing");
    };
    assert_eq!(files, FILES.map(str::to_owned).to_vec());
    assert!(Error::Missing(files).to_string().contains("not installed"));
}

#[test]
fn text_runs_together_in_languages_written_without_spaces() {
    let heard = |language: Option<&str>, words: &[&str]| Transcript {
        language: language.map(str::to_owned),
        words: words
            .iter()
            .map(|text| Word {
                text: (*text).to_owned(),
                start_us: 0,
                end_us: 0,
            })
            .collect(),
    };
    assert_eq!(
        heard(Some("ja"), &["この", "バー", "です。"]).text(),
        "このバーです。"
    );
    assert_eq!(heard(Some("en"), &["Look", "north."]).text(), "Look north.");
    assert_eq!(heard(None, &["Look", "north."]).text(), "Look north.");
}

#[test]
fn a_first_word_after_silence_starts_with_its_sound() {
    // 1.5 s of faint hiss, then a tone: the sound begins at 1.5 s.
    let mut seed = 7u32;
    let mut audio: Vec<f32> = (0..24_000)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f32 / 65_536.0 * 0.002 - 0.001
        })
        .collect();
    audio.extend((0..8_000).map(|i| (i as f32 * 0.1).sin() * 0.5));
    assert_eq!(sound_begins(&audio), Some(1.5));
    assert_eq!(sound_begins(&vec![0.0; 16_000]), None);

    let mut heard = vec![("The".to_owned(), 0.0, 1.58), ("sky".to_owned(), 1.58, 1.9)];
    start_at_sound(&mut heard, Some(1.5));
    assert!((heard[0].1 - 1.45).abs() < 1e-9 && (heard[0].2 - 1.58).abs() < 1e-9);
    // Sound that begins past the word, or before its guessed start, changes nothing.
    for at in [1.7, 0.0] {
        let mut heard = vec![("The".to_owned(), 0.2, 1.58)];
        start_at_sound(&mut heard, Some(at));
        assert_eq!(heard[0].1, 0.2);
    }
}
