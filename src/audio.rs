//! Sound tools: `/krya` (cut, speed, pitch, reverse), `/spectro`, `/bpm`.
//!
//! ffmpeg does the decoding, filtering and drawing; tempo, key and the
//! high-frequency cutoff are worked out here from the decoded samples.

use std::process::Stdio;
use std::time::Duration;

use rustfft::{num_complex::Complex, FftPlanner};
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::arguments::AudioArguments;
use crate::exceptions::{ProcessingError, ProcessingErrorKind};

const TIMEOUT: Duration = Duration::from_secs(75);
/// Longest stretch of sound read or produced.
pub const MAX_SECS: f64 = 600.0;
/// Enough to hear the tempo and the key.
pub const ANALYSIS_SECS: f64 = 120.0;
/// Each job can keep a core busy.
static JOBS: Semaphore = Semaphore::const_new(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// Ogg/Opus, sent as a voice message.
    Voice,
    /// MP3, sent as a track.
    Music,
}

fn unexpected(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::new(ProcessingErrorKind::Unexpected, msg)
}

/// Run ffmpeg over `input` and return what it writes to stdout.
async fn ffmpeg(input: &[u8], args: &[&str]) -> Result<Vec<u8>, ProcessingError> {
    // Playlists would let a file pull in other files, so only real media.
    let media = infer::get(input).is_some_and(|t| {
        matches!(
            t.matcher_type(),
            infer::MatcherType::Audio | infer::MatcherType::Video
        )
    });
    if !media {
        return Err(ProcessingError::new(
            ProcessingErrorKind::WrongSourceType,
            " Это не похоже на звук.",
        ));
    }
    let _job = JOBS
        .acquire()
        .await
        .map_err(|e| unexpected(e.to_string()))?;
    let file = tempfile::NamedTempFile::new().map_err(|e| unexpected(e.to_string()))?;
    tokio::fs::write(file.path(), input)
        .await
        .map_err(|e| unexpected(e.to_string()))?;
    let run = Command::new("ffmpeg")
        .args(["-nostdin", "-hide_banner", "-loglevel", "error"])
        .args(["-protocol_whitelist", "file", "-i"])
        .arg(file.path())
        .args(args)
        .args(["-protocol_whitelist", "pipe", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(TIMEOUT, run)
        .await
        .map_err(|_| unexpected("Слишком долго."))?
        .map_err(|e| unexpected(format!("ffmpeg: {e}")))?;
    if !out.status.success() || out.stdout.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("matches no streams") || err.contains("does not contain any stream") {
            return Err(ProcessingError::new(
                ProcessingErrorKind::WrongSourceType,
                " Тут нет звука.",
            ));
        }
        log::warn!("ffmpeg audio: {}", err.trim());
        return Err(unexpected(""));
    }
    Ok(out.stdout)
}

/// The `s`/`e` cut, with at most `max` seconds left.
fn trim(args: &AudioArguments, max: f64) -> String {
    let start = args.start.unwrap_or(0.0);
    let end = args.end.unwrap_or(f64::MAX).min(start + max);
    format!("atrim=start={start}:end={end},asetpts=PTS-STARTPTS")
}

/// `atempo` only takes 0.5 and up, and skips samples above 2.
fn tempo(mut factor: f64) -> String {
    let mut steps = Vec::new();
    while factor < 0.5 {
        steps.push(0.5);
        factor /= 0.5;
    }
    while factor > 2.0 {
        steps.push(2.0);
        factor /= 2.0;
    }
    steps.push(factor);
    let steps: Vec<String> = steps.iter().map(|s| format!("atempo={s:.6}")).collect();
    steps.join(",")
}

/// Without `p`, speed drags pitch along like a tape. With it, pitch is
/// exactly what was asked for and speed stays separate.
fn change_filter(args: &AudioArguments) -> String {
    const RATE: f64 = 48000.0;
    let speed = args.speed.unwrap_or(1.0);
    let mut chain = vec![trim(args, MAX_SECS), format!("aresample={RATE}")];
    if args.reverse {
        chain.push("areverse".to_string());
    }
    let ratio = match args.pitch {
        Some(semitones) => 2f64.powf(semitones / 12.0),
        None => speed,
    };
    if ratio != 1.0 {
        chain.push(format!("asetrate={:.0},aresample={RATE}", RATE * ratio));
    }
    if speed != ratio {
        chain.push(tempo(speed / ratio));
    }
    // Twice each, or the edges are too soft to notice.
    if let Some((low, high)) = args.band {
        for _ in 0..2 {
            chain.extend(low.map(|hz| format!("highpass=f={hz}")));
            chain.extend(high.map(|hz| format!("lowpass=f={hz}")));
        }
    }
    chain.join(",")
}

/// `/krya`: apply the arguments and encode.
pub async fn change(
    input: &[u8],
    args: &AudioArguments,
    output: Output,
) -> Result<Vec<u8>, ProcessingError> {
    let filter = change_filter(args);
    let limit = MAX_SECS.to_string();
    let mut cmd = vec!["-map", "0:a:0", "-vn", "-af", &filter, "-t", &limit];
    cmd.extend(match output {
        Output::Voice => ["-ac", "1", "-c:a", "libopus", "-b:a", "48k", "-f", "ogg"],
        Output::Music => ["-ac", "2", "-c:a", "libmp3lame", "-q:a", "2", "-f", "mp3"],
    });
    ffmpeg(input, &cmd).await
}

/// Mono samples at `rate`.
pub async fn decode(
    input: &[u8],
    args: &AudioArguments,
    rate: u32,
    max_secs: f64,
) -> Result<Vec<f32>, ProcessingError> {
    let filter = trim(args, max_secs);
    let rate = rate.to_string();
    let cmd = [
        "-map", "0:a:0", "-vn", "-af", &filter, "-ac", "1", "-ar", &rate, "-f", "f32le",
    ];
    let raw = ffmpeg(input, &cmd).await?;
    let (samples, _) = raw.as_chunks::<4>();
    Ok(samples.iter().map(|b| f32::from_le_bytes(*b)).collect())
}

/// Magnitude spectra of overlapping Hann-windowed frames.
fn spectra(samples: &[f32], size: usize, hop: usize) -> Vec<Vec<f32>> {
    let fft = FftPlanner::new().plan_fft_forward(size);
    let window: Vec<f32> = (0..size)
        .map(|i| {
            let phase = std::f32::consts::TAU * i as f32 / size as f32;
            0.5 - 0.5 * phase.cos()
        })
        .collect();
    samples
        .windows(size)
        .step_by(hop)
        .map(|frame| {
            let mut buf: Vec<Complex<f32>> = frame
                .iter()
                .zip(&window)
                .map(|(s, w)| Complex::new(s * w, 0.0))
                .collect();
            fft.process(&mut buf);
            buf[..size / 2].iter().map(|c| c.norm()).collect()
        })
        .collect()
}

pub const ANALYSIS_RATE: u32 = 22050;

/// Beats per minute, or `None` when nothing repeats clearly.
pub fn bpm(samples: &[f32]) -> Option<f64> {
    const HOP: usize = 256;
    let fps = ANALYSIS_RATE as f64 / HOP as f64;
    let frames = spectra(samples, 1024, HOP);
    // How much louder each frame got, over all frequencies.
    let mut onset: Vec<f64> = frames
        .windows(2)
        .map(|w| {
            let grown = |(a, b): (&f32, &f32)| {
                let step = (1.0 + 100.0 * b).ln() - (1.0 + 100.0 * a).ln();
                f64::from(step.max(0.0))
            };
            w[0].iter().zip(&w[1]).map(grown).sum()
        })
        .collect();
    let longest = (fps * 60.0 / 50.0) as usize * 8;
    if onset.len() < longest / 2 {
        return None;
    }
    let mean = onset.iter().sum::<f64>() / onset.len() as f64;
    onset.iter_mut().for_each(|v| *v -= mean);
    let correlate = |lag: usize| -> f64 {
        if lag >= onset.len() {
            return 0.0;
        }
        let sum: f64 = onset.iter().zip(&onset[lag..]).map(|(a, b)| a * b).sum();
        sum / (onset.len() - lag) as f64
    };
    let energy = correlate(0);
    if energy <= f64::EPSILON {
        return None;
    }
    // Strongest pulse, leaning towards the tempos music usually has.
    let score = |lag: usize| {
        let bpm = 60.0 * fps / lag as f64;
        let usual = (-0.5 * ((bpm / 120.0).log2() / 0.8).powi(2)).exp();
        (correlate(lag) + 0.5 * correlate(2 * lag) + 0.25 * correlate(4 * lag)) * usual
    };
    let (low, high) = ((fps * 60.0 / 210.0) as usize, (fps * 60.0 / 55.0) as usize);
    let lag = (low..=high).max_by(|a, b| score(*a).total_cmp(&score(*b)))?;
    if correlate(lag) / energy < 0.08 {
        return None;
    }
    // Eight beats on, the same pulse gives an eight times finer answer.
    let mut exact = lag as f64;
    for beats in [2usize, 4, 8] {
        let centre = (exact * beats as f64).round() as usize;
        let near = (centre.saturating_sub(beats)..=centre + beats)
            .max_by(|a, b| correlate(*a).total_cmp(&correlate(*b)))?;
        if correlate(near) / energy < 0.05 {
            break;
        }
        exact = near as f64 / beats as f64;
    }
    Some(60.0 * fps / exact)
}

/// The same pulse counted twice as slowly or as fast, where people disagree
/// about which one is the beat.
pub fn other_bpm(bpm: f64) -> Option<f64> {
    if bpm >= 125.0 {
        Some(bpm / 2.0)
    } else if bpm < 80.0 {
        Some(bpm * 2.0)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    /// Semitones above C.
    pub tonic: usize,
    pub minor: bool,
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const NAMES: [(&str, &str); 12] = [
            ("до", "C"),
            ("до-диез", "C♯"),
            ("ре", "D"),
            ("ми-бемоль", "E♭"),
            ("ми", "E"),
            ("фа", "F"),
            ("фа-диез", "F♯"),
            ("соль", "G"),
            ("ля-бемоль", "A♭"),
            ("ля", "A"),
            ("си-бемоль", "B♭"),
            ("си", "B"),
        ];
        let (name, letter) = NAMES[self.tonic];
        match self.minor {
            true => write!(f, "{name} минор ({letter}m)"),
            false => write!(f, "{name} мажор ({letter})"),
        }
    }
}

/// Krumhansl's listener ratings of how well each note fits a key.
const MAJOR: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const MINOR: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];

/// The two likeliest keys, best first; `None` without steady notes to go by.
/// Neighbouring keys share most of their notes, so the first alone is often
/// a fifth off.
pub fn keys(samples: &[f32]) -> Option<[Key; 2]> {
    const SIZE: usize = 8192;
    let mut chroma = [0f64; 12];
    for frame in spectra(samples, SIZE, SIZE / 2) {
        let peak = frame.iter().cloned().fold(0f32, f32::max);
        if peak < 1e-3 {
            continue;
        }
        for bin in 1..frame.len() - 1 {
            let hz = bin as f64 * ANALYSIS_RATE as f64 / SIZE as f64;
            // Only peaks: noise and drums have energy but no notes.
            let is_peak = frame[bin] > frame[bin - 1] && frame[bin] >= frame[bin + 1];
            if !(100.0..2000.0).contains(&hz) || !is_peak || frame[bin] < peak * 0.05 {
                continue;
            }
            let note = 12.0 * (hz / 440.0).log2() + 69.0;
            chroma[note.round() as usize % 12] += f64::from(frame[bin] / peak);
        }
    }
    if chroma.iter().sum::<f64>() <= 0.0 {
        return None;
    }
    let fit = |profile: &[f64; 12], tonic: usize| {
        let mean = |v: &[f64; 12]| v.iter().sum::<f64>() / 12.0;
        let (mc, mp) = (mean(&chroma), mean(profile));
        let (mut top, mut cc, mut pp) = (0.0, 0.0, 0.0);
        for i in 0..12 {
            let c = chroma[(i + tonic) % 12] - mc;
            let p = profile[i] - mp;
            top += c * p;
            cc += c * c;
            pp += p * p;
        }
        top / (cc * pp).sqrt().max(f64::EPSILON)
    };
    let mut all: Vec<(f64, usize, bool)> = (0..12)
        .flat_map(|t| [(fit(&MAJOR, t), t, false), (fit(&MINOR, t), t, true)])
        .collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    let named = |i: usize| Key {
        tonic: all[i].1,
        minor: all[i].2,
    };
    (all[0].0 > 0.4).then(|| [named(0), named(1)])
}

pub const FULL_RATE: u32 = 48000;

/// Frequency in Hz above which the sound suddenly stops, as after a lossy
/// encoder. Takes samples at [`FULL_RATE`].
pub fn cutoff(samples: &[f32]) -> Option<f64> {
    const SIZE: usize = 4096;
    const BAND: f64 = 250.0;
    let mut frames = spectra(samples, SIZE, SIZE);
    // Silence has no highs either; it takes a few seconds of sound to tell.
    let loudness = |f: &[f32]| f.iter().map(|v| v * v).sum::<f32>();
    let loudest = frames.iter().map(|f| loudness(f)).fold(0f32, f32::max);
    frames.retain(|f| loudness(f) > loudest * 1e-4 && loudness(f) > 1e-3);
    if frames.len() * SIZE < FULL_RATE as usize * 3 {
        return None;
    }
    let hz_per_bin = FULL_RATE as f64 / SIZE as f64;
    let bands = (FULL_RATE as f64 / 2.0 / BAND) as usize;
    let mut power = vec![(0f64, 0usize); bands];
    for frame in &frames {
        for (bin, v) in frame.iter().enumerate() {
            let band = ((bin as f64 * hz_per_bin / BAND) as usize).min(bands - 1);
            power[band].0 += f64::from(v * v);
            power[band].1 += 1;
        }
    }
    let db: Vec<f64> = power
        .iter()
        .map(|(sum, n)| 10.0 * (sum / (*n).max(1) as f64 + 1e-12).log10())
        .collect();
    let loudest = db.iter().cloned().fold(f64::MIN, f64::max);
    // The drop has to be steep, and nothing may come back above it.
    (12..bands - 6)
        .find(|&i| {
            let below = db[i - 4..i].iter().sum::<f64>() / 4.0;
            let above = db[i + 2..].iter().cloned().fold(f64::MIN, f64::max);
            below > loudest - 75.0 && below - above > 25.0
        })
        .map(|i| i as f64 * BAND)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_follow_the_arguments() {
        let f = |line: &str| {
            let args = crate::arguments::parse_audio_arguments(line).unwrap();
            change_filter(&args)
        };
        assert!(f("/krya s5 e12").starts_with("atrim=start=5:end=12,"));
        assert!(f("/krya s5").starts_with("atrim=start=5:end=605,"));
        assert!(f("/krya x2").ends_with("asetrate=96000,aresample=48000"));
        assert!(f("/krya x2 p0").ends_with("aresample=48000,atempo=2.000000"));
        assert!(f("/krya r").ends_with("areverse"));
        let phone = f("/krya f300-3k");
        assert!(phone.ends_with("highpass=f=300,lowpass=f=3000,highpass=f=300,lowpass=f=3000"));
        assert!(f("/krya p12").ends_with("asetrate=96000,aresample=48000,atempo=0.500000"));
        assert_eq!(
            tempo(0.2),
            "atempo=0.500000,atempo=0.500000,atempo=0.800000"
        );
        assert_eq!(
            tempo(5.0),
            "atempo=2.000000,atempo=2.000000,atempo=1.250000"
        );
    }
}
