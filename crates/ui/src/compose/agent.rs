use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, Context, SharedString, Window, px};

use super::{Compose, Harnesses};
use crate::agents;
use crate::menu::Dropdown;
use crate::motion;
use crate::style::Palette;

#[derive(Clone, PartialEq)]
enum Glyph {
    Loading,
    Logo(SharedString),
    Named(IconName),
}

impl Compose {
    pub(super) fn agent_picker(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let list = match &self.harnesses {
            Harnesses::Ready(list) => self.allowed(list),
            _ => Vec::new(),
        };
        let (glyph, name) = match (&self.harnesses, &self.harness) {
            (Harnesses::Loading, _) => (Glyph::Loading, "Loading agents".to_owned()),
            (Harnesses::Failed, _) => (Glyph::Named(IconName::Unplug), "No connection".to_owned()),
            (_, Some(harness)) => (
                crate::assets::logo(harness)
                    .map_or(Glyph::Named(IconName::Bot), |path| Glyph::Logo(path.into())),
                agents::name(harness),
            ),
            (_, None) => (
                Glyph::Named(IconName::BotOff),
                "No agent installed".to_owned(),
            ),
        };
        let muted = Palette::of(cx).muted;
        let shown = motion::presence("agent-glyph", Some(glyph), window, cx);
        let view = cx.entity().downgrade();
        let current = self.harness.clone();

        Button::new("agent")
            .ghost()
            .rounded_full()
            .size_8()
            .p_0()
            .child(motion::slot(shown, move |glyph| match glyph {
                Glyph::Loading => Spinner::new().color(muted).into_any_element(),
                Glyph::Logo(path) => Icon::empty().path(path.clone()).size_4().into_any_element(),
                Glyph::Named(icon) => Icon::new(*icon).size_4().into_any_element(),
            }))
            .tooltip(name)
            .disabled(list.is_empty())
            .cursor_pointer()
            .dropdown(Anchor::BottomLeft, move |mut menu, _, _| {
                menu = menu.min_w(px(200.));
                for harness in &list {
                    let view = view.clone();
                    let picked = harness.clone();
                    let item = PopupMenuItem::new(agents::name(harness))
                        .checked(current.as_ref() == Some(harness))
                        .on_click(move |_, _, cx| {
                            let picked = picked.clone();
                            let _ = view.update(cx, |this, cx| this.pick_harness(Some(picked), cx));
                        });
                    let item = match crate::assets::logo(harness) {
                        Some(path) => item.icon(Icon::empty().path(path)),
                        None => item,
                    };
                    menu = menu.item(item);
                }
                menu
            })
    }
}
