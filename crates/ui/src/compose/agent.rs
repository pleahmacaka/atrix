use std::collections::BTreeMap;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, Size};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, Context, SharedString, Window, px};

use super::{Compose, Harnesses};
use crate::agents;
use crate::menu::{self, Dropdown};
use crate::motion;
use crate::options::{self, Offered};
use crate::settings::Settings;
use crate::style::Palette;

#[derive(Clone, PartialEq)]
enum Glyph {
    Loading,
    Logo(SharedString),
    Named(IconName),
}

pub(super) struct Offer {
    harness: String,
    chosen: BTreeMap<(String, String), String>,
    options: Offered,
}

impl Compose {
    pub(super) fn options(&self, cx: &Context<Self>) -> Offered {
        let Some(harness) = &self.harness else {
            return Offered::default();
        };
        let mut offer = self.offer.borrow_mut();
        if let Some(offer) = offer
            .as_ref()
            .filter(|offer| offer.harness == *harness && offer.chosen == self.chosen)
        {
            return offer.options.clone();
        }

        let mut options = Settings::get(cx)
            .options
            .get(harness)
            .cloned()
            .unwrap_or_default();
        for (option, value) in Settings::defaults(harness, cx) {
            options::choose(&mut options, &option, &value);
        }
        for ((owner, option), value) in &self.chosen {
            if owner == harness {
                options::choose(&mut options, option, value);
            }
        }
        let options = Arc::new(options);
        *offer = Some(Offer {
            harness: harness.clone(),
            chosen: self.chosen.clone(),
            options: options.clone(),
        });

        options
    }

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
            .child(motion::slot(shown, |glyph| match glyph {
                Glyph::Loading => motion::spinner(Size::Medium, muted, window),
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
                    let item = menu::item(agents::name(harness))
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
