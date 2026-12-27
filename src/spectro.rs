//! Spectrogram pictures.
//!
//! Frequencies run on a logarithmic scale by default, the way pitch is
//! heard; brightness is relative to the loudest spot, so a whisper is as
//! readable as a shout.

use std::sync::LazyLock;

use ab_glyph::{FontRef, PxScale};
use image::{ImageEncoder, Rgb, RgbImage};
use imageproc::drawing::{draw_text_mut, text_size};
use rustfft::{num_complex::Complex, FftPlanner};

static FONT: LazyLock<FontRef<'static>> = LazyLock::new(|| {
    FontRef::try_from_slice(include_bytes!("../assets/NotoSans-Bold.ttf")).expect("bundled font")
});

const PLOT_W: u32 = 1500;
const PLOT_H: u32 = 800;
const LEFT: u32 = 110;
const RIGHT: u32 = 24;
const TOP: u32 = 18;
const BOTTOM: u32 = 52;
/// Brightness covers this many decibels below the loudest spot.
const RANGE_DB: f32 = 75.0;
const BACK: Rgb<u8> = Rgb([13, 11, 20]);
const TEXT: Rgb<u8> = Rgb([214, 210, 222]);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct View {
    pub low: Option<f64>,
    pub high: Option<f64>,
    pub linear: bool,
    /// Time of the first sample, for the labels.
    pub start: f64,
}

/// Magma, from nine of its colours.
fn colour(level: f32) -> [f32; 3] {
    const STOPS: [[f32; 3]; 9] = [
        [0.0, 0.0, 4.0],
        [28.0, 16.0, 68.0],
        [79.0, 18.0, 123.0],
        [129.0, 37.0, 129.0],
        [181.0, 54.0, 122.0],
        [229.0, 80.0, 100.0],
        [251.0, 135.0, 97.0],
        [254.0, 194.0, 135.0],
        [252.0, 253.0, 191.0],
    ];
    let at = level.clamp(0.0, 1.0) * 8.0;
    let i = (at as usize).min(7);
    let (a, b) = (STOPS[i], STOPS[i + 1]);
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * (at - i as f32))
}

/// Power per column and FFT bin, and the width of a bin in Hz.
fn columns(samples: &[f32], rate: u32) -> (Vec<Vec<f32>>, f64) {
    let secs = samples.len() as f64 / rate as f64;
    // Short clips need to show when, long ones what.
    let window = match secs {
        s if s < 4.0 => 1024,
        s if s < 15.0 => 2048,
        s if s < 60.0 => 4096,
        _ => 8192,
    };
    let size = window * 4;
    let fft = FftPlanner::new().plan_fft_forward(size);
    let shape: Vec<f32> = (0..window)
        .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / window as f32).cos())
        .collect();
    let width = PLOT_W as usize;
    let per_column = samples.len() as f64 / width as f64;
    let frames = (per_column / (window as f64 / 2.0)).ceil().max(1.0) as usize;
    let mut buf = vec![Complex::default(); size];
    let all = (0..width)
        .map(|x| {
            let mut power = vec![0f32; size / 2];
            for f in 0..frames {
                let centre = (x as f64 + (f as f64 + 0.5) / frames as f64) * per_column;
                let from = centre as isize - window as isize / 2;
                buf.fill(Complex::default());
                for (i, w) in shape.iter().enumerate() {
                    let at = from + i as isize;
                    if let Some(s) = usize::try_from(at).ok().and_then(|at| samples.get(at)) {
                        buf[i].re = s * w;
                    }
                }
                fft.process(&mut buf);
                for (p, c) in power.iter_mut().zip(&buf) {
                    *p += c.norm_sqr() / frames as f32;
                }
            }
            power
        })
        .collect();
    (all, rate as f64 / size as f64)
}

/// Highest frequency worth showing: a bit above the last one that is heard.
fn top_of(columns: &[Vec<f32>], hz: f64, nyquist: f64) -> f64 {
    let bins = columns[0].len();
    let mut loudest = vec![0f32; bins];
    for column in columns {
        for (l, p) in loudest.iter_mut().zip(column) {
            *l = l.max(*p);
        }
    }
    let peak = loudest.iter().cloned().fold(0f32, f32::max);
    let audible = peak * 10f32.powf(-(RANGE_DB - 10.0) / 10.0);
    let last = loudest.iter().rposition(|p| *p > audible).unwrap_or(0);
    (last as f64 * hz * 1.15).clamp(4000.0, nyquist.min(20000.0))
}

/// Round numbers between `low` and `high`, for the axes.
fn ticks(low: f64, high: f64, wanted: f64) -> Vec<f64> {
    let rough = (high - low) / wanted;
    let unit = 10f64.powf(rough.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * unit)
        .find(|s| *s >= rough)
        .unwrap_or(rough);
    let first = (low / step).ceil() as i64;
    let last = (high / step + 1e-9).floor() as i64;
    (first..=last).map(|i| i as f64 * step).collect()
}

fn time_ticks(start: f64, secs: f64) -> Vec<f64> {
    if secs <= 40.0 {
        return ticks(start, start + secs, 10.0);
    }
    let step = [5.0, 10.0, 15.0, 30.0, 60.0, 120.0]
        .into_iter()
        .find(|s| secs / s <= 11.0)
        .unwrap_or(120.0);
    let first = (start / step).ceil() as i64;
    let last = ((start + secs) / step).floor() as i64;
    (first..=last).map(|i| i as f64 * step).collect()
}

fn trimmed(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn time_label(t: f64, longest: f64) -> String {
    if longest < 60.0 {
        return format!("{} с", trimmed(t));
    }
    let t = t.round() as i64;
    format!("{}:{:02}", t / 60, t % 60)
}

fn hz_label(hz: f64) -> String {
    match hz >= 1000.0 {
        true => format!("{} кГц", trimmed(hz / 1000.0)),
        false => format!("{} Гц", trimmed(hz)),
    }
}

/// Draw `samples` as a PNG.
pub fn draw(samples: &[f32], rate: u32, view: View) -> Result<Vec<u8>, String> {
    if samples.is_empty() {
        return Err("пусто".to_string());
    }
    let (columns, hz) = columns(samples, rate);
    let nyquist = rate as f64 / 2.0;
    let high = match view.high {
        Some(h) => h.min(nyquist),
        None if view.linear => nyquist,
        None => top_of(&columns, hz, nyquist),
    };
    let lowest = if view.linear { 0.0 } else { 20.0 };
    let low = view
        .low
        .unwrap_or(if view.linear { 0.0 } else { 50.0 })
        .max(lowest);
    if low >= high * 0.95 {
        return Err(format!("выше {} тут ничего нет", hz_label(nyquist)));
    }
    let at = |t: f64| match view.linear {
        true => low + (high - low) * t,
        false => low * (high / low).powf(t),
    };
    let row_of = |f: f64| {
        let t = match view.linear {
            true => (f - low) / (high - low),
            false => (f / low).ln() / (high / low).ln(),
        };
        TOP as f64 + (1.0 - t) * PLOT_H as f64
    };

    let bins = columns[0].len();
    let mut levels = vec![0f32; (PLOT_W * PLOT_H) as usize];
    for y in 0..PLOT_H as usize {
        let from = at(1.0 - (y + 1) as f64 / PLOT_H as f64) / hz;
        let to = at(1.0 - y as f64 / PLOT_H as f64) / hz;
        for (x, column) in columns.iter().enumerate() {
            let power = if to - from >= 1.0 {
                let to = (to.ceil() as usize).min(bins);
                let from = (from as usize).min(to.saturating_sub(1));
                column[from..to].iter().cloned().fold(0f32, f32::max)
            } else {
                let mid = (from + to) / 2.0;
                let i = (mid as usize).min(bins - 2);
                let part = (mid - i as f64) as f32;
                column[i] * (1.0 - part) + column[i + 1] * part
            };
            levels[y * PLOT_W as usize + x] = 10.0 * (power + 1e-20).log10();
        }
    }
    let loudest = levels.iter().cloned().fold(f32::MIN, f32::max);

    let mut img = RgbImage::from_pixel(LEFT + PLOT_W + RIGHT, TOP + PLOT_H + BOTTOM, BACK);
    for (i, db) in levels.iter().enumerate() {
        let (x, y) = (i as u32 % PLOT_W, i as u32 / PLOT_W);
        let rgb = colour(1.0 - (loudest - db) / RANGE_DB);
        img.put_pixel(LEFT + x, TOP + y, Rgb(rgb.map(|c| c as u8)));
    }

    let scale = PxScale::from(25.0);
    let mut line = |x0: u32, y0: u32, dx: u32, dy: u32, n: u32| {
        for i in 0..n {
            let p = img.get_pixel_mut(x0 + dx * i, y0 + dy * i);
            *p = Rgb(p.0.map(|c| c.saturating_add((255 - c) / 6)));
        }
    };
    let marks = match view.linear {
        true => ticks(low, high, 9.0),
        // 1, 2 and 5 of every decade, or more when zoomed in.
        false if high / low < 6.0 => ticks(low, high, 8.0),
        false => (1..5)
            .flat_map(|d| [1.0, 2.0, 5.0].map(|m| m * 10f64.powi(d)))
            .filter(|f| (low..=high).contains(f))
            .collect(),
    };
    let mut labels = Vec::new();
    for f in marks {
        let y = (row_of(f) as u32).clamp(TOP, TOP + PLOT_H - 1);
        line(LEFT, y, 1, 0, PLOT_W);
        labels.push((hz_label(f), None, y));
    }
    let secs = samples.len() as f64 / rate as f64;
    for t in time_ticks(view.start, secs) {
        let x = (t - view.start) / secs * PLOT_W as f64;
        let x = (LEFT + x as u32).min(LEFT + PLOT_W - 1);
        line(x, TOP, 0, 1, PLOT_H);
        labels.push((time_label(t, view.start + secs), Some(x), 0));
    }
    let mut last_y = u32::MAX;
    for (text, x, y) in labels {
        let (w, h) = text_size(scale, &*FONT, &text);
        let (px, py) = match x {
            Some(x) => {
                let edge = (LEFT + PLOT_W + RIGHT).saturating_sub(w + 4);
                (x.saturating_sub(w / 2).min(edge), TOP + PLOT_H + 10)
            }
            None => {
                // Low marks can crowd each other.
                if last_y.abs_diff(y) < h {
                    continue;
                }
                last_y = y;
                (LEFT.saturating_sub(w + 12), y.saturating_sub(h * 3 / 4))
            }
        };
        draw_text_mut(&mut img, TEXT, px as i32, py as i32, scale, &*FONT, &text);
    }

    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| e.to_string())?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_round() {
        assert_eq!(ticks(0.0, 22050.0, 9.0)[1], 5000.0);
        assert_eq!(ticks(0.0, 1.0, 10.0).len(), 11);
        assert_eq!(time_ticks(0.0, 126.0)[1], 15.0);
        assert_eq!(time_ticks(7.0, 5.0)[0], 7.0);
        assert_eq!(time_label(0.3, 1.0), "0.3 с");
        assert_eq!(time_label(75.0, 126.0), "1:15");
        assert_eq!(hz_label(200.0), "200 Гц");
        assert_eq!(hz_label(2500.0), "2.5 кГц");
    }

    /// Row of the brightest pixel, as a share of the plot from the top.
    fn brightest(png: &[u8]) -> f64 {
        let img = image::load_from_memory(png).unwrap().to_rgb8();
        let x = LEFT + PLOT_W / 2 + 7;
        let bright = |y: &u32| {
            img.get_pixel(x, *y)
                .0
                .iter()
                .map(|c| *c as u32)
                .sum::<u32>()
        };
        let rows: Vec<u32> = (TOP..TOP + PLOT_H).collect();
        let most = rows.iter().map(bright).max().unwrap();
        let hit: Vec<&u32> = rows.iter().filter(|y| bright(y) == most).collect();
        (*hit[hit.len() / 2] - TOP) as f64 / PLOT_H as f64
    }

    #[test]
    fn a_tone_lands_on_its_frequency_however_quiet() {
        for level in [0.8, 0.0005] {
            let tone: Vec<f32> = (0..48000 * 3)
                .map(|i| level * (std::f32::consts::TAU * 1000.0 * i as f32 / 48000.0).sin())
                .collect();
            let log = View {
                low: Some(100.0),
                high: Some(10000.0),
                ..View::default()
            };
            let y = brightest(&draw(&tone, 48000, log).unwrap());
            assert!((y - 0.5).abs() < 0.02, "log {level}: {y}");
            let linear = View {
                low: Some(0.0),
                high: Some(4000.0),
                linear: true,
                start: 0.0,
            };
            let y = brightest(&draw(&tone, 48000, linear).unwrap());
            assert!((y - 0.75).abs() < 0.02, "linear {level}: {y}");
        }
    }
}
