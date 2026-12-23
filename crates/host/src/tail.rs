use std::cmp::Ordering;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Result, Seek, SeekFrom};
use std::path::Path;

const BUFFER: usize = 64 << 10;

#[derive(Default)]
pub(crate) struct Tail {
    offset: u64,
}

impl Tail {
    pub fn within(
        path: &Path,
        reach: u64,
        budget: u64,
        weigh: impl Fn(&[u8]) -> u64,
    ) -> Result<Self> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut span = budget.saturating_mul(2).min(reach);
        loop {
            let from = length.saturating_sub(span);
            let (offset, filled) = fit(&mut file, from, budget, &weigh)?;
            if filled || from == 0 || span >= reach {
                return Ok(Self { offset });
            }
            span = span.saturating_mul(4).min(reach);
        }
    }

    pub fn growth(&self, path: &Path) -> Result<Ordering> {
        Ok(path.metadata()?.len().cmp(&self.offset))
    }

    pub fn read(&mut self, path: &Path, limit: u64, mut each: impl FnMut(&[u8])) -> Result<()> {
        let file = File::open(path)?;
        let length = file.metadata()?.len();
        if length < self.offset {
            self.offset = 0;
        }

        let mut reader = BufReader::with_capacity(BUFFER, file);
        if self.offset == 0 && length > limit {
            self.offset = reader.seek(SeekFrom::Start(length - limit))?;
            self.offset += reader.skip_until(b'\n')? as u64;
        } else {
            reader.seek(SeekFrom::Start(self.offset))?;
        }

        let mut line = Vec::new();
        loop {
            line.clear();
            let read = reader.read_until(b'\n', &mut line)?;
            if !line.ends_with(b"\n") {
                return Ok(());
            }
            self.offset += read as u64;
            each(&line);
        }
    }
}

fn fit(
    file: &mut File,
    from: u64,
    budget: u64,
    weigh: impl Fn(&[u8]) -> u64,
) -> Result<(u64, bool)> {
    file.seek(SeekFrom::Start(from))?;
    let mut reader = BufReader::with_capacity(BUFFER, file);
    let mut start = from;
    if from > 0 {
        start += reader.skip_until(b'\n')? as u64;
    }

    let mut offset = start;
    let mut kept = VecDeque::new();
    let mut total = 0;
    let mut filled = false;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)? as u64;
        if read == 0 {
            break;
        }
        let weight = weigh(&line);
        kept.push_back((offset, weight));
        total += weight;
        offset += read;
        while total > budget
            && kept.len() > 1
            && let Some((_, weight)) = kept.pop_front()
        {
            total -= weight;
            filled = true;
        }
    }

    Ok((kept.front().map_or(start, |(offset, _)| *offset), filled))
}
