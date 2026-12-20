use super::*;

const RATE: f32 = 48_000.0;
const FULL: Amounts = Amounts {
    noise: 1.0,
    breaths: 1.0,
};

/// A repeatable hiss.
struct Hiss(u64);

impl Hiss {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }
}

fn seconds(at: f32) -> usize {
    (at * RATE) as usize
}

fn level(frames: &[Frame], from: f32, to: f32) -> f32 {
    let part = &frames[seconds(from)..seconds(to)];
    db(part.iter().map(|f| f[0] * f[0]).sum::<f32>() / part.len() as f32)
}

/// Adds `sound(seconds since the start)` over a stretch with 5 ms edges.
fn add(to: &mut [Frame], from: f32, until: f32, mut sound: impl FnMut(f32) -> f32) {
    let stretch = to.iter_mut().enumerate().take(seconds(until));
    for (index, frame) in stretch.skip(seconds(from)) {
        let at = index as f32 / RATE;
        let edge = ((at - from).min(until - at) / 0.005).clamp(0.0, 1.0);
        let value = sound(at) * edge;
        *frame = frame.map(|v| v + value);
    }
}

/// A buzzing 130 Hz voice with falling harmonics.
fn vowel(at: f32) -> f32 {
    let each = (1..=24).map(|n| {
        let n = n as f32;
        (std::f32::consts::TAU * 130.0 * n * at).sin() / n
    });
    0.2 * each.sum::<f32>()
}

/// Words at 1–2 s and 3–4 s, a hissed S at 2.0–2.15 s joined to the first, and a breath alone
/// at 2.5–2.8 s.
fn speech() -> Vec<Frame> {
    let mut sound = vec![[0.0; 2]; seconds(5.0)];
    add(&mut sound, 1.0, 2.0, vowel);
    add(&mut sound, 3.0, 4.0, vowel);
    let (mut hiss, mut last) = (Hiss(7), [0.0; 2]);
    add(&mut sound, 1.995, 2.15, |_| {
        let now = hiss.next();
        let sharp = now - 2.0 * last[0] + last[1];
        last = [now, last[0]];
        0.03 * sharp
    });
    let (mut hiss, mut low) = (Hiss(11), [0.0; 2]);
    add(&mut sound, 2.5, 2.8, |_| {
        low[0] += 0.15 * (hiss.next() - low[0]);
        low[1] += 0.03 * (low[0] - low[1]);
        0.05 * (low[0] - low[1])
    });
    sound
}

fn with_room(mut sound: Vec<Frame>, peak: f32) -> Vec<Frame> {
    let mut hiss = Hiss(99);
    for frame in &mut sound {
        let noise = peak * hiss.next();
        *frame = frame.map(|v| v + noise);
    }
    sound
}

fn cleaned(frames: &[Frame], amounts: Amounts) -> (Restoration, Vec<Frame>) {
    let found = Restoration::analyze(frames, RATE);
    let all = frames.iter().enumerate();
    let out = all.map(|(i, f)| found.apply(i, *f, amounts)).collect();
    (found, out)
}

#[test]
fn room_noise_goes_down_and_speech_stays() {
    let noisy = with_room(speech(), 0.006);
    let (found, out) = cleaned(&noisy, FULL);
    let room = found.noise_db.unwrap();
    assert!((room - level(&noisy, 0.2, 0.8)).abs() < 1.5, "{room}");
    for (from, to) in [(0.2, 0.8), (4.2, 4.8)] {
        let taken = level(&noisy, from, to) - level(&out, from, to);
        println!("room down {taken:.1} dB");
        assert!(taken > 12.0, "{taken}");
    }
    for (what, from, to) in [
        ("voice", 1.1, 1.9),
        ("attack", 1.0, 1.02),
        ("attack", 3.0, 3.02),
        ("sibilant", 2.01, 2.14),
        ("ending", 3.97, 3.995),
    ] {
        let lost = level(&noisy, from, to) - level(&out, from, to);
        println!("{what} down {lost:.2} dB");
        assert!(lost.abs() < 1.0, "{what} lost {lost}");
    }
    // Nothing is louder than the recording was, beyond the edge of a window.
    let peak = |f: &[Frame]| f.iter().fold(0.0_f32, |m, v| m.max(v[0].abs()));
    assert!(peak(&out) <= peak(&noisy) * 1.02);
    let [whole, left] = found.speech(1.0);
    let matched = 10.0 * (left / whole).log10();
    assert!((-0.5..=0.0).contains(&matched), "{matched}");
}

#[test]
fn a_breath_goes_down_by_itself() {
    let noisy = with_room(speech(), 0.001);
    let only = Amounts {
        noise: 0.0,
        breaths: 1.0,
    };
    let (found, out) = cleaned(&noisy, only);
    assert_eq!(found.breaths, 1);
    let taken = level(&noisy, 2.55, 2.75) - level(&out, 2.55, 2.75);
    println!("breath down {taken:.1} dB");
    assert!(taken > 18.0, "{taken}");
    assert_eq!(
        out[..seconds(2.4)],
        noisy[..seconds(2.4)],
        "words and the S"
    );
    assert_eq!(out[seconds(2.9)..], noisy[seconds(2.9)..]);
    let half = Amounts {
        breaths: 0.5,
        ..only
    };
    let (_, some) = cleaned(&noisy, half);
    let part = level(&noisy, 2.55, 2.75) - level(&some, 2.55, 2.75);
    assert!((4.0..7.0).contains(&part), "{part}");
}

#[test]
fn zero_gives_back_the_recording_and_stereo_stays_apart() {
    let mut noisy = with_room(speech(), 0.006);
    let mut other = Hiss(5);
    for frame in &mut noisy {
        frame[1] = 0.5 * frame[1] + 0.004 * other.next();
    }
    let (found, same) = cleaned(&noisy, Amounts::default());
    assert_eq!(same, noisy);
    assert_eq!(found.channels, 2);
    let (_, out) = cleaned(&noisy, FULL);
    let right = |f: &[Frame]| f.iter().map(|f| [f[1], f[0]]).collect::<Vec<_>>();
    let taken = level(&right(&noisy), 0.2, 0.8) - level(&right(&out), 0.2, 0.8);
    assert!(taken > 12.0, "{taken}");
    let kept = level(&right(&noisy), 1.1, 1.9) - level(&right(&out), 1.1, 1.9);
    assert!(kept.abs() < 1.0, "{kept}");
}

#[test]
fn recordings_it_cannot_judge_play_as_they_are() {
    let only = |peak| with_room(vec![[0.0; 2]; seconds(2.0)], peak);
    let (found, out) = cleaned(&only(0.01), FULL);
    assert!(found.noise_db.is_some());
    let taken = level(&only(0.01), 0.2, 1.8) - level(&out, 0.2, 1.8);
    println!("noise alone down {taken:.1} dB");
    assert!(taken > 12.0, "{taken}");

    let held: Vec<Frame> = (0..seconds(2.0))
        .map(|i| [0.3 * (i as f32 * 0.05).sin(); 2])
        .collect();
    let mut broken = speech();
    broken[500][0] = f32::NAN;
    for (what, sound) in [
        ("nothing", Vec::new()),
        ("a moment", speech()[seconds(1.0)..seconds(1.3)].to_vec()),
        ("silence", vec![[0.0; 2]; seconds(2.0)]),
        ("a held note", held),
        ("a bad sample", broken),
    ] {
        let (found, out) = cleaned(&sound, FULL);
        assert_eq!((found.noise_db, found.breaths), (None, 0), "{what}");
        let same = out.iter().flatten().zip(sound.iter().flatten());
        assert!(
            same.clone().all(|(a, b)| a.to_bits() == b.to_bits()),
            "{what}"
        );
    }
    // A voice made by an engine has silence, not a room, around it.
    let (found, _) = cleaned(&speech(), FULL);
    assert_eq!(found.noise_db, None);
    assert_eq!(found.breaths, 1);
}
