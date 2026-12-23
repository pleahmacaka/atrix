mod bar;

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, Size, StyledExt, ThemeStyled, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, Context, Entity, EventEmitter, Global, MouseDownEvent, Pixels,
    Point, SharedString, Subscription, Task, Window, anchored, canvas, deferred, div, px, rems,
};

use super::listen::{Dictation, Failure, has_input, inputs};
use super::route;
use crate::compose::working;
use crate::menu::{self, Dropdown};
use crate::motion;
use crate::settings::Settings;
use crate::workspace::MOBILE;

pub use self::bar::Bar;

const POLL: Duration = Duration::from_millis(50);

const LOUD: f32 = 0.12;

const HISTORY: usize = 96;

const PROBE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Present {
    found: Option<bool>,
    inputs: Vec<(String, String)>,
}

impl Global for Present {}

fn watch(cx: &mut App) {
    if MOBILE || cx.has_global::<Present>() {
        return;
    }

    cx.set_global(Present::default());
    cx.spawn(async move |cx| {
        loop {
            if cx.update(|cx| Settings::get(cx).voice && !cx.windows().is_empty()) {
                let found = cx.background_executor().spawn(async { has_input() }).await;
                cx.update(|cx| {
                    if cx.global::<Present>().found != Some(found) {
                        cx.global_mut::<Present>().found = Some(found);
                        list(cx);
                        cx.refresh_windows();
                    }
                });
            }
            cx.background_executor().timer(PROBE).await;
        }
    })
    .detach();
}

fn list(cx: &mut App) {
    let read = cx.background_spawn(async { inputs() });

    cx.spawn(async move |cx| {
        let inputs = read.await;
        cx.update(|cx| cx.default_global::<Present>().inputs = inputs);
    })
    .detach();
}

fn found(cx: &App) -> Option<bool> {
    cx.try_global::<Present>()?.found
}

pub fn present(cx: &App) -> bool {
    found(cx).unwrap_or(false)
}

pub enum MicEvent {
    Send,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Idle,
    Recording,
    Finishing,
}

pub struct Mic {
    input: Entity<TextareaState>,
    dictation: Option<Dictation>,
    anchor: usize,
    written: String,
    lead: bool,
    seen: u64,
    level: f32,
    history: VecDeque<f32>,
    send: bool,
    failed: Option<Failure>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    poll: Task<()>,
    _intercept: Subscription,
}

impl EventEmitter<MicEvent> for Mic {}

impl Mic {
    pub fn new(input: Entity<TextareaState>, cx: &mut Context<Self>) -> Self {
        let mic = cx.entity().downgrade();
        let intercept = cx.intercept_keystrokes(move |event, _, cx| {
            if event.keystroke.key != "escape" || event.keystroke.modifiers.modified() {
                return;
            }
            let handled = mic.update(cx, |this, cx| this.dismiss(cx) || this.stop(cx));
            if handled.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        watch(cx);

        Self {
            input,
            dictation: None,
            anchor: 0,
            written: String::new(),
            lead: false,
            seen: 0,
            level: 0.,
            history: VecDeque::new(),
            send: false,
            failed: None,
            bounds: Rc::default(),
            poll: Task::ready(()),
            _intercept: intercept,
        }
    }

    pub fn error(&self) -> Option<SharedString> {
        self.failed.and_then(Failure::message).map(Into::into)
    }

    fn missing(&self) -> bool {
        self.notice().is_some()
    }

    fn notice(&self) -> Option<(&'static str, &'static str)> {
        self.failed.and_then(Failure::notice)
    }

    fn state(&self) -> State {
        match &self.dictation {
            None => State::Idle,
            Some(dictation) if dictation.stopping() => State::Finishing,
            Some(_) => State::Recording,
        }
    }

    pub fn shown(cx: &App) -> bool {
        let ready = super::selected(cx).is_some() || super::route::remote_ready(cx);
        !MOBILE && Settings::get(cx).voice && ready && present(cx)
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.state() {
            State::Idle => self.start(window, cx),
            State::Recording => {
                self.stop(cx);
            }
            State::Finishing => {}
        }
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let shown = self.missing();
        if shown {
            self.failed = None;
            cx.notify();
        }

        shown
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss(cx) {
            return;
        }
        if found(cx) == Some(false) {
            self.failed = Some(Failure::Microphone);
            cx.notify();
            return;
        }
        let Some(resolve) = route::plan(cx) else {
            self.failed = Some(Failure::Model);
            cx.notify();
            return;
        };

        let input = self.input.read(cx);
        let cursor = input.cursor();
        let before = input.value().get(..cursor).unwrap_or_default().to_owned();
        self.anchor = cursor;
        self.written.clear();
        self.lead = before
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace());
        self.seen = 0;
        self.level = 0.;
        self.failed = None;
        let microphone = Settings::get(cx).microphone.clone();
        self.dictation = Some(Dictation::start(resolve, microphone));
        self.input.update(cx, |input, cx| input.focus(window, cx));
        self.poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let going = this.update_in(cx, |this, window, cx| this.pull(window, cx));
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        });
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.dictation {
            Some(dictation) if !dictation.stopping() => {
                dictation.stop();
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(dictation) = &self.dictation else {
            return false;
        };
        let target = (dictation.level() / LOUD).clamp(0., 1.).sqrt();
        let done = dictation.done();
        let failed = dictation.failed();
        let text = dictation.text(self.seen);
        self.level += (target - self.level) * 0.5;

        if let Some((seen, text)) = text {
            self.seen = seen;
            self.write(&text, window, cx);
        }
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(self.level);

        if done {
            self.failed = failed;
            self.dictation = None;
            self.level = 0.;
            self.history.clear();
            if std::mem::take(&mut self.send) && failed.is_none() {
                cx.emit(MicEvent::Send);
            }
        }
        cx.notify();

        !done
    }

    pub fn active(&self) -> bool {
        self.state() != State::Idle
    }

    fn finish(&mut self, send: bool, cx: &mut Context<Self>) {
        if self.dictation.is_some() {
            self.send |= send;
            self.stop(cx);
            cx.notify();
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dictation.take().is_none() {
            return;
        }

        self.write("", window, cx);
        self.poll = Task::ready(());
        self.send = false;
        self.level = 0.;
        self.history.clear();
        cx.notify();
    }

    fn write(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = match (self.lead, text.is_empty()) {
            (true, false) => format!(" {text}"),
            _ => text.to_owned(),
        };
        let written = std::mem::replace(&mut self.written, text.clone());
        let input = self.input.read(cx);
        let (value, cursor) = (input.value(), input.cursor());
        let found = (value.match_indices(written.as_str()))
            .map(|(at, _)| at)
            .min_by_key(|at| at.abs_diff(self.anchor));

        let (range, text) = match found {
            Some(start) => {
                self.anchor = start;
                (start..start + written.len(), text)
            }
            None => {
                let known = written.chars().count();
                let more = text.chars().skip(known).collect();
                (value.len()..value.len(), more)
            }
        };
        if range.is_empty() && text.is_empty() {
            return;
        }
        let caret = if cursor < range.start {
            cursor
        } else if cursor > range.end {
            cursor - range.len() + text.len()
        } else {
            range.start + text.len()
        };

        self.input.update(cx, |input, cx| {
            input.set_selected_range(range, cx);
            input.replace(text, window, cx);
            input.set_selected_range(caret..caret, cx);
        });
    }
}

impl Render for Mic {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = Self::shown(cx);
        let id = cx.entity_id().as_u64() as usize;
        let options = motion::presence_by(
            SharedString::from(format!("mic-options/{id}")),
            shown.then_some(((), ())),
            window,
            cx,
        );
        let bounds = self.bounds.clone();
        let measure = canvas(move |frame, _, _| bounds.set(Some(frame)), |_, _, _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .size_full();

        h_flex()
            .items_center()
            .child(
                div()
                    .relative()
                    .child(motion::slot(options, |_| {
                        h_flex()
                            .items_center()
                            .child(self.button(id, window, cx))
                            .child(self.options(id, cx))
                            .into_any_element()
                    }))
                    .child(measure),
            )
            .children(self.popover(id, window, cx))
    }
}

impl Mic {
    fn button(&self, id: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let active = self.active();
        let busy = self.state() == State::Finishing;
        let icon = Icon::new(IconName::Mic).size_3p5();

        Button::new(("mic", id))
            .when(active, |button| button.primary())
            .when(!active, |button| button.ghost())
            .small()
            .size_6()
            .p_0()
            .child(working(
                ("mic-busy", id),
                icon,
                busy,
                Size::Small,
                window,
                cx,
            ))
            .rounded_full()
            .disabled(busy)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
            .into_any_element()
    }

    fn options(&self, id: usize, cx: &mut Context<Self>) -> AnyElement {
        let settings = Settings::get(cx);
        let (microphone, wanted) = (settings.microphone.clone(), settings.speech_device.clone());
        let devices: Vec<(String, String)> = route::loads(cx)
            .into_iter()
            .filter(|(_, load)| load.allowed)
            .map(|(remote, _)| (remote.id.to_string(), remote.name))
            .collect();
        let grouped = route::remote_ready(cx) || wanted.is_some();

        Button::new(("mic-options", id))
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::ChevronDown))
            .rounded_full()
            .cursor_pointer()
            .on_hover(|hover, _, cx| {
                if *hover {
                    list(cx);
                }
            })
            .dropdown(Anchor::BottomRight, move |menu, _, cx| {
                let inputs = cx.global::<Present>().inputs.clone();
                let menu = if grouped { menu.label("Input") } else { menu };
                let menu = choices(menu, "System default", &microphone, inputs, |settings| {
                    &mut settings.microphone
                });
                if !grouped {
                    return menu;
                }

                choices(
                    menu.separator().label("Recognition"),
                    "Automatic",
                    &wanted,
                    devices.clone(),
                    |settings| &mut settings.speech_device,
                )
            })
            .into_any_element()
    }

    fn popover(&self, id: usize, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let place = self
            .bounds
            .get()
            .zip(self.notice())
            .map(|(trigger, notice)| {
                (
                    notice,
                    (notice, Point::new(trigger.right(), trigger.top() - px(4.))),
                )
            });
        let phases = motion::presence_by(
            SharedString::from(format!("mic-missing/{id}")),
            place,
            window,
            cx,
        );
        let muted = cx.theme().muted_foreground;

        phases
            .iter()
            .map(|phase| {
                let body = v_flex()
                    .w(rems(17.))
                    .p_3()
                    .gap_1()
                    .popover_style(cx)
                    .child(div().font_semibold().child(phase.value.0.0))
                    .child(div().text_sm().text_color(muted).child(phase.value.0.1))
                    .child(
                        h_flex().justify_end().pt_2().child(
                            Button::new(("mic-missing-ok", id))
                                .small()
                                .primary()
                                .label("Got it")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss(cx);
                                })),
                        ),
                    );
                let trigger = self.bounds.clone();
                let surface = div().occlude().child(body).when(!phase.leaving, |surface| {
                    surface.on_mouse_down_out(cx.listener(
                        move |this, event: &MouseDownEvent, _, cx| {
                            if !trigger
                                .get()
                                .is_some_and(|bounds| bounds.contains(&event.position))
                            {
                                this.dismiss(cx);
                            }
                        },
                    ))
                });

                deferred(
                    anchored()
                        .anchor(Anchor::BottomRight)
                        .position(phase.value.1)
                        .snap_to_window_with_margin(px(8.))
                        .child(motion::show(phase, surface)),
                )
                .with_priority(1)
                .into_any_element()
            })
            .collect()
    }
}

fn choices(
    menu: PopupMenu,
    fallback: &'static str,
    current: &Option<String>,
    entries: Vec<(String, String)>,
    field: fn(&mut Settings) -> &mut Option<String>,
) -> PopupMenu {
    let fallback = (None, SharedString::from(fallback));
    let entries = entries
        .into_iter()
        .map(|(id, name)| (Some(id), SharedString::from(name)));

    std::iter::once(fallback)
        .chain(entries)
        .fold(menu, |menu, (value, name)| {
            let checked = *current == value;
            menu.item(
                menu::item(name)
                    .checked(checked)
                    .on_click(move |_, window, cx| {
                        let value = value.clone();
                        Settings::change(window, cx, |settings| *field(settings) = value);
                    }),
            )
        })
}
