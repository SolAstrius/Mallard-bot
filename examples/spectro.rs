//! Draw a file's spectrogram:
//! `cargo run --example spectro -- <sound> <out.png> [settings as in /spectro]`.

use mallard_bot::{arguments::parse_audio_arguments, audio, spectro};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, settings @ ..] = &args[..] else {
        anyhow::bail!("usage: spectro <sound> <out.png> [settings]");
    };
    let settings = parse_audio_arguments(&format!("/ {}", settings.join(" ")))?;
    let bytes = std::fs::read(input)?;
    let samples = audio::decode(&bytes, &settings, audio::FULL_RATE, audio::MAX_SECS).await?;
    let (low, high) = settings.band.unwrap_or_default();
    let view = spectro::View {
        low,
        high,
        linear: settings.linear,
        start: settings.start.unwrap_or(0.0),
    };
    let png = spectro::draw(&samples, audio::FULL_RATE, view).map_err(anyhow::Error::msg)?;
    std::fs::write(output, png)?;
    println!("cutoff: {:?}", audio::cutoff(&samples));
    let quick = audio::decode(
        &bytes,
        &settings,
        audio::ANALYSIS_RATE,
        audio::ANALYSIS_SECS,
    )
    .await?;
    println!("bpm: {:?}", audio::bpm(&quick));
    println!(
        "key: {}",
        audio::key(&quick).map_or("-".into(), |k| format!("{k}, sure: {}", k.sure))
    );
    Ok(())
}
