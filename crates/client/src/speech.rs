use serde::{Deserialize, Serialize};

pub const RATE: u32 = 16_000;

pub const END: &str = "end";

const SEGMENT: usize = 24 * RATE as usize;

const SEARCH: usize = 4 * RATE as usize;

const WINDOW: usize = 480;

const SPEECH: f32 = 0.001;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Load {
    pub installed: bool,
    pub shared: bool,
    pub allowed: bool,
    pub loaded: bool,
    pub queue: usize,
    pub cpu: f32,
    pub free: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Heard {
    pub text: String,
    pub language: String,
    pub duration: f32,
    pub took: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Said {
    Partial(String),
    Done(Heard),
}

#[derive(Default)]
pub struct Segments {
    committed: Vec<String>,
    pending: Vec<f32>,
    heard: usize,
}

impl Segments {
    pub fn push(&mut self, samples: &[f32]) {
        self.pending.extend_from_slice(samples);
        self.heard += samples.len();
    }

    #[must_use]
    pub fn seconds(&self) -> f32 {
        self.heard as f32 / RATE as f32
    }

    pub fn read<E>(
        &mut self,
        language: &str,
        mut decode: impl FnMut(&[f32]) -> Result<String, E>,
    ) -> Result<String, E> {
        let mut speech = |samples: &[f32]| {
            if samples
                .chunks(WINDOW)
                .any(|window| loudness(window) > SPEECH)
            {
                decode(samples).map(|text| text.trim().to_owned())
            } else {
                Ok(String::new())
            }
        };

        while self.pending.len() > SEGMENT {
            let rest = self.pending.split_off(cut(&self.pending));
            let text = speech(&self.pending)?;
            if !text.is_empty() {
                self.committed.push(text);
            }
            self.pending = rest;
        }
        let current = speech(&self.pending)?;
        let joiner = if matches!(language, "ja" | "zh") {
            ""
        } else {
            " "
        };

        Ok(self
            .committed
            .iter()
            .map(String::as_str)
            .chain((!current.is_empty()).then_some(current.as_str()))
            .collect::<Vec<_>>()
            .join(joiner))
    }
}

pub struct Resampler {
    step: f64,
    at: f64,
    last: f32,
}

impl Resampler {
    #[must_use]
    pub fn new(from: u32) -> Self {
        Self {
            step: f64::from(from.max(1)) / f64::from(RATE),
            at: 0.,
            last: 0.,
        }
    }

    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        let Some(&end) = input.last() else {
            return Vec::new();
        };
        let last = self.last;
        let sample = |index: f64| {
            if index < 0. {
                last
            } else {
                input[index as usize]
            }
        };
        let limit = (input.len() - 1) as f64;
        let mut out = Vec::with_capacity((input.len() as f64 / self.step) as usize + 1);

        while self.at <= limit {
            let floor = self.at.floor();
            let fraction = (self.at - floor) as f32;
            let before = sample(floor);
            let after = if fraction > 0. {
                sample(floor + 1.)
            } else {
                before
            };
            out.push(before + (after - before) * fraction);
            self.at += self.step;
        }
        self.at -= input.len() as f64;
        self.last = end;

        out
    }
}

#[must_use]
pub fn encode(samples: &[f32]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|sample| ((sample.clamp(-1., 1.) * f32::from(i16::MAX)) as i16).to_le_bytes())
        .collect()
}

#[must_use]
pub fn decode(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / f32::from(i16::MAX))
        .collect()
}

#[must_use]
pub fn loudness(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.;
    }

    (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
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
