//! Sound tools against synthetic audio. Skipped when ffmpeg is not on PATH.

use std::f32::consts::TAU;

use mallard_bot::arguments::{parse_audio_arguments, AudioArguments};
use mallard_bot::audio::{self, Output};

fn has_ffmpeg() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok()
}

fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32000.0) as i16).to_le_bytes())
        .collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1, 0, 1, 0]);
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

fn tone(hz: f32, secs: f32, rate: u32) -> Vec<f32> {
    (0..(secs * rate as f32) as usize)
        .map(|i| 0.5 * (TAU * hz * i as f32 / rate as f32).sin())
        .collect()
}

/// Loudest frequency, from zero crossings: fine for a single tone.
fn pitch(samples: &[f32], rate: u32) -> f32 {
    let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
    let ups = middle.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0);
    ups.count() as f32 * rate as f32 / middle.len() as f32
}

fn args(line: &str) -> AudioArguments {
    parse_audio_arguments(&format!("/krya {line}")).unwrap()
}

#[test]
fn argument_syntax() {
    let a = args("s5 e12.5 x0.5 p-3 r");
    assert_eq!((a.start, a.end), (Some(5.0), Some(12.5)));
    assert_eq!((a.speed, a.pitch, a.reverse), (Some(0.5), Some(-3.0), true));
    assert_eq!(args("f200-4k").band, Some((Some(200.0), Some(4000.0))));
    assert_eq!(args("f-1.5к l").band, Some((None, Some(1500.0))));
    for bad in [
        "s5 s6",
        "f4000-200",
        "f-",
        "fa-b",
        "s5 e5",
        "x0",
        "x99",
        "p99",
        "s-5",
        "b1",
        "громче",
        "r r",
    ] {
        assert!(
            parse_audio_arguments(&format!("/krya {bad}")).is_err(),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn speed_pitch_and_cuts() {
    if !has_ffmpeg() {
        return;
    }
    let input = wav(&tone(440.0, 4.0, 48000), 48000);
    for (line, secs, hz) in [
        ("x2", 2.0, 880.0),
        ("x0.5", 8.0, 220.0),
        ("x2 p0", 2.0, 440.0),
        ("p12", 4.0, 880.0),
        ("p-12 x0.25", 16.0, 220.0),
        ("s1 e3", 2.0, 440.0),
    ] {
        for output in [Output::Voice, Output::Music] {
            let out = audio::change(&input, &args(line), output).await.unwrap();
            let got = audio::decode(&out, &AudioArguments::default(), 48000, audio::MAX_SECS)
                .await
                .unwrap();
            let len = got.len() as f32 / 48000.0;
            assert!((len - secs).abs() < 0.15, "{line}: {len} s");
            let heard = pitch(&got, 48000);
            assert!((heard / hz - 1.0).abs() < 0.02, "{line}: {heard} Hz");
        }
    }
}

#[tokio::test]
async fn reverse_swaps_the_ends() {
    if !has_ffmpeg() {
        return;
    }
    let mut sound = tone(300.0, 1.0, 48000);
    sound.extend(tone(1200.0, 1.0, 48000));
    let input = wav(&sound, 48000);
    let out = audio::change(&input, &args("r"), Output::Voice)
        .await
        .unwrap();
    let got = audio::decode(&out, &AudioArguments::default(), 48000, audio::MAX_SECS)
        .await
        .unwrap();
    let half = got.len() / 2;
    assert!(pitch(&got[..half], 48000) > 1100.0);
    assert!(pitch(&got[half..], 48000) < 350.0);
}

#[tokio::test]
async fn spectrogram_is_a_picture_and_text_is_refused() {
    if !has_ffmpeg() {
        return;
    }
    let input = wav(&tone(440.0, 2.0, 48000), 48000);
    let samples = audio::decode(&input, &args("s0.5 e1.5"), 48000, audio::MAX_SECS)
        .await
        .unwrap();
    assert!((samples.len() as i64 - 48000).abs() < 500);
    let png = mallard_bot::spectro::draw(&samples, 48000, Default::default()).unwrap();
    assert!(image::load_from_memory(&png).unwrap().width() > 1500);
    let playlist = b"#EXTM3U\n#EXTINF:1,\nfile:///etc/passwd\n";
    assert!(audio::decode(playlist, &args(""), 48000, 1.0)
        .await
        .is_err());
}

fn noise(n: usize, seed: &mut u32) -> Vec<f32> {
    (0..n)
        .map(|_| {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (*seed >> 8) as f32 / (1 << 23) as f32 - 1.0
        })
        .collect()
}

#[test]
fn tempo_of_drum_loops() {
    let rate = audio::ANALYSIS_RATE;
    let mut wrong = Vec::new();
    for want in [66.0, 72.0, 90.0, 100.0, 120.0, 128.0, 140.0, 174.0] {
        for snare in [false, true] {
            let mut seed = 7;
            let mut track: Vec<f32> = noise(rate as usize * 30, &mut seed);
            track.iter_mut().for_each(|s| *s *= 0.01);
            let beat = 60.0 / want * rate as f64;
            for i in 0..(track.len() as f64 / beat * 2.0) as usize {
                // Kick on the beat, quiet hat between, maybe a snare on 2 and 4.
                let (loud, len, bright) = match i % 4 {
                    0 => (0.8, 1800, false),
                    2 if snare => (0.4, 1400, true),
                    2 => (0.8, 1800, false),
                    _ => (0.12, 500, true),
                };
                let at = (i as f64 * beat / 2.0) as usize;
                let mut last = 0.0;
                for (j, n) in noise(len, &mut seed).into_iter().enumerate() {
                    // Kicks keep the lows, hats and snares the highs.
                    last += 0.1 * (n - last);
                    let hit = if bright { n - last } else { 3.0 * last };
                    if let Some(s) = track.get_mut(at + j) {
                        *s += hit * loud * (1.0 - j as f32 / len as f32);
                    }
                }
            }
            let got = audio::bpm(&track);
            let near = |g: f64| (g / want - 1.0).abs() < 0.01;
            // Below 80 the hats may win, but then both tempos are named.
            let named = |g: f64| near(g) || (want < 80.0 && audio::other_bpm(g).is_some_and(near));
            if !got.is_some_and(named) {
                wrong.push((want, snare, got));
            }
        }
    }
    assert!(wrong.is_empty(), "wanted, got: {wrong:?}");
    let mut seed = 3;
    assert_eq!(audio::bpm(&noise(rate as usize * 20, &mut seed)), None);
    assert_eq!(audio::bpm(&vec![0.0; rate as usize * 20]), None);
}

#[test]
fn key_of_simple_progressions() {
    let rate = audio::ANALYSIS_RATE;
    let chord = |root: i32, minor: bool| {
        let third = if minor { 3 } else { 4 };
        let mut out = vec![0f32; rate as usize];
        for note in [root, root + third, root + 7, root + 12] {
            let hz = 440.0 * 2f32.powf((note - 69) as f32 / 12.0);
            for (overtone, level) in [(1.0, 0.2), (2.0, 0.08), (3.0, 0.04)] {
                let sound = tone(hz * overtone, 1.0, rate);
                out.iter_mut().zip(sound).for_each(|(o, s)| *o += s * level);
            }
        }
        out
    };
    for shift in 0..12 {
        let r = 57 + shift;
        let major = [(r, false), (r + 5, false), (r + 7, false), (r, false)];
        let minor = [(r, true), (r + 5, true), (r + 7, false), (r, true)];
        for (chords, is_minor) in [(major, false), (minor, true)] {
            let track: Vec<f32> = chords.iter().flat_map(|(n, m)| chord(*n, *m)).collect();
            let [got, _] = audio::keys(&track).unwrap();
            assert_eq!((got.tonic, got.minor), (r as usize % 12, is_minor), "{got}");
        }
    }
    assert_eq!(audio::keys(&vec![0.0; rate as usize * 5]), None);
}

#[tokio::test]
async fn cutoff_shows_what_an_encoder_removed() {
    if !has_ffmpeg() {
        return;
    }
    let mut seed = 11;
    let full: Vec<f32> = noise(48000 * 4, &mut seed)
        .iter()
        .map(|s| s * 0.3)
        .collect();
    assert_eq!(audio::cutoff(&full), None);
    assert_eq!(audio::cutoff(&vec![0.0; 48000 * 5]), None);
    // Brick-wall low-pass by windowed sinc at 16 kHz.
    let fc = 16000.0 / 48000.0;
    let taps: Vec<f32> = (-128i32..=128)
        .map(|i| {
            let x = i as f32;
            let sinc = if i == 0 {
                2.0 * fc
            } else {
                (TAU * fc * x).sin() / (TAU / 2.0 * x)
            };
            sinc * (0.54 + 0.46 * (TAU * x / 257.0).cos())
        })
        .collect();
    let cut: Vec<f32> = full
        .windows(taps.len())
        .map(|w| w.iter().zip(&taps).map(|(a, b)| a * b).sum())
        .collect();
    let got = audio::cutoff(&cut).unwrap();
    assert!((15500.0..=16750.0).contains(&got), "{got}");
    // One second of it is not enough to be sure.
    assert_eq!(audio::cutoff(&cut[..48000]), None);
}
