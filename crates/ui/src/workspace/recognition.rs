use gpui_kit::component::button::Button;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, Context, Window};

use super::Workspace;
use super::preferences::{Filter, group, row, value};
use crate::menu::{self, Dropdown};
use crate::motion;
use crate::settings::Settings;
use crate::style::Palette;
use crate::voice::route;

pub(super) const DEVICE: &str = "Recognition device";

pub(super) const SHARE: &str = "Share speech recognition";

impl Workspace {
    pub(super) fn render_recognition(
        &self,
        filter: &Filter,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        route::refresh(cx);
        let loads = route::loads(cx);
        let wanted = Settings::get(cx).speech_device.clone();
        let devices: Vec<(String, String)> = loads
            .iter()
            .filter(|(remote, load)| {
                load.allowed || wanted.as_deref() == Some(&remote.id.to_string())
            })
            .map(|(remote, _)| (remote.id.to_string(), remote.name.clone()))
            .collect();
        let label = match &wanted {
            None => "Automatic".to_owned(),
            Some(id) => (devices.iter())
                .find(|(known, _)| known == id)
                .map_or_else(|| "Unavailable".to_owned(), |(_, name)| name.clone()),
        };
        let picked = wanted
            .is_none()
            .then(|| route::choose(None, &loads).map(|remote| remote.name.clone()))
            .flatten();
        let picked = motion::presence_by(
            "recognition-picked",
            picked.map(|name| (name.clone(), name)),
            window,
            cx,
        );

        let view = cx.entity().downgrade();
        let menu =
            Button::new("recognition-device")
                .small()
                .outline()
                .label(label)
                .dropdown_caret(true)
                .cursor_pointer()
                .dropdown(Anchor::TopRight, move |menu, _, _| {
                    let choices = std::iter::once((None, "Automatic".to_owned())).chain(
                        devices
                            .iter()
                            .map(|(id, name)| (Some(id.clone()), name.clone())),
                    );
                    choices.fold(menu, |menu, (id, name)| {
                        let view = view.clone();
                        let checked = id == wanted;
                        menu.item(menu::item(name).checked(checked).on_click(
                            move |_, window, cx| {
                                let id = id.clone();
                                let _ = view.update(cx, |this, cx| {
                                    this.change(window, cx, |settings| settings.speech_device = id);
                                });
                            },
                        ))
                    })
                });
        let device = row(DEVICE).child(
            h_flex()
                .flex_none()
                .gap_3()
                .items_center()
                .child(motion::slot(picked, |name| {
                    value(palette, name.clone()).into_any_element()
                }))
                .child(menu),
        );

        let installed = crate::voice::selected(cx).is_some();
        let share = row(SHARE).child(
            Switch::new("share-speech")
                .checked(installed && Settings::get(cx).share_speech)
                .disabled(!installed)
                .when(installed, |switch| switch.cursor_pointer())
                .on_click(cx.listener(|this, checked: &bool, window, cx| {
                    this.change(window, cx, |settings| settings.share_speech = *checked);
                })),
        );

        let rows = v_flex()
            .child(self.keep(filter, DEVICE, device, window, cx))
            .child(self.keep(filter, SHARE, share, window, cx));

        group(
            "voice-recognition",
            filter.any(&[DEVICE, SHARE]),
            palette,
            rows,
            window,
            cx,
        )
    }
}
