use std::rc::Rc;

use atrix_client::Agent;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Hsla, StyleRefinement, WeakEntity, Window, div};

use super::channels::Listed;
use super::finder::Picked;
use super::sessions::{Cells, Rows};
use super::upgrade::Upgrade;
use super::{Page, Section, Workspace};
use crate::inbox::Inbox;

pub(super) const DOCKED: usize = 0;
pub(super) const PEEK: usize = 1;
pub(super) const HOME: usize = 2;
pub(super) const RAIL: usize = 3;

#[derive(Clone, PartialEq)]
struct Inputs {
    slot: usize,
    headed: bool,
    surface: Hsla,
    docked: bool,
    width: f32,
    page: Page,
    chatting: bool,
    rows: Rows,
    channels: Listed,
    agents: Rc<Vec<Agent>>,
    upgrade: Option<Upgrade>,
    picked: Picked,
    unread: bool,
    notes: Option<u64>,
    sections: Vec<Section>,
}

pub(super) struct Side {
    workspace: WeakEntity<Workspace>,
    inputs: Option<Inputs>,
    cells: Cells,
}

impl Side {
    fn new(workspace: &Entity<Workspace>) -> Self {
        Self {
            workspace: workspace.downgrade(),
            inputs: None,
            cells: Cells::default(),
        }
    }
}

impl Render for Side {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(Inputs {
            slot,
            headed,
            surface,
            ..
        }) = self.inputs.clone()
        else {
            return div().into_any_element();
        };

        let cells = self.cells.clone();
        self.workspace
            .update(cx, |workspace, cx| {
                workspace.render_side(slot, headed, surface, &cells, window, cx)
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl Workspace {
    pub(super) fn ensure_sides(&mut self, cx: &mut Context<Self>) {
        if !self.sides.is_empty() {
            return;
        }

        let workspace = cx.entity();
        self.sides = (0..=RAIL)
            .map(|_| cx.new(|_| Side::new(&workspace)))
            .collect();
    }

    fn render_side(
        &self,
        slot: usize,
        headed: bool,
        surface: Hsla,
        cells: &Cells,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match slot {
            RAIL => self.render_rail(window, cx),
            _ => self.render_sidebar(slot == HOME, headed, surface, cells, window, cx),
        }
    }

    pub(super) fn side(
        &self,
        slot: usize,
        surface: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let headed = crate::chrome::merged(cx);
        let Some(side) = self.sides.get(slot).cloned() else {
            return self.render_side(slot, headed, surface, &Cells::default(), window, cx);
        };
        let notes = match &self.page {
            Page::Knowledge(knowledge) => Some(knowledge.read(cx).nav_mark(cx)),
            _ => None,
        };
        let inputs = Inputs {
            slot,
            headed,
            surface,
            docked: self.sidebar,
            width: self.sidebar_width,
            page: self.page.clone(),
            chatting: self.chatting(cx),
            rows: self.rows(cx),
            channels: self.channels.listed(),
            agents: self.agents.clone(),
            upgrade: self.upgrade.clone(),
            picked: self.finder.picked(),
            unread: Inbox::unread(cx),
            notes,
            sections: self.sections(cx),
        };
        let changed = side.update(cx, |side, _| {
            let changed = side.inputs.as_ref() != Some(&inputs);
            side.inputs = Some(inputs);
            changed
        });

        // a cached view ignores these inputs, so a change has to draw it uncached
        if changed || self.autoscroll.is_some() {
            side.into_any_element()
        } else {
            side.cached(StyleRefinement::default().size_full())
                .into_any_element()
        }
    }
}
