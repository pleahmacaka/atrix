use atrix_client::replica::top;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, SharedString, Window, div, relative, rems};

use super::doc::{ago, author};
use super::page::Page;
use super::store::{self, Doc, Version};
use super::{Knowledge, open_link};
use crate::motion;
use crate::style::Palette;

pub(super) struct History {
    pub key: String,
    pub versions: Vec<Version>,
    pub selected: Option<String>,
}

#[derive(Clone, PartialEq)]
enum Mode {
    Body,
    List,
    Version(String),
}

impl Knowledge {
    pub(super) fn toggle_history(&mut self, cx: &mut Context<Self>) {
        if self.history.take().is_some() {
            cx.notify();
            return;
        }
        self.commit(cx);
        self.flush(cx);
        let (Some(root), Some(doc)) = (self.root.clone(), self.current().cloned()) else {
            return;
        };
        let key = doc.key.clone();
        let loading = cx
            .background_executor()
            .spawn(async move { store::history(&root, &doc) });

        cx.spawn(async move |this, cx| {
            let versions = loading.await;
            let _ = this.update(cx, |this, cx| {
                if this.open.as_deref() == Some(key.as_str()) {
                    this.history = Some(History {
                        key,
                        versions,
                        selected: None,
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pick_version(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if let Some(history) = self.history.as_mut() {
            history.selected = name;
            cx.notify();
        }
    }

    fn revert_to(&mut self, name: &str, cx: &mut Context<Self>) {
        let (Some(root), Some(doc)) = (self.root.clone(), self.current().cloned()) else {
            return;
        };
        let Some(version) = (self.history.as_ref())
            .and_then(|history| history.versions.iter().find(|version| version.name == name))
            .cloned()
        else {
            return;
        };

        match store::revert(&root, &doc, &version, &self.actor()) {
            Ok(saved) => {
                self.page = None;
                self.history = None;
                self.note = None;
                self.replace(saved, cx);
            }
            Err(error) => self.failed(error, cx),
        }
    }

    pub(super) fn render_main(
        &self,
        doc: &Doc,
        page: &Page,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let history = self
            .history
            .as_ref()
            .filter(|history| history.key == doc.key);
        let mode = match history {
            None => Mode::Body,
            Some(History { selected: None, .. }) => Mode::List,
            Some(History {
                selected: Some(name),
                ..
            }) => Mode::Version(name.clone()),
        };
        let shown = motion::presence(
            SharedString::from(format!("kg-main/{}", doc.key)),
            Some(mode),
            window,
            cx,
        );

        motion::band(shown, |mode| match (mode, history) {
            (Mode::List, Some(history)) => self.render_versions(history, palette, window, cx),
            (Mode::Version(name), Some(history)) => {
                match history
                    .versions
                    .iter()
                    .find(|version| &version.name == name)
                {
                    Some(version) => self.render_version(version, palette, cx),
                    None => div().into_any_element(),
                }
            }
            _ => self
                .render_body(doc, page, palette, window, cx)
                .into_any_element(),
        })
    }

    fn render_versions(
        &self,
        history: &History,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if history.versions.is_empty() {
            return div()
                .py_6()
                .text_sm()
                .text_color(palette.muted)
                .child("No history")
                .into_any_element();
        }
        let hover = palette.hover;

        v_flex()
            .w_full()
            .gap_0p5()
            .text_sm()
            .children(history.versions.iter().map(|version| {
                let name = version.name.clone();
                let row =
                    h_flex()
                        .id(SharedString::from(format!("kg-version/{name}")))
                        .h_9()
                        .px_2()
                        .gap_3()
                        .rounded_lg()
                        .child(
                            Icon::new(IconName::RotateCcwClock)
                                .size_3p5()
                                .text_color(palette.muted),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(SharedString::from(ago(&version.at))),
                        )
                        .children(
                            version
                                .doc
                                .updated_by
                                .as_ref()
                                .map(|by| author(by, palette)),
                        )
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick_version(Some(name.clone()), cx)
                        }));

                motion::hovered(
                    SharedString::from(format!("kg-version-hover/{}", version.name)),
                    row,
                    window,
                    cx,
                    move |row, t| row.bg(hover.opacity(t)),
                )
            }))
            .into_any_element()
    }

    fn render_version(
        &self,
        version: &Version,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = version.name.clone();
        let markdown = store::linked_markdown(&version.doc.body, |target| {
            self.resolve(target, top(&version.doc.key))
        });

        v_flex()
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(
                        Button::new("kg-version-back")
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::ArrowLeft))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.pick_version(None, cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(palette.muted)
                            .child(SharedString::from(ago(&version.at))),
                    )
                    .child(
                        Button::new("kg-version-restore")
                            .small()
                            .icon(Icon::new(IconName::Undo2))
                            .label("Restore")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.revert_to(&name, cx))),
                    ),
            )
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .child(SharedString::from(version.doc.title.clone())),
            )
            .child(
                TextView::markdown(
                    SharedString::from(format!("kg-version-body/{}", version.name)),
                    markdown,
                )
                .w_full()
                .text_size(rems(0.875))
                .line_height(relative(1.6))
                .selectable(false)
                .scrollable(false)
                .on_link_click(|url, _, _, cx| open_link(url, cx)),
            )
            .into_any_element()
    }
}
