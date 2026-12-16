use std::rc::Rc;

use agent_client_protocol::v1::schema::{
    ContentBlock, EmbeddedResource, EmbeddedResourceResource, ResourceLink, TextResourceContents,
};
use atrix_client::history::{self, SessionUri};
use atrix_client::{Remote, SessionEntry};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Entity, Global, SharedString, Window, div, rems};

use crate::agents;
use crate::compose::suggest::Suggest;
use crate::style::Palette;

const EXCERPT: usize = 8000;

const SHOWN: usize = 30;

#[derive(Clone, PartialEq)]
pub struct Target {
    pub remote: Remote,
    pub entry: SessionEntry,
}

impl Target {
    pub fn uri(&self) -> String {
        SessionUri {
            device: self.remote.id.to_string(),
            harness: self.entry.harness.clone(),
            id: self.entry.id.clone(),
        }
        .to_string()
    }

    pub fn link(&self) -> ContentBlock {
        ContentBlock::ResourceLink(ResourceLink::new(self.entry.label(), self.uri()))
    }
}

#[derive(Default)]
pub struct Sessions {
    list: Rc<Vec<Target>>,
    asked: Option<Target>,
}

impl Global for Sessions {}

pub fn publish(list: Vec<Target>, cx: &mut App) {
    let same = cx
        .try_global::<Sessions>()
        .is_some_and(|sessions| *sessions.list == list);
    if !same {
        cx.default_global::<Sessions>().list = Rc::new(list);
    }
}

pub fn find(uri: &str, cx: &App) -> Option<Target> {
    let wanted = SessionUri::parse(uri)?;
    let list = &cx.try_global::<Sessions>()?.list;

    list.iter()
        .find(|target| {
            target.entry.id == wanted.id
                && target.entry.harness == wanted.harness
                && target.remote.id.to_string() == wanted.device
        })
        .cloned()
}

pub fn ask(uri: &str, cx: &mut App) {
    if let Some(target) = find(uri, cx) {
        cx.default_global::<Sessions>().asked = Some(target);
    }
}

pub fn asked(cx: &mut App) -> Option<Target> {
    let waiting = cx
        .try_global::<Sessions>()
        .is_some_and(|sessions| sessions.asked.is_some());

    waiting
        .then(|| cx.global_mut::<Sessions>().asked.take())
        .flatten()
}

pub fn embeds(device: &str, harness: &str, cx: &App) -> bool {
    cx.try_global::<Sessions>().is_some_and(|sessions| {
        sessions.list.iter().any(|target| {
            target.remote.id.to_string() == device
                && target.entry.harness == harness
                && target.entry.embeds
        })
    })
}

pub async fn excerpt(target: Target) -> String {
    match history::load(&target.remote, &target.entry, None).await {
        Ok(log) => log.window(None, None, EXCERPT).transcript,
        Err(error) => {
            log::warn!("cannot read the mentioned session: {error:#}");
            String::new()
        }
    }
}

pub fn blocks(link: ContentBlock, excerpt: &str, embeds: bool) -> Vec<ContentBlock> {
    let ContentBlock::ResourceLink(found) = &link else {
        return vec![link];
    };
    if excerpt.trim().is_empty() {
        return vec![link];
    }

    let body = format!(
        "Recent transcript of the Atrix session \"{}\":\n\n{excerpt}",
        found.name
    );
    let context = if embeds {
        ContentBlock::Resource(EmbeddedResource::new(
            EmbeddedResourceResource::TextResourceContents(
                TextResourceContents::new(body, found.uri.clone()).mime_type("text/plain"),
            ),
        ))
    } else {
        ContentBlock::from(format!(
            "<context ref=\"{}\">\n{body}\n</context>",
            found.uri
        ))
    };

    vec![link, context]
}

pub fn uri_of(block: &ContentBlock) -> Option<SessionUri> {
    match block {
        ContentBlock::ResourceLink(link) => SessionUri::parse(&link.uri),
        _ => None,
    }
}

fn query(text: &str) -> Option<&str> {
    let (before, typed) = text.rsplit_once('@')?;
    let starts = before.is_empty() || before.ends_with(char::is_whitespace);

    (starts && !typed.contains(char::is_whitespace)).then_some(typed)
}

pub fn take_query(input: &Entity<TextareaState>, window: &mut Window, cx: &mut App) {
    input.update(cx, |input, cx| {
        let text = input.value().to_string();
        let Some(typed) = query(&text) else {
            return;
        };
        let kept = text[..text.len() - typed.len() - 1].to_owned();
        input.set_value(kept, window, cx);
        input.focus(window, cx);
    });
}

pub fn hits(suggest: &Suggest, text: &str, except: Option<&str>, cx: &App) -> Vec<Target> {
    if !suggest.open(text) {
        return Vec::new();
    }
    let (Some(typed), Some(sessions)) = (query(text), cx.try_global::<Sessions>()) else {
        return Vec::new();
    };

    let typed = typed.to_lowercase();
    let mut hits: Vec<Target> = sessions
        .list
        .iter()
        .filter(|target| except.is_none_or(|except| target.uri() != except))
        .filter(|target| {
            [
                target.entry.label(),
                target.remote.name.clone(),
                target.entry.harness.clone(),
            ]
            .iter()
            .any(|field| field.to_lowercase().contains(&typed))
        })
        .cloned()
        .collect();
    hits.sort_by_key(|target| {
        std::cmp::Reverse(
            target
                .entry
                .updated_at
                .as_deref()
                .and_then(|at| at.parse::<jiff::Timestamp>().ok()),
        )
    });
    hits.truncate(SHOWN);

    hits
}

pub fn render<V: 'static>(
    suggest: &Suggest,
    hits: Vec<Target>,
    inset: f32,
    window: &mut Window,
    cx: &mut Context<V>,
    on_pick: fn(&mut V, Target, &mut Window, &mut Context<V>),
) -> Vec<AnyElement> {
    suggest.render(
        "mention",
        hits,
        inset,
        window,
        cx,
        |row, target, palette, cx| {
            row.gap_2()
                .child(agents::avatar(&target.entry.harness, rems(1.25), palette))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(SharedString::from(target.entry.label())),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(palette.muted)
                        .child(SharedString::from(target.remote.name.clone())),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_pick(this, target.clone(), window, cx);
                }))
        },
    )
}

pub fn chip(harness: &str, title: impl Into<SharedString>, palette: &Palette) -> Div {
    h_flex()
        .gap_1p5()
        .text_sm()
        .child(agents::avatar(harness, rems(1.), palette))
        .child(div().max_w(rems(14.)).truncate().child(title.into()))
}
