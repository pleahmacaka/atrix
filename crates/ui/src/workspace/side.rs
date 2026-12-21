use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, Hsla, StyleRefinement, Subscription, WeakEntity, Window, div,
};

use super::sessions::{Cells, key_text};
use super::{Page, Workspace};

pub(super) const DOCKED: usize = 0;
pub(super) const PEEK: usize = 1;
pub(super) const HOME: usize = 2;

#[derive(Clone, PartialEq)]
struct Inputs {
    full: bool,
    headed: bool,
    surface: Hsla,
    selected: Option<String>,
    split: Vec<String>,
}

pub(super) struct Side {
    workspace: WeakEntity<Workspace>,
    inputs: Option<Inputs>,
    cells: Cells,
    _observe: Subscription,
}

impl Side {
    fn new(workspace: &Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        Self {
            workspace: workspace.downgrade(),
            inputs: None,
            cells: Cells::default(),
            _observe: cx.observe(workspace, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for Side {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(Inputs {
            full,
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
                workspace.render_sidebar(full, headed, surface, &cells, window, cx)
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
        self.sides = (0..=HOME)
            .map(|_| cx.new(|cx| Side::new(&workspace, cx)))
            .collect();
    }

    pub(super) fn side(
        &self,
        slot: usize,
        full: bool,
        surface: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let headed = crate::chrome::merged(cx);
        let Some(side) = self.sides.get(slot).cloned() else {
            return self.render_sidebar(full, headed, surface, &Cells::default(), window, cx);
        };
        let selected = match &self.page {
            Page::Chat(chat) => Some(key_text(&chat.read(cx).key())),
            _ => None,
        };
        let inputs = Inputs {
            full,
            headed,
            surface,
            selected,
            split: self.split_keys(cx),
        };
        let (changed, stirred) = side.update(cx, |side, _| {
            let changed = side.inputs.as_ref() != Some(&inputs);
            side.inputs = Some(inputs);
            (changed, side.cells.stirred())
        });

        // a cached view ignores these inputs and redraws every nested row once dirty, so both go uncached
        if changed || stirred || self.autoscroll.is_some() {
            side.into_any_element()
        } else {
            side.cached(StyleRefinement::default().size_full())
                .into_any_element()
        }
    }
}
