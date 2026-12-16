use super::*;
use std::f64::consts::TAU;

fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut bytes = id.to_vec();
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    if body.len() % 2 == 1 {
        bytes.push(0);
    }
    bytes
}

fn format(encoding: u16, channels: u16, bits: u16) -> Vec<u8> {
    let block = channels * bits / 8;
    let mut body = Vec::new();
    body.extend(encoding.to_le_bytes());
    body.extend(channels.to_le_bytes());
    body.extend(48_000_u32.to_le_bytes());
    body.extend((48_000 * u32::from(block)).to_le_bytes());
    body.extend(block.to_le_bytes());
    body.extend(bits.to_le_bytes());
    body
}

fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = chunks.concat();
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((body.len() as u32 + 4).to_le_bytes());
    bytes.extend(b"WAVE");
    bytes.extend(body);
    bytes
}

fn file(encoding: u16, channels: u16, bits: u16, data: &[u8]) -> Vec<u8> {
    riff(&[
        chunk(b"LIST", b"odd"),
        chunk(b"fmt ", &format(encoding, channels, bits)),
        chunk(b"data", data),
    ])
}

fn sine(length: usize, harmonic: f64) -> Vec<f64> {
    (0..length)
        .map(|n| 0.9 * (TAU * harmonic * n as f64 / length as f64).sin())
        .collect()
}

fn pcm(samples: &[f64], bits: u32) -> Vec<u8> {
    let full = f64::from(1_u32 << (bits - 1));
    let width = (bits / 8) as usize;
    samples
        .iter()
        .flat_map(|&x| {
            let value = ((x * full).round() as i64).clamp(-full as i64, full as i64 - 1) as i32;
            value.to_le_bytes()[..width].to_vec()
        })
        .collect()
}

fn assert_close(actual: &[f32], expected: &[f64], tolerance: f64) {
    assert_eq!(actual.len(), expected.len());
    for (n, (&a, &e)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (f64::from(a) - e).abs() <= tolerance,
            "sample {n}: {a} vs {e}"
        );
    }
}

#[test]
fn pcm_samples_read_at_their_word_lengths() {
    let signal = sine(FRAME_SIZE, 3.0);
    for (bits, tolerance) in [(16, 0.5 / 32_768.0), (24, 0.5 / 8_388_608.0), (32, 1e-7)] {
        let samples = read_samples(&file(PCM, 1, bits as u16, &pcm(&signal, bits))).unwrap();
        assert_close(&samples, &signal, tolerance + 1e-9);
    }
    let unsigned: Vec<u8> = signal
        .iter()
        .map(|&x| ((x * 128.0).round() + 128.0) as u8)
        .collect();
    let samples = read_samples(&file(PCM, 1, 8, &unsigned)).unwrap();
    assert_close(&samples, &signal, 0.5 / 128.0 + 1e-9);
}

#[test]
fn float_samples_read_exactly_and_channels_average() {
    let signal = sine(FRAME_SIZE, 5.0);
    let single: Vec<u8> = signal
        .iter()
        .flat_map(|&x| (x as f32).to_le_bytes())
        .collect();
    let samples = read_samples(&file(FLOAT, 1, 32, &single)).unwrap();
    assert_close(&samples, &signal, 1e-7);
    let double: Vec<u8> = signal.iter().flat_map(|&x| x.to_le_bytes()).collect();
    assert_close(
        &read_samples(&file(FLOAT, 1, 64, &double)).unwrap(),
        &signal,
        1e-7,
    );
    let stereo: Vec<u8> = signal
        .iter()
        .flat_map(|&x| [(x as f32).to_le_bytes(), 0.5_f32.to_le_bytes()].concat())
        .collect();
    let mixed: Vec<f64> = signal.iter().map(|&x| (x + 0.5) / 2.0).collect();
    assert_close(
        &read_samples(&file(FLOAT, 2, 32, &stereo)).unwrap(),
        &mixed,
        1e-7,
    );
}

#[test]
fn extensible_headers_use_their_subformat() {
    let signal = sine(64, 1.0);
    let mut header = format(EXTENSIBLE, 1, 24);
    header.extend(22_u16.to_le_bytes());
    header.extend(24_u16.to_le_bytes());
    header.extend(4_u32.to_le_bytes());
    header.extend(PCM.to_le_bytes());
    header.extend([0; 14]);
    let bytes = riff(&[chunk(b"fmt ", &header), chunk(b"data", &pcm(&signal, 24))]);
    assert_close(&read_samples(&bytes).unwrap(), &signal, 1e-6);
}

#[test]
fn malformed_files_are_rejected() {
    let data = pcm(&sine(64, 1.0), 16);
    let good = file(PCM, 1, 16, &data);
    let mut not_wave = good.clone();
    not_wave[8..12].copy_from_slice(b"AVI ");
    let mut truncated = good.clone();
    truncated.truncate(good.len() - 10);
    let nan: Vec<u8> = [0.0_f32, f32::NAN]
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect();
    let cases = [
        (b"RIFX".to_vec(), WavError::NotRiff),
        (good[..8].to_vec(), WavError::NotRiff),
        (not_wave, WavError::NotWave),
        (riff(&[chunk(b"data", &data)]), WavError::MissingFormat),
        (
            riff(&[chunk(b"fmt ", &format(PCM, 1, 16))]),
            WavError::MissingData,
        ),
        (truncated, WavError::Truncated),
        (
            riff(&[chunk(b"fmt ", &[1, 0, 1, 0]), chunk(b"data", &data)]),
            WavError::Truncated,
        ),
        (file(2, 1, 16, &data), WavError::UnsupportedEncoding),
        (file(PCM, 1, 12, &data), WavError::UnsupportedEncoding),
        (file(FLOAT, 1, 16, &data), WavError::UnsupportedEncoding),
        (file(PCM, 0, 16, &data), WavError::UnsupportedEncoding),
        (file(FLOAT, 1, 32, &nan), WavError::NonFinite),
        (file(PCM, 1, 16, &[]), WavError::Empty),
    ];
    for (bytes, error) in cases {
        assert_eq!(read_samples(&bytes), Err(error));
    }
}

#[test]
fn cycle_length_is_inferred_or_given() {
    let frames: Vec<f32> = (0..3)
        .flat_map(|frame| sine(FRAME_SIZE, f64::from(frame + 1)))
        .map(|x| x as f32)
        .collect();
    let cycles = cycles_from_samples(&frames, None).unwrap();
    assert_eq!(cycles.len(), 3);
    assert_eq!(cycles[2], frames[2 * FRAME_SIZE..]);
    let short: Vec<f32> = sine(1024, 3.0).iter().map(|&x| x as f32).collect();
    let resized = cycles_from_samples(&short, None).unwrap();
    assert_close(&resized[0], &sine(FRAME_SIZE, 3.0), 1e-6);
    let odd: Vec<f32> = [sine(600, 2.0), sine(600, 7.0)]
        .concat()
        .iter()
        .map(|&x| x as f32)
        .collect();
    let given = cycles_from_samples(&odd, Some(600)).unwrap();
    assert_close(&given[0], &sine(FRAME_SIZE, 2.0), 1e-5);
    assert_close(&given[1], &sine(FRAME_SIZE, 7.0), 1e-5);
    let long: Vec<f32> = sine(4096, 1500.0).iter().map(|&x| x as f32).collect();
    let folded = cycles_from_samples(&long, Some(4096)).unwrap();
    assert_eq!(cycles_from_samples(&long, None).unwrap().len(), 2);
    let peak = folded[0].iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    assert!(peak < 1e-6, "{peak}");
    assert_eq!(
        cycles_from_samples(&[0.0; 1000], None),
        Err(WavError::CycleLength)
    );
    assert_eq!(
        cycles_from_samples(&[0.0; 1000], Some(4)),
        Err(WavError::CycleLength)
    );
    assert_eq!(
        cycles_from_samples(&[0.0; 100], Some(600)),
        Err(WavError::CycleLength)
    );
    let many = vec![0.0; FRAME_SIZE * (MAX_FRAMES + 1)];
    assert_eq!(
        cycles_from_samples(&many, None),
        Err(WavError::TooManyFrames)
    );
}

#[test]
fn a_wav_file_becomes_a_playable_table() {
    let signal: Vec<f64> = [sine(FRAME_SIZE, 1.0), sine(FRAME_SIZE, 2.0)].concat();
    let table = read_table(&file(PCM, 1, 16, &pcm(&signal, 16)), None).unwrap();
    assert_eq!((table.size(), table.frames()), (FRAME_SIZE, 2));
    assert_eq!(read_table(b"junk", None).err(), Some(WavError::NotRiff));
}
