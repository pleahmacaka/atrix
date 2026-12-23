use markdown::mdast::Node;
#[cfg(windows)]
use unicode_segmentation::UnicodeSegmentation;

#[cfg(windows)]
const CHUNK: usize = 240;

pub fn spoken(reply: &str) -> String {
    let Ok(root) = markdown::to_mdast(reply, &markdown::ParseOptions::gfm()) else {
        return reply.trim().to_owned();
    };
    let mut out = String::new();
    walk(&root, &mut out);

    out.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| match line.chars().next_back() {
            Some(last) if is_stop(last) => line.to_owned(),
            _ => format!("{line}."),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn walk(node: &Node, out: &mut String) {
    match node {
        Node::Code(_)
        | Node::Html(_)
        | Node::Image(_)
        | Node::ImageReference(_)
        | Node::Math(_)
        | Node::InlineMath(_)
        | Node::Table(_)
        | Node::Definition(_)
        | Node::FootnoteDefinition(_)
        | Node::FootnoteReference(_)
        | Node::Toml(_)
        | Node::Yaml(_)
        | Node::ThematicBreak(_) => {}
        Node::Text(text) => out.push_str(&text.value),
        Node::InlineCode(code) => out.push_str(&code.value),
        Node::Break(_) => out.push('\n'),
        _ => {
            for child in node.children().into_iter().flatten() {
                walk(child, out);
            }
            if matches!(
                node,
                Node::Paragraph(_) | Node::Heading(_) | Node::ListItem(_) | Node::Blockquote(_)
            ) {
                out.push('\n');
            }
        }
    }
}

fn is_stop(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '。' | '！' | '？' | ':' | ';' | ',')
}

#[cfg(windows)]
pub fn chunks(text: &str) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();

    for sentence in text.split_sentence_bounds() {
        match chunks.last_mut() {
            Some(last) if last.len() + sentence.len() <= CHUNK => last.push_str(sentence),
            _ => chunks.push(sentence.to_owned()),
        }
    }

    chunks
        .into_iter()
        .map(|chunk| chunk.trim().to_owned())
        .filter(|chunk| !chunk.is_empty())
        .collect()
}

#[cfg(windows)]
pub fn language(text: &str) -> Option<&'static str> {
    let (mut latin, mut ko, mut ja, mut zh) = (0, 0, 0, 0);
    for c in text.chars() {
        match c {
            '\u{ac00}'..='\u{d7a3}' | '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' => ko += 1,
            '\u{3040}'..='\u{30ff}' => ja += 1,
            '\u{4e00}'..='\u{9fff}' => zh += 1,
            c if c.is_alphabetic() => latin += 1,
            _ => {}
        }
    }

    if (ko + ja + zh) * 3 < latin || ko + ja + zh == 0 {
        None
    } else if ko >= ja + zh {
        Some("ko")
    } else if ja > 0 {
        Some("ja")
    } else {
        Some("zh")
    }
}

#[cfg(windows)]
pub use native::Speaker;

#[cfg(windows)]
pub const AVAILABLE: bool = true;

#[cfg(not(windows))]
pub const AVAILABLE: bool = false;

#[cfg(not(windows))]
pub struct Speaker;

#[cfg(not(windows))]
impl Speaker {
    pub fn start() -> Self {
        Self
    }

    pub fn voiceless(&self) -> bool {
        true
    }

    pub fn say(&self, _: String) {}

    pub fn stop(&self) {}

    pub fn speaking(&self) -> bool {
        false
    }

    pub fn audible(&self) -> bool {
        false
    }
}

#[cfg(windows)]
mod native {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{self, RecvTimeoutError, Sender};
    use std::time::Duration;

    use tts::{Tts, Voice};

    const POLL: Duration = Duration::from_millis(40);

    enum Command {
        Say(String),
        Stop,
    }

    pub struct Speaker {
        commands: Sender<Command>,
        speaking: Arc<AtomicBool>,
        queued: Arc<AtomicUsize>,
        voiceless: Arc<AtomicBool>,
    }

    impl Speaker {
        pub fn start() -> Self {
            let (commands, inbox) = mpsc::channel();
            let speaking = Arc::new(AtomicBool::new(false));
            let queued = Arc::new(AtomicUsize::new(0));
            let voiceless = Arc::new(AtomicBool::new(false));
            let (flag, waiting, none) = (speaking.clone(), queued.clone(), voiceless.clone());

            std::thread::spawn(move || {
                let mut tts = match Tts::default() {
                    Ok(tts) => tts,
                    Err(error) => {
                        log::warn!("cannot start text to speech: {error}");
                        none.store(true, Ordering::Relaxed);
                        return;
                    }
                };
                let voices = tts.voices().unwrap_or_default();
                none.store(voices.is_empty(), Ordering::Relaxed);

                loop {
                    match inbox.recv_timeout(POLL) {
                        Ok(Command::Say(text)) => {
                            say(&mut tts, &voices, &text);
                            waiting.fetch_sub(1, Ordering::AcqRel);
                        }
                        Ok(Command::Stop) => {
                            let _ = tts.stop();
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            let _ = tts.stop();
                            break;
                        }
                    }
                    flag.store(tts.is_speaking().unwrap_or(false), Ordering::Relaxed);
                }
            });

            Self {
                commands,
                speaking,
                queued,
                voiceless,
            }
        }

        pub fn voiceless(&self) -> bool {
            self.voiceless.load(Ordering::Relaxed)
        }

        pub fn say(&self, text: String) {
            self.queued.fetch_add(1, Ordering::AcqRel);
            if self.commands.send(Command::Say(text)).is_err() {
                self.queued.fetch_sub(1, Ordering::AcqRel);
            }
        }

        pub fn stop(&self) {
            let _ = self.commands.send(Command::Stop);
        }

        pub fn speaking(&self) -> bool {
            self.queued.load(Ordering::Acquire) > 0 || self.speaking.load(Ordering::Relaxed)
        }

        pub fn audible(&self) -> bool {
            self.speaking.load(Ordering::Relaxed)
        }
    }

    fn latin() -> String {
        let locale = sys_locale::get_locale().unwrap_or_default().to_lowercase();
        let code = locale.split(['-', '_']).next().unwrap_or_default();

        match code {
            "" | "ko" | "ja" | "zh" => "en".to_owned(),
            code => code.to_owned(),
        }
    }

    fn say(tts: &mut Tts, voices: &[Voice], text: &str) {
        let wanted = match super::language(text) {
            Some(code) => code.to_owned(),
            None => latin(),
        };
        let voice = voices
            .iter()
            .find(|voice| voice.language().primary_language() == wanted)
            .or_else(|| {
                voices
                    .iter()
                    .find(|voice| voice.language().primary_language() == "en")
            });
        if let Some(voice) = voice
            && let Err(error) = tts.set_voice(voice)
        {
            log::warn!("cannot pick the {wanted} voice: {error}");
        }

        for (index, chunk) in super::chunks(text).into_iter().enumerate() {
            if let Err(error) = tts.speak(chunk, index == 0) {
                log::warn!("cannot speak: {error}");
                return;
            }
        }
    }
}
