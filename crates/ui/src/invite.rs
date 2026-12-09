use std::sync::Arc;
use std::time::{Duration, Instant};

use atrix_client::{INVITE_LIFETIME, Remote};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    ClipboardItem, Context, EventEmitter, Image, ImageFormat, IntoElement, Render, SharedString,
    Window, div, img, rems,
};
use qrcode::QrCode;
use qrcode::render::svg;

use crate::spawn;
use crate::style::Palette;

const TICK: Duration = Duration::from_secs(1);
const LINGER: Duration = Duration::from_millis(1500);

const BLUR: &str = r#"<defs><filter id="hide"><feGaussianBlur stdDeviation="14"/></filter></defs><g filter="url(#hide)">"#;

enum Code {
    Loading,
    Live {
        link: String,
        clear: Arc<Image>,
        blurred: Arc<Image>,
        born: Instant,
    },
    Expired,
    Failed,
    Paired,
}

pub struct Paired;

pub struct Invite {
    remote: Remote,
    code: Code,
    sharing: bool,
    copied: bool,
    generation: usize,
}

impl Invite {
    pub fn new(remote: Remote, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.revoke(cx)).detach();
        cx.spawn(async move |this, cx| {
            loop {
                let sharing = cx
                    .background_spawn(async { is_screen_sharing::is_screen_sharing() })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    this.sharing = sharing;
                    if let Code::Live { born, .. } = &this.code {
                        if born.elapsed() >= INVITE_LIFETIME {
                            this.request(cx);
                        } else {
                            this.check(cx);
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(TICK).await;
            }
        })
        .detach();

        let mut invite = Self {
            remote,
            code: Code::Loading,
            sharing: false,
            copied: false,
            generation: 0,
        };
        invite.request(cx);

        invite
    }

    fn request(&mut self, cx: &mut Context<Self>) {
        self.revoke(cx);
        self.generation += 1;
        self.code = Code::Loading;
        self.copied = false;

        let generation = self.generation;
        let remote = self.remote.clone();
        let created = spawn(cx, async move { remote.invite().await });
        cx.spawn(async move |this, cx| {
            let Ok(created) = created.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.code = match created.ok().and_then(live) {
                    Some(code) => code,
                    None => Code::Failed,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn check(&self, cx: &mut Context<Self>) {
        let Code::Live { link, .. } = &self.code else {
            return;
        };
        let generation = self.generation;
        let remote = self.remote.clone();
        let link = link.clone();
        let redeemed = spawn(cx, async move { remote.redeemed(&link).await });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(true)) = redeemed.await else {
                return;
            };
            let paired = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return false;
                }
                this.generation += 1;
                this.code = Code::Paired;
                cx.notify();

                true
            });
            if !matches!(paired, Ok(true)) {
                return;
            }

            cx.background_executor().timer(LINGER).await;
            let _ = this.update(cx, |_, cx| cx.emit(Paired));
        })
        .detach();
    }

    fn expire(&mut self, cx: &mut Context<Self>) {
        self.revoke(cx);
        self.generation += 1;
        self.code = Code::Expired;
        cx.notify();
    }

    fn revoke(&self, cx: &gpui_kit::App) {
        if let Code::Live { link, .. } = &self.code {
            let remote = self.remote.clone();
            let link = link.clone();
            drop(spawn(cx, async move { remote.revoke(&link).await }));
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Code::Live { link, .. } = &self.code {
            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
            self.copied = true;
            cx.notify();
        }
    }
}

impl EventEmitter<Paired> for Invite {}

impl Render for Invite {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let frame = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(rems(13.))
            .rounded_lg();

        let (picture, status) = match &self.code {
            Code::Loading => (
                frame
                    .bg(palette.raised)
                    .child(Spinner::new().color(palette.muted)),
                SharedString::from("Creating a code"),
            ),
            Code::Live {
                clear,
                blurred,
                born,
                ..
            } => {
                let left = INVITE_LIFETIME.saturating_sub(born.elapsed()).as_secs();
                let shown = if self.sharing { blurred } else { clear };
                let picture = frame
                    .p_2()
                    .bg(gpui_kit::white())
                    .child(img(shown.clone()).size(rems(12.)))
                    .when(self.sharing, |frame| {
                        frame.child(
                            h_flex()
                                .absolute()
                                .gap_1p5()
                                .px_3()
                                .py_1p5()
                                .rounded_full()
                                .bg(palette.panel)
                                .text_sm()
                                .text_color(palette.text)
                                .child(Icon::new(IconName::EyeOff).size_4())
                                .child("Hidden while sharing"),
                        )
                    });
                (
                    picture,
                    SharedString::from(format!("Expires in {}:{:02}", left / 60, left % 60)),
                )
            }
            Code::Expired => (
                frame.bg(palette.raised).child(
                    Icon::new(IconName::TimerOff)
                        .size_8()
                        .text_color(palette.muted),
                ),
                SharedString::from("This code no longer works"),
            ),
            Code::Paired => (
                frame.bg(palette.raised).child(
                    Icon::new(IconName::CircleCheck)
                        .size_8()
                        .text_color(palette.live),
                ),
                SharedString::from("Device paired"),
            ),
            Code::Failed => (
                frame.bg(palette.raised).child(
                    Icon::new(IconName::TriangleAlert)
                        .size_8()
                        .text_color(palette.danger),
                ),
                SharedString::from("Cannot create a code. Try again."),
            ),
        };

        let live = matches!(self.code, Code::Live { .. });
        let actions = if live {
            h_flex()
                .gap_2()
                .child(
                    Button::new("invite-copy")
                        .outline()
                        .small()
                        .icon(Icon::new(IconName::Copy))
                        .label(if self.copied { "Copied" } else { "Copy link" })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                )
                .child(
                    Button::new("invite-expire")
                        .outline()
                        .small()
                        .icon(Icon::new(IconName::TimerOff))
                        .label("Expire now")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.expire(cx))),
                )
        } else if matches!(self.code, Code::Paired) {
            h_flex()
        } else {
            h_flex().child(
                Button::new("invite-new")
                    .outline()
                    .small()
                    .icon(Icon::new(IconName::RefreshCw))
                    .label("New code")
                    .disabled(matches!(self.code, Code::Loading))
                    .when(!matches!(self.code, Code::Loading), |button| {
                        button.cursor_pointer()
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.request(cx))),
            )
        };

        v_flex()
            .items_center()
            .gap_4()
            .pb_2()
            .child(
                div()
                    .text_sm()
                    .text_color(palette.muted)
                    .child("Scan this code with Atrix on your phone, or paste the link on another device. Each code works once."),
            )
            .child(picture)
            .child(div().text_sm().text_color(palette.muted).child(status))
            .child(actions)
    }
}

fn live(link: String) -> Option<Code> {
    let svg = QrCode::new(&link)
        .ok()?
        .render::<svg::Color>()
        .min_dimensions(320, 320)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build();
    let open = svg.find("<svg")? + svg[svg.find("<svg")?..].find('>')? + 1;
    let close = svg.rfind("</svg>")?;
    let blurred = format!(
        "{}{BLUR}{}</g>{}",
        &svg[..open],
        &svg[open..close],
        &svg[close..]
    );

    Some(Code::Live {
        link,
        clear: image(svg),
        blurred: image(blurred),
        born: Instant::now(),
    })
}

fn image(svg: String) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
}
