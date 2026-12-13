use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use sherpa_onnx::{
    LinearResampler, OfflineCohereTranscribeModelConfig, OfflineRecognizer, OfflineRecognizerConfig,
};

use super::Model;
use super::listen::{Failure, Shared};

const RATE: i32 = 16_000;

const REFRESH: Duration = Duration::from_millis(800);

const POLL: Duration = Duration::from_millis(40);

const SEGMENT: usize = 24 * RATE as usize;

const SEARCH: usize = 4 * RATE as usize;

const WINDOW: usize = 480;

const SPEECH: f32 = 0.001;

const LANGUAGES: [&str; 14] = [
    "ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh",
];

type Loaded = Option<(PathBuf, Arc<OfflineRecognizer>)>;

static LOADED: Mutex<Loaded> = Mutex::new(None);

pub fn unload() {
    if let Ok(mut loaded) = LOADED.lock() {
        *loaded = None;
    }
}

pub fn language() -> &'static str {
    let locale = sys_locale::get_locale().unwrap_or_default().to_lowercase();
    let code = locale.split(['-', '_']).next().unwrap_or_default();

    LANGUAGES
        .iter()
        .find(|known| **known == code)
        .copied()
        .unwrap_or("en")
}

pub fn recognizer(folder: &Path, model: &Model) -> anyhow::Result<Arc<OfflineRecognizer>> {
    let mut loaded = LOADED
        .lock()
        .map_err(|_| anyhow::anyhow!("recognizer cache is poisoned"))?;
    if let Some((path, recognizer)) = loaded.as_ref()
        && path == folder
    {
        return Ok(recognizer.clone());
    }

    let file = |name: &str| Some(folder.join(name).to_string_lossy().into_owned());
    let mut config = OfflineRecognizerConfig::default();
    config.model_config.cohere_transcribe = OfflineCohereTranscribeModelConfig {
        encoder: file(model.encoder),
        decoder: file(model.decoder),
        use_punct: true,
        use_itn: true,
        ..Default::default()
    };
    config.model_config.tokens = file(model.tokens);
    config.model_config.num_threads =
        std::thread::available_parallelism().map_or(2, |count| count.get().min(4)) as i32;
    let recognizer = Arc::new(
        OfflineRecognizer::create(&config)
            .with_context(|| format!("cannot load {}", folder.display()))?,
    );
    *loaded = Some((folder.to_owned(), recognizer.clone()));

    Ok(recognizer)
}

pub fn transcribe(recognizer: &OfflineRecognizer, samples: &[f32], language: &str) -> String {
    if !samples
        .chunks(WINDOW)
        .any(|window| loudness(window) > SPEECH)
    {
        return String::new();
    }

    let stream = recognizer.create_stream();
    stream.set_option("language", language);
    stream.accept_waveform(RATE, samples);
    recognizer.decode(&stream);

    stream
        .get_result()
        .map(|result| result.text.trim().to_owned())
        .unwrap_or_default()
}

pub fn run(folder: &Path, model: &Model, shared: &Arc<Shared>) -> Result<(), Failure> {
    let raw = Arc::new(Mutex::new(Vec::new()));
    let (stream, rate) = open(raw.clone(), shared).map_err(|error| {
        log::warn!("cannot open the microphone: {error:#}");
        Failure::Microphone
    })?;
    let recognizer = recognizer(folder, model).map_err(|error| {
        log::warn!("cannot load the voice model: {error:#}");
        Failure::Model
    })?;
    let resampler = match rate {
        RATE => None,
        rate => Some(LinearResampler::create(rate, RATE).ok_or(Failure::Microphone)?),
    };
    let language = language();
    let joiner = if matches!(language, "ja" | "zh") {
        ""
    } else {
        " "
    };

    let mut committed: Vec<String> = Vec::new();
    let mut samples = Vec::new();

    loop {
        let began = Instant::now();
        let stopping = shared.stopping();
        if stopping {
            let _ = stream.pause();
        }

        let chunk = raw
            .lock()
            .map(|mut raw| std::mem::take(&mut *raw))
            .unwrap_or_default();
        match &resampler {
            Some(resampler) => samples.extend(resampler.resample(&chunk, stopping)),
            None => samples.extend(chunk),
        }

        if samples.len() > SEGMENT {
            let rest = samples.split_off(cut(&samples));
            let text = transcribe(&recognizer, &samples, language);
            if !text.is_empty() {
                committed.push(text);
            }
            samples = rest;
        }

        let current = transcribe(&recognizer, &samples, language);
        let text = committed
            .iter()
            .map(String::as_str)
            .chain((!current.is_empty()).then_some(current.as_str()))
            .collect::<Vec<_>>()
            .join(joiner);
        shared.publish(text);

        if stopping {
            break;
        }
        while began.elapsed() < REFRESH && !shared.stopping() {
            std::thread::sleep(POLL);
        }
    }

    Ok(())
}

fn cut(samples: &[f32]) -> usize {
    let from = samples.len().saturating_sub(SEARCH);

    (from..samples.len().saturating_sub(WINDOW))
        .step_by(WINDOW)
        .min_by(|a, b| {
            loudness(&samples[*a..*a + WINDOW]).total_cmp(&loudness(&samples[*b..*b + WINDOW]))
        })
        .map_or(samples.len(), |start| start + WINDOW / 2)
}

fn loudness(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.;
    }

    (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
}

fn open(raw: Arc<Mutex<Vec<f32>>>, shared: &Arc<Shared>) -> anyhow::Result<(Stream, i32)> {
    let device = cpal::default_host()
        .default_input_device()
        .context("no input device")?;
    let supported = device.default_input_config()?;
    let rate = i32::try_from(supported.sample_rate())?;
    let config = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => capture::<f32>(&device, config, raw, shared.clone()),
        SampleFormat::I16 => capture::<i16>(&device, config, raw, shared.clone()),
        SampleFormat::I32 => capture::<i32>(&device, config, raw, shared.clone()),
        SampleFormat::U16 => capture::<u16>(&device, config, raw, shared.clone()),
        format => bail!("unsupported sample format {format}"),
    }?;
    stream.play()?;

    Ok((stream, rate))
}

fn capture<T>(
    device: &Device,
    config: StreamConfig,
    raw: Arc<Mutex<Vec<f32>>>,
    shared: Arc<Shared>,
) -> anyhow::Result<Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));

    Ok(device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let mono: Vec<f32> = data
                .chunks(channels)
                .map(|frame| {
                    frame
                        .iter()
                        .map(|sample| sample.to_sample::<f32>())
                        .sum::<f32>()
                        / channels as f32
                })
                .collect();
            shared.set_level(loudness(&mono));
            if let Ok(mut raw) = raw.lock() {
                raw.extend(mono);
            }
        },
        |error| log::warn!("microphone stream failed: {error}"),
        None,
    )?)
}
