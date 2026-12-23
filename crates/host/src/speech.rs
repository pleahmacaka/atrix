use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use atrix_client::FAILED;
use atrix_client::speech::{END, Heard, Load, Resampler, Said, Segments, decode};
use futures_util::{SinkExt, StreamExt};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Semaphore;
use tokio::time::MissedTickBehavior;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::lock;

const REFRESH: Duration = Duration::from_millis(800);

const LIMIT: usize = 512 << 20;

pub trait Recognizer: Send + Sync {
    fn installed(&self) -> bool;

    fn loaded(&self) -> bool;

    fn language(&self, wanted: Option<&str>) -> &'static str;

    fn recognize(&self, samples: &[f32], language: &str) -> anyhow::Result<String>;
}

pub struct Request {
    pub rate: Option<u32>,
    pub language: Option<String>,
    pub live: bool,
}

pub struct Speech {
    recognizer: Option<Arc<dyn Recognizer>>,
    gate: Semaphore,
    queue: AtomicUsize,
    system: Arc<Mutex<Option<sysinfo::System>>>,
    settings: PathBuf,
}

impl Speech {
    pub fn new(recognizer: Option<Arc<dyn Recognizer>>, dir: &Path) -> Self {
        let system = Arc::new(Mutex::new(None));
        let measured = system.clone();
        // the first processor reading takes half a second on Windows
        std::thread::spawn(move || {
            if let Ok(mut found) = sysinfo::System::new() {
                found.refresh_cpu_usage();
                *lock(&measured) = Some(found);
            }
        });

        Self {
            recognizer,
            gate: Semaphore::new(1),
            queue: AtomicUsize::new(0),
            system,
            settings: dir.join("settings.json"),
        }
    }

    pub fn shared(&self) -> bool {
        std::fs::read_to_string(&self.settings)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|settings| settings.get("share_speech")?.as_bool())
            .unwrap_or(true)
    }

    fn ready(&self) -> Option<Arc<dyn Recognizer>> {
        self.recognizer
            .clone()
            .filter(|recognizer| recognizer.installed())
    }

    pub fn load(&self, allowed: bool) -> Load {
        let (cpu, free) = match lock(&self.system).as_mut() {
            Some(system) => {
                system.refresh_cpu_usage();
                system.refresh_memory();
                (system.global_cpu_usage() / 100., system.available_memory())
            }
            None => (0., 0),
        };
        let installed = self.ready().is_some();

        Load {
            installed,
            shared: self.shared(),
            allowed: allowed && installed,
            loaded: self
                .recognizer
                .as_ref()
                .is_some_and(|recognizer| recognizer.loaded()),
            queue: self.queue.load(Ordering::Relaxed),
            cpu,
            free,
        }
    }

    pub async fn serve<S>(
        &self,
        ws: &mut WebSocketStream<S>,
        request: Request,
    ) -> anyhow::Result<String>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let started = Instant::now();
        let Some(recognizer) = self.ready() else {
            return Ok(format!(
                "{FAILED}No voice model is installed on this device; download one in Settings > Voice."
            ));
        };
        let language = recognizer.language(request.language.as_deref());
        let mut segments = Segments::default();
        let mut resampler = request.rate.map(Resampler::new);
        let mut file = Vec::new();
        let mut fresh = false;
        let mut tick = tokio::time::interval(REFRESH);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                message = ws.next() => match message.transpose()? {
                    Some(Message::Binary(bytes)) => match resampler.as_mut() {
                        Some(resampler) => {
                            segments.push(&resampler.push(&decode(&bytes)));
                            fresh = true;
                        }
                        None => {
                            file.extend_from_slice(&bytes);
                            anyhow::ensure!(file.len() <= LIMIT, "the audio is larger than 512 MB");
                        }
                    },
                    Some(Message::Text(text)) if text.as_str() == END => break,
                    Some(_) => {}
                    None => anyhow::bail!("the caller left before the audio ended"),
                },
                _ = tick.tick(), if request.live && fresh => {
                    fresh = false;
                    let text;
                    (segments, text) = match self.recognize(segments, language, &recognizer).await {
                        Ok(done) => done,
                        Err(error) => return Ok(format!("{FAILED}{error:#}")),
                    };
                    ws.send(Message::text(serde_json::to_string(&Said::Partial(text))?)).await?;
                }
            }
        }

        let finished = async {
            if resampler.is_none() {
                segments.push(&tokio::task::spawn_blocking(move || samples(file)).await??);
            }

            self.recognize(segments, language, &recognizer).await
        };
        let (segments, text) = match finished.await {
            Ok(done) => done,
            Err(error) => return Ok(format!("{FAILED}{error:#}")),
        };

        Ok(serde_json::to_string(&Said::Done(Heard {
            text,
            language: language.to_owned(),
            duration: segments.seconds(),
            took: started.elapsed().as_secs_f32(),
        }))?)
    }

    async fn recognize(
        &self,
        mut segments: Segments,
        language: &'static str,
        recognizer: &Arc<dyn Recognizer>,
    ) -> anyhow::Result<(Segments, String)> {
        let recognizer = recognizer.clone();
        self.queue.fetch_add(1, Ordering::Relaxed);
        let permit = self.gate.acquire().await;
        let done = tokio::task::spawn_blocking(move || {
            let text = segments.read(language, |samples| recognizer.recognize(samples, language));
            (segments, text)
        })
        .await;
        drop(permit);
        self.queue.fetch_sub(1, Ordering::Relaxed);
        let (segments, text) = done?;

        Ok((segments, text?))
    }
}

fn samples(bytes: Vec<u8>) -> anyhow::Result<Vec<f32>> {
    let source = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .context("the audio format is not supported")?;
    let track = format
        .default_track(TrackType::Audio)
        .context("the file has no audio track")?;
    let id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .context("the audio track has no codec")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .context("the audio codec is not supported")?;
    let mut resampler = None;
    let mut interleaved = Vec::new();
    let mut out = Vec::new();

    while let Some(packet) = format.next_packet()? {
        if packet.track_id != id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(Error::DecodeError(_) | Error::IoError(_)) => continue,
            Err(error) => return Err(error.into()),
        };
        let channels = decoded.spec().channels().count().max(1);
        let rate = decoded.spec().rate();
        interleaved.clear();
        decoded.copy_to_vec_interleaved(&mut interleaved);
        let mono: Vec<f32> = interleaved
            .chunks(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect();
        out.extend(
            resampler
                .get_or_insert_with(|| Resampler::new(rate))
                .push(&mono),
        );
    }

    Ok(out)
}
