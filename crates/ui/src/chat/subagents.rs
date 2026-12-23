use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use agent_client_protocol::v1::schema::ToolCallStatus;
use atrix_client::subagent::{Step, Thread as Disk};
use futures::future::join_all;
use gpui_kit::assets::IconName;
use gpui_kit::base::{Selectable, SelectableText};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, Context, Div, FollowMode, ListAlignment, ListState, SharedString, Task,
    Window, div, list, px, relative, rems,
};

use super::Chat;
use crate::menu::{self, Dropdown};
use crate::style::Palette;
use crate::touch::Touch;
use crate::transcript::{Item, Thread};
use crate::{motion, smooth, spawn};

const POLL: Duration = Duration::from_secs(1);

const AWAIT: Duration = Duration::from_secs(120);

const SHOWN: usize = 3;

const HINT: usize = 80;

const MISSES: u32 = 10;

const RECENT: usize = 8;

const RELAY_HEAD: &str = "Send this message ";

const RELAY_TAIL: &str = ", word for word:\n\n";

const TO_CLAUDE: (&str, &str) = ("to subagent ", " with SendMessage");

const TO_CODEX: (&str, &str) = ("to sub-agent ", " with send_input");

const TO_TITLE: (&str, &str) = ("to your subagent \"", "\"");

pub(super) fn relayed(text: &str) -> Option<(&str, &str)> {
    text.strip_prefix(RELAY_HEAD)?.split_once(RELAY_TAIL)
}

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    Running,
    Done,
    Stopped,
}

#[derive(Clone, PartialEq)]
enum Row {
    User { text: String, via: bool },
    Agent(String),
    Tools(Vec<(String, Mark)>),
}

#[derive(Default)]
struct Watch {
    disk: Option<Disk>,
    misses: u32,
    awaiting: Option<Instant>,
    sent: Vec<String>,
}

pub struct Subagents {
    focus: Option<String>,
    watch: HashMap<String, Watch>,
    rows: Vec<Row>,
    born: HashMap<usize, Instant>,
    list: ListState,
    poll: Option<Task<()>>,
    active: bool,
}

impl Default for Subagents {
    fn default() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(1000.));
        list.set_follow_mode(FollowMode::Tail);

        Self {
            focus: None,
            watch: HashMap::new(),
            rows: Vec::new(),
            born: HashMap::new(),
            list,
            poll: None,
            active: false,
        }
    }
}

impl Chat {
    pub(super) fn focused_thread(&self) -> Option<&Thread> {
        let id = self.subagents.focus.as_ref()?;

        self.transcript.threads.get(id)
    }

    fn disk(&self, id: &str) -> Option<&Disk> {
        self.subagents.watch.get(id)?.disk.as_ref()
    }

    fn awaiting(&self, id: &str) -> bool {
        self.subagents
            .watch
            .get(id)
            .is_some_and(|watch| watch.awaiting.is_some())
    }

    fn searching(&self, id: &str) -> bool {
        self.subagents
            .watch
            .get(id)
            .is_none_or(|watch| watch.misses < MISSES)
    }

    fn thread_running(&self, thread: &Thread) -> bool {
        if self.awaiting(&thread.id) {
            return true;
        }
        match self.disk(&thread.id) {
            Some(disk) => !disk.done,
            None => {
                self.transcript.running
                    && (thread.live && thread.running()
                        || thread.live && thread.background && self.searching(&thread.id))
            }
        }
    }

    fn thread_time(&self, thread: &Thread) -> Option<Duration> {
        let disk = self.disk(&thread.id).and_then(|disk| {
            let started = disk.started.map(Duration::from_secs);
            let since = started.and_then(|at| {
                let started = SystemTime::UNIX_EPOCH + at;
                SystemTime::now().duration_since(started).ok()
            });
            since.or_else(|| disk.seconds.map(Duration::from_secs))
        });
        if self.thread_running(thread) {
            thread.since.map(|since| since.elapsed()).or(disk)
        } else {
            thread.took.or(disk)
        }
    }

    fn agent_of(&self, thread: &Thread) -> Option<String> {
        self.disk(&thread.id)
            .and_then(|disk| disk.agent.clone())
            .or_else(|| thread.agent.clone())
    }

    fn kind_of(&self, thread: &Thread) -> Option<String> {
        thread
            .kind
            .clone()
            .or_else(|| self.disk(&thread.id).and_then(|disk| disk.kind.clone()))
    }

    pub(super) fn open_thread(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.subagents.focus == id {
            return;
        }
        if id.is_some() {
            self.subagents.poll = None;
        }
        self.subagents.focus = id;
        self.subagents.rows.clear();
        self.subagents.born.clear();
        self.subagents.list.reset(0);
        self.threads_changed(cx);
        cx.notify();
    }

    pub(super) fn threads_changed(&mut self, cx: &mut Context<Self>) {
        let running = self.transcript.running;
        if !running {
            self.transcript.threads.finish(Instant::now());
            if self.subagents.active {
                for watch in self.subagents.watch.values_mut() {
                    watch.awaiting = None;
                }
            }
        }
        self.subagents.active = running;
        self.refresh_thread();
        self.poll_threads(cx);
    }

    pub(super) fn forward(&mut self, text: String, cx: &mut Context<Self>) -> String {
        let Some(thread) = self.focused_thread().cloned() else {
            return text;
        };
        if text.is_empty() {
            return text;
        }

        let ((head, tail), name) = match (self.agent_of(&thread), thread.codex) {
            (Some(agent), false) => (TO_CLAUDE, agent),
            (Some(agent), true) => (TO_CODEX, agent),
            (None, _) => (TO_TITLE, thread.title.clone()),
        };
        let watch = self.subagents.watch.entry(thread.id).or_default();
        watch.sent.push(text.clone());
        watch.awaiting = Some(Instant::now());
        self.threads_changed(cx);

        format!("{RELAY_HEAD}{head}{name}{tail}{RELAY_TAIL}{text}")
    }

    pub(super) fn relay_target(&self, order: &str) -> (Option<String>, String) {
        let unwrap = |(head, tail): (&str, &str)| order.strip_prefix(head)?.strip_suffix(tail);
        let agent = unwrap(TO_CLAUDE).or_else(|| unwrap(TO_CODEX));
        let title = unwrap(TO_TITLE);
        let thread = self
            .transcript
            .threads
            .list
            .iter()
            .find(|thread| match agent {
                Some(agent) => self.agent_of(thread).as_deref() == Some(agent),
                None => title == Some(thread.title.as_str()),
            });
        let name = thread
            .map(|thread| thread.title.as_str())
            .filter(|title| !title.is_empty())
            .or(agent)
            .or(title)
            .unwrap_or(order);

        (thread.map(|thread| thread.id.clone()), name.to_owned())
    }

    fn focused(&self, id: &str) -> bool {
        self.subagents.focus.as_deref() == Some(id)
    }

    fn alive(&self, thread: &Thread) -> bool {
        thread.live
            || (self.transcript.tasks.running())
                .any(|task| task.tool.as_deref() == Some(&thread.id))
    }

    fn watched(&self, thread: &Thread, recent: bool) -> bool {
        let open = match self.disk(&thread.id) {
            Some(disk) => !disk.done,
            None => (recent || self.alive(thread)) && self.searching(&thread.id),
        };
        let wanted = open || self.awaiting(&thread.id) || self.focused(&thread.id);

        wanted && (!thread.codex || thread.agent.is_some())
    }

    fn wanted(&self) -> Vec<(String, String, String)> {
        if self.resting {
            return Vec::new();
        }
        let threads = &self.transcript.threads.list;
        let newest = threads.len().saturating_sub(RECENT);

        threads
            .iter()
            .enumerate()
            .filter(|(ix, thread)| self.watched(thread, *ix >= newest))
            .filter_map(|(_, thread)| {
                let key = if thread.codex {
                    thread.agent.clone()?
                } else {
                    thread.id.clone()
                };
                let hint: String = thread.prompt.trim().chars().take(HINT).collect();
                Some((thread.id.clone(), key, hint))
            })
            .collect()
    }

    pub(super) fn poll_threads(&mut self, cx: &mut Context<Self>) {
        if self.subagents.poll.is_some() || self.wanted().is_empty() {
            return;
        }

        self.subagents.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let asked = this.update(cx, |this, cx| {
                    let wanted = this.wanted();
                    if wanted.is_empty() {
                        this.subagents.poll = None;
                        return None;
                    }
                    let remote = this.remote.clone();
                    let entry = this.entry.clone();
                    let focus = this.subagents.focus.clone();
                    Some(spawn(cx, async move {
                        join_all(wanted.into_iter().map(|(id, key, hint)| {
                            let (remote, entry) = (&remote, &entry);
                            let brief = focus.as_ref() != Some(&id);
                            async move { (id, remote.subagent(entry, &key, &hint, brief).await) }
                        }))
                        .await
                    }))
                });
                let Ok(Some(asked)) = asked else {
                    break;
                };
                if let Ok(answers) = asked.await
                    && this
                        .update(cx, |this, cx| this.absorb(answers, cx))
                        .is_err()
                {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }

    fn absorb(
        &mut self,
        answers: Vec<(String, anyhow::Result<Option<Disk>>)>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        let mut ticking = false;
        for (id, found) in answers {
            let found = match found {
                Ok(found) => found,
                Err(error) => {
                    log::debug!("cannot read subagent {id}: {error:#}");
                    continue;
                }
            };
            let watch = self.subagents.watch.entry(id).or_default();
            let restarted = found.as_ref().is_some_and(|disk| !disk.done);
            let expired = watch.awaiting.is_some_and(|since| since.elapsed() > AWAIT);
            if (restarted || expired) && watch.awaiting.take().is_some() {
                changed = true;
            }
            match found {
                Some(mut disk) => {
                    ticking |= !disk.done;
                    if disk.steps.is_empty()
                        && let Some(known) = &watch.disk
                    {
                        disk.steps.clone_from(&known.steps);
                    }
                    if watch.disk.as_ref() != Some(&disk) {
                        watch.disk = Some(disk);
                        changed = true;
                    }
                }
                None => {
                    watch.misses += 1;
                    changed = true;
                }
            }
        }
        if changed {
            self.refresh_thread();
        }
        if changed || ticking {
            cx.notify();
        }
    }

    fn refresh_thread(&mut self) {
        let rows = self
            .focused_thread()
            .map(|thread| self.thread_rows(thread))
            .unwrap_or_default();
        let old = self.subagents.rows.len();
        let same = self
            .subagents
            .rows
            .iter()
            .zip(&rows)
            .take_while(|(was, now)| was == now)
            .count();
        if same == old && same == rows.len() {
            return;
        }

        self.subagents.list.splice(same..old, rows.len() - same);
        if old > 0 {
            let now = Instant::now();
            self.subagents
                .born
                .extend((old..rows.len()).map(|ix| (ix, now)));
        }
        self.subagents
            .born
            .retain(|_, at| at.elapsed() < motion::ENTER);
        self.subagents.rows = rows;
    }

    fn thread_rows(&self, thread: &Thread) -> Vec<Row> {
        let running = self.thread_running(thread);
        let mark = |done: bool| match (done, running) {
            (true, _) => Mark::Done,
            (false, true) => Mark::Running,
            (false, false) => Mark::Stopped,
        };
        let mut rows = Vec::new();

        match self.disk(&thread.id).filter(|disk| !disk.steps.is_empty()) {
            Some(disk) => {
                for step in &disk.steps {
                    match step {
                        Step::User(text) => rows.push(Row::User {
                            text: text.clone(),
                            via: false,
                        }),
                        Step::Relayed(text) => rows.push(Row::User {
                            text: text.clone(),
                            via: true,
                        }),
                        Step::Agent(text) => rows.push(Row::Agent(text.clone())),
                        Step::Tool { title, done, .. } => tool_row(&mut rows, title, mark(*done)),
                    }
                }
            }
            None => {
                if !thread.prompt.is_empty() {
                    rows.push(Row::User {
                        text: thread.prompt.clone(),
                        via: false,
                    });
                }
                for item in &thread.items {
                    match item {
                        Item::Agent { text, .. } => rows.push(Row::Agent(text.clone())),
                        Item::Tool { title, status, .. } => {
                            let done = !matches!(
                                status,
                                ToolCallStatus::Pending | ToolCallStatus::InProgress
                            );
                            tool_row(&mut rows, title, mark(done));
                        }
                        _ => {}
                    }
                }
            }
        }

        let sent = self
            .subagents
            .watch
            .get(&thread.id)
            .map(|watch| watch.sent.as_slice());
        for text in sent.into_iter().flatten() {
            let delivered = rows.iter().any(|row| match row {
                Row::User { text: seen, .. } => seen.contains(text.as_str()),
                _ => false,
            });
            if !delivered {
                rows.push(Row::User {
                    text: text.clone(),
                    via: true,
                });
            }
        }

        rows
    }

    pub(super) fn render_view(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self.focused_thread().map(|thread| thread.id.clone());
        let phases = motion::presence_by("thread-view", Some((focus.clone(), focus)), window, cx);

        motion::stage(phases, |focus| match focus {
            None => self
                .render_transcript(palette, window, cx)
                .into_any_element(),
            Some(id) => self.render_thread(id, palette, window, cx),
        })
        .into_any_element()
    }

    fn render_thread(
        &self,
        id: &str,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(thread) = self.transcript.threads.get(id) else {
            return div().into_any_element();
        };
        let running = self.thread_running(thread);
        let size = rems(0.875 * self.scales.1);

        let bar = h_flex()
            .w_full()
            .max_w(rems(47.))
            .mx_auto()
            .px_4()
            .when(self.back, |bar| bar.pl_4().pr_8())
            .py_2()
            .gap_2()
            .items_center()
            .child(
                Button::new("thread-back")
                    .ghost()
                    .small()
                    .touch()
                    .icon(Icon::new(IconName::ArrowLeft))
                    .label("Main")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.open_thread(None, cx))),
            )
            .child(div().flex_1())
            .children(self.kind_of(thread).map(|kind| {
                div()
                    .flex_none()
                    .text_sm()
                    .text_color(palette.muted)
                    .child(SharedString::from(kind))
            }))
            .child(self.render_state(thread, running, palette, window, cx));

        v_flex()
            .size_full()
            .text_size(size)
            .child(bar)
            .child(
                div().flex_1().min_h_0().relative().child(smooth::scroll(
                    "thread-scroll",
                    self.subagents.list.clone(),
                    list(
                        self.subagents.list.clone(),
                        cx.processor(|this, ix: usize, window, cx| {
                            this.render_thread_row(ix, window, cx)
                        }),
                    )
                    .size_full(),
                    window,
                    cx,
                )),
            )
            .into_any_element()
    }

    fn render_state(
        &self,
        thread: &Thread,
        running: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let time = self.thread_time(thread).map(clock).unwrap_or_default();
        let state = motion::presence(
            SharedString::from(format!("thread-state-{}", thread.id)),
            Some(running),
            window,
            cx,
        );

        h_flex()
            .flex_none()
            .gap_1p5()
            .text_sm()
            .text_color(palette.muted)
            .child(motion::slot(state, |running| {
                if *running {
                    motion::spinner(Size::XSmall, palette.muted, window)
                } else {
                    Icon::new(IconName::CircleCheck)
                        .size_3p5()
                        .text_color(palette.live)
                        .into_any_element()
                }
            }))
            .child(SharedString::from(time))
            .into_any_element()
    }

    fn render_thread_row(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let Some(row) = self.subagents.rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let size = rems(0.8125 * self.scales.1);

        let body = match row {
            Row::User { text, via } => h_flex()
                .justify_end()
                .child(
                    v_flex()
                        .max_w(relative(0.8))
                        .items_end()
                        .gap_1()
                        .when(via, |column| {
                            column.child(
                                h_flex()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(palette.muted)
                                    .child("Via main agent"),
                            )
                        })
                        .child(div().px_3().py_2().rounded_xl().bg(palette.bubble).child(
                            SelectableText::new(("thread-user", ix), SharedString::from(text)),
                        )),
                )
                .into_any_element(),
            Row::Agent(text) => (self.prose(("thread-agent", ix), &text, cx)).into_any_element(),
            Row::Tools(tools) => v_flex()
                .gap_2()
                .children(tools.into_iter().map(|(title, mark)| {
                    h_flex()
                        .gap_2()
                        .pl_2()
                        .text_size(size)
                        .text_color(palette.muted)
                        .child(Icon::new(IconName::Wrench).size_3p5())
                        .child(div().flex_1().min_w_0().truncate().child(title))
                        .child(mark_label(mark, &palette, window))
                }))
                .into_any_element(),
        };

        let row = div()
            .w_full()
            .max_w(rems(47.))
            .mx_auto()
            .px_4()
            .pb_2()
            .when(self.back, |row| row.pl_4().pr_8())
            .when(ix == 0, |row| row.pt_2())
            .child(body);
        let row = h_flex().w_full().justify_center().child(row);

        motion::arrive(row, self.subagents.born.get(&ix).copied(), window, cx).into_any_element()
    }

    pub(super) fn render_tree(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let threads = &self.transcript.threads.list;
        let focus = self.subagents.focus.clone();
        let newest = (0..threads.len()).rev();
        let running: Vec<usize> = newest
            .clone()
            .filter(|&ix| self.thread_running(&threads[ix]))
            .collect();
        let any_running = !running.is_empty();
        let mut shown: Vec<usize> = running.iter().copied().take(SHOWN).collect();
        let focused = newest
            .clone()
            .find(|&ix| focus.as_ref() == Some(&threads[ix].id));
        if let Some(ix) = focused.filter(|ix| !shown.contains(ix)) {
            shown.push(ix);
        }
        shown.sort_unstable();

        let rows = shown
            .iter()
            .map(|&ix| {
                let thread = &threads[ix];
                let time = self.thread_time(thread).map(clock);
                (thread.id.clone(), (thread.id.clone(), title(thread), time))
            })
            .collect();
        let rest: Vec<(String, String)> = newest
            .clone()
            .filter(|ix| any_running && !shown.contains(ix))
            .map(|ix| (threads[ix].id.clone(), title(&threads[ix])))
            .collect();
        let hidden_running = running.iter().filter(|ix| !shown.contains(ix)).count();
        let label = match hidden_running {
            0 => "Finished".to_owned(),
            1 => "1 more".to_owned(),
            count => format!("{count} more"),
        };
        let more = (!rest.is_empty()).then_some(((), (label, rest)));

        let rows: Vec<AnyElement> = motion::presence_list("thread-tree", rows, window, cx)
            .iter()
            .map(|phase| {
                let (id, label, time) = phase.value.clone();
                let selected = focus.as_ref() == Some(&id);
                let open = Button::new(SharedString::from(format!("thread-{id}")))
                    .ghost()
                    .xsmall()
                    .selected(selected)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().max_w(rems(28.)).truncate().child(label))
                            .children(time.map(|time| {
                                div()
                                    .text_color(palette.muted)
                                    .child(SharedString::from(time))
                            })),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = (!selected).then(|| id.clone());
                        this.open_thread(next, cx);
                    }));

                motion::row(phase, branch(open, palette))
            })
            .collect();

        let view = cx.entity().downgrade();
        let more = motion::presence_by("thread-more", more, window, cx);
        let more = motion::band(more, |(label, listed)| {
            let listed = listed.clone();
            let view = view.clone();
            let open = Button::new("thread-more")
                .ghost()
                .xsmall()
                .label(SharedString::from(label.clone()))
                .cursor_pointer()
                .dropdown(Anchor::TopLeft, move |mut menu, _, _| {
                    menu = menu.min_w(px(240.)).max_h(px(360.)).scrollable(true);
                    for (id, label) in &listed {
                        let view = view.clone();
                        let id = id.clone();
                        menu = menu.item(menu::item(label.clone()).on_click(move |_, _, cx| {
                            let _ =
                                view.update(cx, |this, cx| this.open_thread(Some(id.clone()), cx));
                        }));
                    }
                    menu
                });

            branch(open, palette).into_any_element()
        });

        v_flex()
            .w_full()
            .flex_none()
            .pl_6()
            .pr_5()
            .text_sm()
            .children(rows)
            .child(more)
            .into_any_element()
    }
}

fn branch(child: impl IntoElement, palette: &Palette) -> Div {
    h_flex()
        .gap_1()
        .items_center()
        .child(div().text_color(palette.muted).child("└"))
        .child(child)
}

fn tool_row(rows: &mut Vec<Row>, title: &str, mark: Mark) {
    match rows.last_mut() {
        Some(Row::Tools(tools)) => tools.push((title.to_owned(), mark)),
        _ => rows.push(Row::Tools(vec![(title.to_owned(), mark)])),
    }
}

fn title(thread: &Thread) -> String {
    if thread.title.is_empty() {
        "Subagent".to_owned()
    } else {
        thread.title.clone()
    }
}

fn mark_label(mark: Mark, palette: &Palette, window: &Window) -> AnyElement {
    match mark {
        Mark::Running => motion::spinner(Size::XSmall, palette.muted, window),
        Mark::Done => div().into_any_element(),
        Mark::Stopped => div().flex_none().child("Stopped").into_any_element(),
    }
}

fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}
