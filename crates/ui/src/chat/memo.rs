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

thread_local! {
    static PROSE: RefCell<HashMap<ElementId, Rc<Prose>>> = RefCell::default();
    static SAID: RefCell<HashMap<usize, Rc<Said>>> = RefCell::default();
}

pub(super) fn prose(id: &ElementId, text: &str) -> Rc<Prose> {
    PROSE.with_borrow_mut(|cache| {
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
                shown.push_str(&super::tilde::literal(&text[from..at]));
                let settled = (at, shown.len());
                shown.push_str(&super::tilde::literal(&text[at..]));
                settled
            }
            None => {
                shown.push_str(&super::tilde::literal(&text[from..]));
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
    })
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

pub(super) fn said(index: usize, text: &str) -> Rc<Said> {
    SAID.with_borrow_mut(|cache| {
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
    })
}
