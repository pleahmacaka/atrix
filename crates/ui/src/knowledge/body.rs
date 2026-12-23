use atrix_client::replica::top;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Escape;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, Hsla, Rems, SharedString, Window, anchored, canvas,
    deferred, div, px, relative, rems,
};

use super::blocks::{self, Block, Lead};
use super::doc::{BODY, LINE, fingerprint};
use super::page::Page;
use super::store::Doc;
use super::{Knowledge, open_link, toc};
use crate::style::Palette;
use crate::{motion, smooth};

const GUTTER: f32 = 1.5;

type Toggle = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

fn metrics(level: usize) -> (f32, f32) {
    match level {
        1 => (1.8, 1.25),
        2 => (4. / 3., 1.35),
        3 => (17. / 15., 1.35),
        4 => (1., 1.35),
        5 => (14. / 15., 1.35),
        _ => (13. / 15., 1.35),
    }
}

#[derive(Clone)]
struct Shape {
    lead: Option<Lead>,
    size: Rems,
    line: f32,
    height: Rems,
}

impl Shape {
    fn of(lead: Option<Lead>) -> Self {
        let (scale, line) = match &lead {
            Some(Lead::Heading(level)) => metrics(*level),
            _ => (1., LINE),
        };

        Self {
            lead,
            size: rems(BODY * scale),
            line,
            height: rems(BODY * scale * line),
        }
    }

    fn heading(&self) -> bool {
        matches!(self.lead, Some(Lead::Heading(_)))
    }

    fn depth(&self) -> usize {
        match &self.lead {
            Some(Lead::Bullet(depth) | Lead::Task(depth, _) | Lead::Ordered(depth, _)) => *depth,
            _ => 0,
        }
    }
}

#[derive(IntoElement)]
struct Gutter {
    id: u64,
    lead: Lead,
    height: Rems,
    muted: Hsla,
    toggle: Option<Toggle>,
}

impl RenderOnce for Gutter {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let mark = match &self.lead {
            Lead::Bullet(_) => div().text_color(self.muted).child("•").into_any_element(),
            Lead::Ordered(_, label) => div()
                .text_color(self.muted)
                .child(SharedString::from(label.clone()))
                .into_any_element(),
            Lead::Task(_, done) => {
                let icon = if *done {
                    IconName::SquareCheck
                } else {
                    IconName::Square
                };
                let toggle = self.toggle.clone();
                div()
                    .id(SharedString::from(format!("kg-task/{}", self.id)))
                    .cursor_pointer()
                    .child(Icon::new(icon).size_3p5().text_color(self.muted))
                    .on_mouse_down(gpui_kit::MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        if let Some(toggle) = toggle.as_ref() {
                            toggle(window, cx);
                        }
                    })
                    .into_any_element()
            }
            Lead::Heading(_) | Lead::Quote => div().into_any_element(),
        };

        h_flex()
            .flex_none()
            .w(rems(GUTTER))
            .h(self.height)
            .justify_center()
            .child(mark)
    }
}

impl Knowledge {
    pub(super) fn render_body(
        &self,
        doc: &Doc,
        page: &Page,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let blocks: Vec<(u64, (Block, bool))> = page
            .body
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                let loose = index > 0 && page.body.blocks[index - 1].gap.contains("\n\n");
                (block.id, (block.clone(), loose))
            })
            .collect();
        let phases = motion::presence_list(
            SharedString::from(format!("kg-blocks/{}", doc.key)),
            blocks,
            window,
            cx,
        );

        v_flex()
            .w_full()
            .text_size(rems(BODY))
            .children(phases.iter().map(|phase| {
                let (block, loose) = &phase.value;
                let gap = if *loose { rems(0.75) } else { rems(0.25) };
                let element = self.render_block(doc, page, block, palette, window, cx);
                motion::row(phase, div().w_full().pt(gap).child(element))
            }))
            .child(
                div()
                    .id("kg-body-end")
                    .w_full()
                    .h(rems(4.))
                    .cursor_text()
                    .on_click(cx.listener(|this, _, window, cx| this.append_block(window, cx))),
            )
    }

    fn toggle_task(&mut self, id: u64, cx: &mut Context<Self>) {
        if self
            .page
            .as_ref()
            .is_some_and(|page| self.archived(&page.key))
        {
            return;
        }
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let flip = |text: &mut String| {
            let Some((len, Lead::Task(_, done))) = blocks::lead(text) else {
                return;
            };
            let at = len - 3;
            text.replace_range(at..at + 1, if done { " " } else { "x" });
        };
        if page.active == Some(id) {
            flip(&mut page.lead);
        } else if let Some(index) = page.body.index(id) {
            flip(&mut page.body.blocks[index].text);
        }
        self.touch(cx);
        cx.notify();
    }

    fn render_block(
        &self,
        doc: &Doc,
        page: &Page,
        block: &Block,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = block.id;
        let active = page.active == Some(id);
        let (cut, lead) = if active {
            (0, blocks::lead(&page.lead).map(|(_, lead)| lead))
        } else {
            blocks::lead(&block.text).map_or((0, None), |(cut, lead)| (cut, Some(lead)))
        };
        let shape = Shape::of(lead);
        let content = block.text[cut..].to_owned();
        let phases = motion::presence(
            SharedString::from(format!("kg-block-mode/{}/{id}", doc.key)),
            Some(active),
            window,
            cx,
        );
        let view = cx.entity().downgrade();
        let toggle: Toggle = std::rc::Rc::new(move |_, cx| {
            let _ = view.update(cx, |this, cx| this.toggle_task(id, cx));
        });

        motion::blend(phases, |editing| {
            let inner = if *editing && active {
                self.render_editor(page, id, &shape, palette, window, cx)
            } else {
                self.render_read(page, id, &content, &shape, window, cx)
            };
            let row = h_flex()
                .w_full()
                .items_start()
                .pl(rems(GUTTER * shape.depth() as f32))
                .children(
                    shape
                        .lead
                        .clone()
                        .filter(|lead| !matches!(lead, Lead::Heading(_) | Lead::Quote))
                        .map(|lead| Gutter {
                            id,
                            lead,
                            height: shape.height,
                            muted: palette.muted,
                            toggle: Some(toggle.clone()),
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(matches!(shape.lead, Some(Lead::Quote)), |quote| {
                            quote.border_l_2().border_color(palette.border).pl_3()
                        })
                        .when(shape.heading(), |heading| {
                            heading.font_weight(FontWeight::SEMIBOLD)
                        })
                        .child(inner),
                );

            div()
                .relative()
                .w_full()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(-4.))
                        .right(px(-4.))
                        .child(motion::highlight(
                            SharedString::from(format!("kg-block-lit/{id}")),
                            *editing,
                            palette.hover.opacity(0.5),
                        )),
                )
                .child(row)
                .into_any_element()
        })
        .into_any_element()
    }

    fn render_editor(
        &self,
        page: &Page,
        id: u64,
        shape: &Shape,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let here = top(&page.key).to_owned();
        let targets = page.editor.read(cx).wiki_targets();
        let labels = (targets.into_iter())
            .filter_map(|target| {
                let (_, title) = self.resolve(&target, &here)?;
                Some((target, title))
            })
            .collect();
        page.editor
            .update(cx, |editor, _| editor.set_labels(labels));
        let reveal = page.reveal.clone();
        let scroll = smooth::smooth(
            SharedString::from(format!("kg-doc-scroll/{}", page.key)),
            window,
            cx,
        );

        div()
            .relative()
            .child(
                canvas(
                    move |bounds, _, _| {
                        if reveal.replace(false) {
                            scroll.reveal_bounds(bounds, px(48.));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .capture_action(cx.listener(Self::split_block))
            .capture_action(cx.listener(Self::join_block))
            .capture_action(cx.listener(Self::step_up))
            .capture_action(cx.listener(Self::step_down))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.suggest_close(cx) {
                    cx.stop_propagation();
                    return;
                }
                this.commit(cx);
                window.blur(cx);
                cx.stop_propagation();
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.commit(cx)))
            .child(
                div()
                    .id(SharedString::from(format!("kg-block-edit/{id}")))
                    .w_full()
                    .text_size(shape.size)
                    .line_height(relative(shape.line))
                    .when(shape.heading(), |area| {
                        area.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(page.editor.clone()),
            )
            .child(
                div().absolute().top_full().left_0().child(
                    deferred(anchored().child(self.render_suggest(page, palette, window, cx)))
                        .with_priority(1),
                ),
            )
            .into_any_element()
    }

    fn render_read(
        &self,
        page: &Page,
        id: u64,
        content: &str,
        shape: &Shape,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scroll = smooth::smooth(
            SharedString::from(format!("kg-doc-scroll/{}", page.key)),
            window,
            cx,
        );
        let shown: AnyElement = if content.trim().is_empty() {
            div().h(shape.height).into_any_element()
        } else {
            let markdown = self.markdown(content, top(&page.key));
            TextView::markdown(
                SharedString::from(format!(
                    "kg-block/{}/{id}/{:x}",
                    page.key,
                    fingerprint(content)
                )),
                markdown,
            )
            .w_full()
            .text_size(shape.size)
            .line_height(relative(shape.line))
            .selectable(false)
            .scrollable(false)
            .on_link_click(|url, _, _, cx| open_link(url, cx))
            .into_any_element()
        };

        div()
            .id(SharedString::from(format!("kg-block-hit/{id}")))
            .w_full()
            .relative()
            .when(shape.heading(), |hit| {
                hit.child(toc::anchor(page, id, scroll))
            })
            .cursor_text()
            .child(shown)
            .on_click(
                cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                    this.activate(id, None, window, cx);
                    if let Some(page) = this.page.as_ref() {
                        page.editor
                            .update(cx, |editor, _| editor.aim(event.position()));
                    }
                }),
            )
            .into_any_element()
    }
}
