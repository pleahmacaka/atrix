use std::collections::HashSet;
use std::time::{Duration, Instant};

const FLOOR: f32 = 0.04;

const HOLD: Duration = Duration::from_millis(600);

const SHORTEST: usize = 3;

const GAP: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, Default)]
pub struct Barge {
    loud: Option<(Instant, Instant)>,
}

impl Barge {
    pub fn hear(&mut self, level: f32) -> bool {
        let now = Instant::now();
        self.loud = if level > FLOOR {
            Some(self.loud.map_or((now, now), |(began, _)| (began, now)))
        } else {
            self.loud.filter(|(_, last)| last.elapsed() < GAP)
        };

        self.loud.is_some_and(|(began, _)| began.elapsed() > HOLD)
    }
}

pub fn echo(heard: &str, spoken: &str) -> bool {
    let heard = pairs(heard);
    if heard.len() < SHORTEST {
        return true;
    }
    let spoken: HashSet<_> = pairs(spoken).into_iter().collect();
    let found = heard.iter().filter(|pair| spoken.contains(pair)).count();

    found * 3 >= heard.len()
}

fn pairs(text: &str) -> Vec<(char, char)> {
    let chars: Vec<char> = text
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();

    chars.windows(2).map(|pair| (pair[0], pair[1])).collect()
}
