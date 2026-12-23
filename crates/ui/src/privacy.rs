use std::cell::Cell;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, StyledExt, TITLE_BAR_HEIGHT, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, App, Context, DispatchPhase, Div, Entity, FocusHandle, Focusable,
    Global, Hsla, MouseDownEvent, MouseMoveEvent, ObjectFit, RenderOnce, ScrollEvent, SharedString,
    Subscription, WeakEntity, Window, canvas, div, img, px, rems,
};

use crate::grain::grain;
use crate::settings::Settings;
use crate::style::Palette;
use crate::{chrome, menu, motion};

mod frost;

pub use frost::{Shot, Snapshot};

const POLL: Duration = Duration::from_secs(1);

const IDLE_CHECK: Duration = Duration::from_secs(5);

pub const PIN: usize = 4;

#[derive(Default)]
pub struct Sharing(bool);

impl Global for Sharing {}

pub fn init(cx: &mut App) {
    cx.set_global(Sharing::default());
    if crate::touch::MOBILE {
        return;
    }

    cx.spawn(async move |cx| {
        loop {
            let wanted = cx.update(|cx| Settings::get(cx).share_blur && !cx.windows().is_empty());
            let sharing = wanted
                && cx
                    .background_spawn(async { is_screen_sharing::is_screen_sharing() })
                    .await;
            cx.update(|cx| {
                if cx.global::<Sharing>().0 != sharing {
                    cx.set_global(Sharing(sharing));
                }
            });
            cx.background_executor().timer(POLL).await;
        }
    })
    .detach();
}

pub fn sharing(cx: &App) -> bool {
    cx.try_global::<Sharing>().is_some_and(|sharing| sharing.0)
}

pub fn valid(pin: &str) -> bool {
    pin.len() == PIN && pin.chars().all(|c| c.is_ascii_digit())
}

pub fn hash(pin: &str) -> Option<String> {
    let hashed: PasswordHash = Argon2::default().hash_password(pin.as_bytes()).ok()?;

    Some(hashed.to_string())
}

fn verify(pin: &str, hash: &str) -> bool {
    Argon2::default()
        .verify_password(pin.as_bytes(), hash)
        .is_ok()
}

pub fn digits(typed: &str) -> String {
    typed
        .chars()
        .filter(char::is_ascii_digit)
        .take(PIN)
        .collect()
}

pub fn lock(window: &mut Window, cx: &mut App) {
    if Settings::get(cx).pin.is_none() {
        return;
    }

    window.close_all_dialogs(cx);
    let shots = frost::shots(window, cx);
    cx.spawn(async move |cx| {
        let images = cx
            .background_spawn(async move { frost::develop(shots) })
            .await;
        cx.update(|cx| {
            frost::hang(images, cx);
            Settings::store(cx, |settings| settings.locked = true);
        });
    })
    .detach();
}

struct Activity(Rc<Cell<Instant>>);

impl Default for Activity {
    fn default() -> Self {
        Self(Rc::new(Cell::new(Instant::now())))
    }
}

impl Global for Activity {}

pub struct Lock {
    titled: bool,
    field: Entity<InputState>,
    last: Rc<Cell<Instant>>,
    wrong: bool,
    checking: bool,
    shake: usize,
    previous: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl Lock {
    pub fn new(titled: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| menu::field("PIN", window, cx).masked(true));
        let last = cx.default_global::<Activity>().0.clone();
        let subscriptions = vec![
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if let InputEvent::Change | InputEvent::PressEnter { .. } = event {
                    this.attempt(window, cx);
                }
            }),
            cx.observe_keystrokes(|this, _, _, _| this.last.set(Instant::now())),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(IDLE_CHECK).await;
                if this
                    .update_in(cx, |this, window, cx| this.check(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        Self {
            titled,
            field,
            last,
            wrong: false,
            checking: false,
            shake: 0,
            previous: None,
            _subscriptions: subscriptions,
        }
    }

    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = Settings::get(cx);
        let Some(minutes) = settings.lock_minutes else {
            return;
        };
        if settings.locked || settings.pin.is_none() {
            return;
        }

        if self.last.get().elapsed() >= Duration::from_secs(u64::from(minutes) * 60) {
            lock(window, cx);
        }
    }

    fn attempt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        let typed = self.field.read(cx).value();
        let pin = digits(&typed);
        if pin != typed.as_ref() {
            self.field
                .update(cx, |field, cx| field.set_value(pin, window, cx));
            return;
        }
        if pin.len() < PIN {
            if !pin.is_empty() && self.wrong {
                self.wrong = false;
            }
            cx.notify();
            return;
        }

        self.checking = true;
        let hash = Settings::get(cx).pin.clone();
        let checked =
            cx.background_spawn(async move { hash.is_some_and(|hash| verify(&pin, &hash)) });
        cx.spawn_in(window, async move |this, cx| {
            let opened = checked.await;
            let _ = this.update_in(cx, |this, window, cx| this.settle(opened, window, cx));
        })
        .detach();
        cx.notify();
    }

    fn settle(&mut self, opened: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.checking = false;
        self.field
            .update(cx, |field, cx| field.set_value("", window, cx));
        self.wrong = !opened;
        if !opened {
            self.shake = self.shake.wrapping_add(1);
        }
        if opened {
            Settings::store(cx, |settings| settings.locked = false);
            self.last.set(Instant::now());
        }
        cx.notify();
    }

    fn press(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        let mut next = digits(&self.field.read(cx).value());
        match key {
            Key::Digit(digit) if next.len() < PIN => next.push(char::from(b'0' + digit)),
            Key::Back if !next.is_empty() => {
                next.pop();
            }
            _ => return,
        }
        self.field.update(cx, |field, cx| {
            field.set_value(next, window, cx);
            field.focus(window, cx);
        });
        self.attempt(window, cx);
    }

    fn track(&self) -> impl IntoElement + use<> {
        let last = self.last.clone();

        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moved = last.clone();
                window.on_mouse_event(move |_: &MouseMoveEvent, phase, _, _| {
                    if phase == DispatchPhase::Capture {
                        moved.set(Instant::now());
                    }
                });
                let pressed = last.clone();
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
                    if phase == DispatchPhase::Capture {
                        pressed.set(Instant::now());
                    }
                });
                let scrolled = last.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, _| {
                    if phase == DispatchPhase::Capture {
                        scrolled.set(Instant::now());
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}

impl Render for Lock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let locked = Settings::get(cx).locked;
        if locked {
            let handle = self.field.focus_handle(cx);
            if !handle.is_focused(window) {
                self.previous = self.previous.take().or_else(|| window.focused(cx));
                handle.focus(window, cx);
            }
        } else if let Some(previous) = self.previous.take() {
            previous.focus(window, cx);
        }

        let shown = motion::presence("lock", locked.then_some(()), window, cx);
        let wrong = motion::presence(
            "lock-wrong",
            (locked && self.wrong).then_some(()),
            window,
            cx,
        );
        let solid = Hsla {
            a: 1.,
            ..palette.panel
        };
        let top = if self.titled || !chrome::merged(cx) {
            TITLE_BAR_HEIGHT
        } else {
            px(0.)
        };
        let height = window.viewport_size().height;
        let frost = frost::of(window, cx).map(|image| {
            img(image)
                .absolute()
                .top(-top)
                .left_0()
                .w_full()
                .h(height)
                .object_fit(ObjectFit::Fill)
        });
        let danger = palette.danger;
        let field = &self.field;
        let view = cx.entity().downgrade();
        let typed = digits(&self.field.read(cx).value()).len();
        let shaking = locked && self.wrong;
        let shake = self.shake;
        let bare = !self.titled && chrome::merged(cx);
        let strip = (bare && !shown.is_empty()).then(|| {
            h_flex()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(chrome::LIP + 1. + chrome::ROW))
                .pt(px(chrome::LIP + 1.))
                .pr(px(10.))
                .justify_end()
                .child(chrome::controls(window, cx))
        });

        div()
            .absolute()
            .top(top)
            .left_0()
            .right_0()
            .bottom_0()
            .child(self.track())
            .children(shown.last().map(|phase| {
                let level = phase.level;
                let dots = dots(typed, &palette).with_animation(
                    ("lock-shake", if shaking { shake } else { 0 }),
                    Animation::new(Duration::from_millis(420)),
                    move |dots, t| {
                        let offset = if shaking {
                            (t * 3. * TAU).sin() * 10. * (1. - t)
                        } else {
                            0.
                        };
                        dots.relative().left(px(offset))
                    },
                );

                div()
                    .id("lock-cover")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .bg(solid)
                    .opacity(level)
                    .children(frost)
                    .child(div().absolute().inset_0().bg(solid.opacity(0.45)))
                    .child(grain(0.12))
                    .children(strip.map(chrome::drag))
                    .child(
                        v_flex()
                            .relative()
                            .items_center()
                            .gap_5()
                            .px_7()
                            .py_6()
                            .rounded_2xl()
                            .border_1()
                            .border_color(palette.border)
                            .bg(palette.panel)
                            .shadow_lg()
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size(px(1.))
                                    .overflow_hidden()
                                    .opacity(0.)
                                    .child(menu::input(field, window, cx, |input| input)),
                            )
                            .child(
                                div()
                                    .size_11()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_2xl()
                                    .border_1()
                                    .border_color(palette.border)
                                    .bg(palette.raised)
                                    .child(
                                        Icon::new(IconName::Lock)
                                            .size_5()
                                            .text_color(palette.muted),
                                    ),
                            )
                            .child(dots)
                            .child(keypad(view))
                            .child(div().h(rems(1.25)).child(motion::band(wrong, |_| {
                                div()
                                    .text_sm()
                                    .text_color(danger)
                                    .child(SharedString::from("Wrong PIN. Enter it again."))
                                    .into_any_element()
                            }))),
                    )
            }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Digit(u8),
    Back,
    Empty,
}

impl Key {
    fn slot(self) -> usize {
        match self {
            Key::Digit(digit) => digit as usize,
            Key::Back => 10,
            Key::Empty => 11,
        }
    }
}

const KEYPAD: [[Key; 3]; 4] = [
    [Key::Digit(1), Key::Digit(2), Key::Digit(3)],
    [Key::Digit(4), Key::Digit(5), Key::Digit(6)],
    [Key::Digit(7), Key::Digit(8), Key::Digit(9)],
    [Key::Empty, Key::Digit(0), Key::Back],
];

#[derive(IntoElement)]
struct KeyButton {
    key: Key,
    lock: WeakEntity<Lock>,
}

impl RenderOnce for KeyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let key = self.key;
        let content = match key {
            Key::Digit(digit) => SharedString::from(digit.to_string()).into_any_element(),
            Key::Back => Icon::new(IconName::Delete).size_5().into_any_element(),
            Key::Empty => return div().size(rems(3.75)).into_any_element(),
        };
        let (hovered, track) = motion::hovering(("lock-key-hover", key.slot()), window, cx);
        let lock = self.lock;
        let button = div()
            .id(("lock-key", key.slot()))
            .relative()
            .size(rems(3.75))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(palette.border)
            .bg(palette.raised)
            .text_color(palette.text)
            .text_xl()
            .font_medium()
            .cursor_pointer()
            .on_hover(track)
            .on_click(move |_, window, cx| {
                let _ = lock.update(cx, |lock, cx| lock.press(key, window, cx));
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .bg(palette.hover)
                    .with_spring(
                        ("lock-key-hover", key.slot()),
                        motion::spring(hovered),
                        |glow, phase| glow.opacity(phase.0.clamp(0., 1.)),
                    ),
            )
            .child(content);
        let raised = palette.raised;
        let pressed = palette.bubble;

        motion::pressed(
            ("lock-key-press", key.slot()),
            button,
            window,
            cx,
            move |button, phase| {
                let level = phase.clamp(0., 1.);

                button
                    .bg(motion::mix(raised, pressed, level))
                    .top(px(1.5 * level))
            },
        )
        .into_any_element()
    }
}

fn keypad(view: WeakEntity<Lock>) -> Div {
    v_flex()
        .gap_3()
        .children(KEYPAD.into_iter().map(move |row| {
            let view = view.clone();

            h_flex()
                .gap_3()
                .children(row.into_iter().map(move |key| KeyButton {
                    key,
                    lock: view.clone(),
                }))
        }))
}

fn dots(typed: usize, palette: &Palette) -> Div {
    let border = palette.border;
    let text = palette.text;

    h_flex()
        .items_center()
        .gap_3()
        .children((0..PIN).map(move |index| {
            div()
                .size(rems(0.875))
                .rounded_full()
                .border_1()
                .with_spring(
                    ("lock-dot", index),
                    motion::spring(index < typed),
                    move |dot, phase| {
                        let level = phase.0.clamp(0., 1.);

                        dot.border_color(motion::mix(border, text, level))
                            .bg(text.opacity(level))
                    },
                )
        }))
}
