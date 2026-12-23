use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use atrix_client::history::SessionUri;
use gpui_kit::{ElementId, SharedString};

use super::subagents::relayed;
use crate::transcript::{Tidy, tidy};

pub(super) struct Prose {
    pub source: SharedString,
    pub shown: SharedString,
    settled: (usize, usize),
}

pub(super) struct Said {
    source: SharedString,
    pub relay: Option<String>,
    pub body: SharedString,
    pub files: Vec<SharedString>,
    pub sessions: Vec<(String, SessionUri)>,
}

#[derive(Default)]
pub(super) struct Memo {
    prose: RefCell<HashMap<ElementId, Rc<Prose>>>,
    said: RefCell<HashMap<usize, Rc<Said>>>,
}

impl Memo {
    pub fn prose(&self, id: &ElementId, text: &str) -> Rc<Prose> {
        let mut cache = self.prose.borrow_mut();
        let previous = cache.get(id);
        if let Some(found) = previous.filter(|found| found.source.as_ref() == text) {
            return found.clone();
        }

        let (from, kept) = previous
            .filter(|found| text.starts_with(found.source.as_ref()))
            .map_or((0, ""), |found| {
                (found.settled.0, &found.shown[..found.settled.1])
            });
        let mut shown = kept.to_owned();
        let settled = match boundary(text, from) {
            Some(at) => {
                shown.push_str(&broken(&super::tilde::literal(&text[from..at])));
                let settled = (at, shown.len());
                shown.push_str(&broken(&super::tilde::literal(&text[at..])));
                settled
            }
            None => {
                shown.push_str(&broken(&super::tilde::literal(&text[from..])));
                (from, kept.len())
            }
        };
        let made = Rc::new(Prose {
            source: SharedString::from(text.to_owned()),
            shown: SharedString::from(shown),
            settled,
        });
        cache.insert(id.clone(), made.clone());

        made
    }

    pub fn said(&self, index: usize, text: &str) -> Rc<Said> {
        let mut cache = self.said.borrow_mut();
        if let Some(found) = cache
            .get(&index)
            .filter(|found| found.source.as_ref() == text)
        {
            return found.clone();
        }

        let (relay, inner) = match relayed(text) {
            Some((order, body)) => (Some(order.to_owned()), body),
            None => (None, text),
        };
        let Tidy {
            body,
            files,
            sessions,
        } = tidy(inner);
        let made = Rc::new(Said {
            source: SharedString::from(text.to_owned()),
            relay,
            body: SharedString::from(body),
            files: files.into_iter().map(SharedString::from).collect(),
            sessions,
        });
        cache.insert(index, made.clone());

        made
    }
}

fn boundary(text: &str, from: usize) -> Option<usize> {
    let mut fenced = false;
    let mut found = None;
    let mut at = from;
    for line in text[from..].split_inclusive('\n') {
        let opener = line.trim_start();
        if opener.starts_with("```") || opener.starts_with("~~~") {
            fenced = !fenced;
        }
        at += line.len();
        if !fenced && line.ends_with('\n') && line.trim().is_empty() && at < text.len() {
            found = Some(at);
        }
    }

    found
}

fn broken(text: &str) -> String {
    let mut fenced = false;
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for line in text.split_inclusive('\n') {
        let opener = line.trim_start();
        let fence = opener.starts_with("```") || opener.starts_with("~~~");
        if fence {
            fenced = !fenced;
        }
        let Some(body) = line.strip_suffix('\n') else {
            out.push_str(line);
            continue;
        };
        let (core, ending) = match body.strip_suffix('\r') {
            Some(core) => (core, "\r\n"),
            None => (body, "\n"),
        };
        out.push_str(core);
        let held = core.ends_with("  ") || core.ends_with('\\');
        if !fence && !fenced && !held && !core.trim().is_empty() {
            out.push_str("  ");
        }
        out.push_str(ending);
    }

    out
}
