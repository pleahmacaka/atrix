use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use atrix_client::speech::{Segments, encode, loudness};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use sherpa_onnx::{
    LinearResampler, OfflineCohereTranscribeModelConfig, OfflineRecognizer, OfflineRecognizerConfig,
};

use super::Model;
use super::listen::{Failure, Resolve, Shared, Target};

const RATE: i32 = 16_000;

const REFRESH: Duration = Duration::from_millis(800);

const POLL: Duration = Duration::from_millis(40);

const SEND: Duration = Duration::from_millis(120);

const HELD_SECONDS: usize = 2;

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

pub fn loaded() -> bool {
    LOADED.lock().is_ok_and(|loaded| loaded.is_some())
}

fn code(text: &str) -> Option<&'static str> {
    let text = text.to_lowercase();
    let code = text.split(['-', '_']).next().unwrap_or_default();

    LANGUAGES.iter().find(|known| **known == code).copied()
}

pub fn language(wanted: Option<&str>) -> &'static str {
    wanted
        .and_then(code)
        .or_else(|| code(&sys_locale::get_locale().unwrap_or_default()))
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

fn transcribe(recognizer: &OfflineRecognizer, samples: &[f32], language: &str) -> String {
    let stream = recognizer.create_stream();
    stream.set_option("language", language);
    stream.accept_waveform(RATE, samples);
    recognizer.decode(&stream);

    stream
        .get_result()
        .map(|result| result.text.replace("<unk>", "").trim().to_owned())
        .unwrap_or_default()
}

pub fn recognize(data: &Path, samples: &[f32], language: &str) -> anyhow::Result<String> {
    let Some((model, folder)) = super::ready(data) else {
        unload();
        bail!("no voice model is installed");
    };
    let recognizer = recognizer(&folder, model)?;

    Ok(transcribe(&recognizer, samples, language))
}

pub fn once(folder: &Path, model: &Model, samples: &[f32], rate: i32) -> Option<String> {
    let recognizer = recognizer(folder, model).ok()?;
    let samples = match rate {
        RATE => samples.to_vec(),
        rate => LinearResampler::create(rate, RATE)?.resample(samples, true),
    };

    Some(transcribe(&recognizer, &samples, language(None)))
}

pub fn run(
    resolve: Resolve,
    input: Option<&str>,
    held: Vec<f32>,
    shared: &Arc<Shared>,
) -> Result<(), Failure> {
    let raw = Arc::new(Mutex::new(held));
    let (stream, rate) = open(raw.clone(), input, shared).map_err(|error| {
        log::warn!("cannot open the microphone: {error:#}");
        if super::listen::has_input() {
            Failure::Busy
        } else {
            Failure::Microphone
        }
    })?;
    let resampler = match rate {
        RATE => None,
        rate => Some(LinearResampler::create(rate, RATE).ok_or(Failure::Microphone)?),
    };
    let take = || {
        let stopping = shared.stopping();
        if stopping {
            let _ = stream.pause();
        }
        let chunk = raw
            .lock()
            .map(|mut raw| std::mem::take(&mut *raw))
            .unwrap_or_default();
        let samples = match &resampler {
            Some(resampler) => resampler.resample(&chunk, stopping),
            None => chunk,
        };

        (samples, stopping)
    };
    let language = language(None);

    match resolve()? {
        Target::Local(folder, model) => {
            let recognizer = recognizer(&folder, model).map_err(|error| {
                log::warn!("cannot load the voice model: {error:#}");
                Failure::Model
            })?;
            let mut segments = Segments::default();

            loop {
                let began = Instant::now();
                let (samples, stopping) = take();
                segments.push(&samples);
                let text = segments
                    .read(language, |samples| {
                        Ok::<_, Infallible>(transcribe(&recognizer, samples, language))
                    })
                    .unwrap_or_else(|never| match never {});
                shared.publish(text);

                if stopping {
                    return Ok(());
                }
                while began.elapsed() < REFRESH && !shared.stopping() {
                    std::thread::sleep(POLL);
                }
            }
        }
        Target::Remote(remote, runtime) => {
            let (sender, audio) = tokio::sync::mpsc::unbounded_channel();
            let worker = shared.clone();
            let call = runtime.spawn(async move {
                let partial = |text| worker.publish(text);
                let heard = remote
                    .hear(Some(RATE as u32), Some(language), true, audio, partial)
                    .await;
                (remote.name, heard)
            });

            loop {
                let (samples, stopping) = take();
                let sent = samples.is_empty() || sender.send(encode(&samples)).is_ok();
                if stopping || !sent || call.is_finished() {
                    break;
                }
                std::thread::sleep(SEND);
            }
            drop(sender);

            match runtime.block_on(call) {
                Ok((_, Ok(heard))) => {
                    shared.publish(heard.text);
                    Ok(())
                }
                Ok((name, Err(error))) => {
                    log::warn!("cannot transcribe on {name}: {error:#}");
                    Err(Failure::Remote)
                }
                Err(error) => {
                    log::warn!("the transcription task failed: {error}");
                    Err(Failure::Remote)
                }
            }
        }
    }
}

pub fn meter(input: Option<&str>, shared: &Arc<Shared>) -> Result<(), Failure> {
    let raw = shared.buffer();
    let (stream, rate) = open(raw.clone(), input, shared).map_err(|error| {
        log::warn!("cannot open the microphone: {error:#}");
        Failure::Busy
    })?;
    shared.set_rate(rate);

    while !shared.stopping() {
        std::thread::sleep(POLL);
        if let Ok(mut raw) = raw.lock() {
            let excess = raw.len().saturating_sub(rate as usize * HELD_SECONDS);
            raw.drain(..excess);
        }
    }
    drop(stream);

    Ok(())
}

pub fn inputs() -> Vec<(String, String)> {
    let Ok(devices) = cpal::default_host().input_devices() else {
        return Vec::new();
    };

    devices
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            let name = device.description().ok()?.name().to_owned();
            Some((id, name))
        })
        .collect()
}

pub fn has_input() -> bool {
    cpal::default_host().default_input_device().is_some()
}

fn open(
    raw: Arc<Mutex<Vec<f32>>>,
    input: Option<&str>,
    shared: &Arc<Shared>,
) -> anyhow::Result<(Stream, i32)> {
    let host = cpal::default_host();
    let device = input
        .and_then(|id| id.parse().ok())
        .and_then(|id| host.device_by_id(&id))
        .or_else(|| host.default_input_device())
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
