use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use atrix_client::{SessionEntry, find_all};
use futures::future::{AbortHandle, abortable};
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Entity, FontWeight, HighlightStyle, SharedString, StyledText,
    Subscription, UniformListScrollHandle, WeakEntity, Window, div, hsla, px, rems,
};

use super::devices::{Listing, Listings};
use super::page_title;
use super::roll::roll;
use super::sessions::{key_text, live_icon, recency};
use super::sidebar::nav_item;
use super::{Page, Workspace, back_button, header, line};
use crate::menu::Dropdown;
use crate::style::Palette;
use crate::{agents, menu, motion, smooth};

const DEBOUNCE: Duration = Duration::from_millis(250);

const SHOWN: usize = 200;

const ROW: f32 = 2.75;

const TEXT: f32 = 1.25;

const LEAD: f32 = 0.25;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Since {
    Any,
    Day,
    Week,
    Month,
}

impl Since {
    const ALL: [Self; 4] = [Self::Any, Self::Day, Self::Week, Self::Month];

    const fn label(self) -> &'static str {
        match self {
            Self::Any => "Any time",
            Self::Day => "Past day",
            Self::Week => "Past 7 days",
            Self::Month => "Past 30 days",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::Any => IconName::Infinity,
            Self::Day => IconName::Clock,
            Self::Week => IconName::CalendarDays,
            Self::Month => IconName::Calendar,
        }
    }

    const fn hours(self) -> Option<i64> {
        match self {
            Self::Any => None,
            Self::Day => Some(24),
            Self::Week => Some(7 * 24),
            Self::Month => Some(30 * 24),
        }
    }
}

pub(super) type Picked = (Option<usize>, Option<String>, Since);

type Cached<K, T> = RefCell<Option<(K, Rc<Vec<T>>)>>;

pub(super) struct Finder {
    input: Entity<InputState>,
    pub(super) device: Option<usize>,
    harness: Option<String>,
    since: Since,
    query: String,
    hits: HashMap<String, HashMap<String, SharedString>>,
    searches: Vec<AbortHandle>,
    pending: usize,
    serial: usize,
    landed: usize,
    found: Cached<(String, usize, Picked, Listings), Found>,
    scroll: UniformListScrollHandle,
}

impl Finder {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> (Self, Subscription) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, _, cx| {
            if let InputEvent::Change = event {
                this.query_changed(cx);
            }
        });
        let finder = Self {
            input,
            device: None,
            harness: None,
            since: Since::Any,
            query: String::new(),
            hits: HashMap::new(),
            searches: Vec::new(),
            pending: 0,
            serial: 0,
            landed: 0,
            found: RefCell::new(None),
            scroll: UniformListScrollHandle::new(),
        };

        (finder, subscription)
    }

    pub(super) fn picked(&self) -> Picked {
        (self.device, self.harness.clone(), self.since)
    }
}

struct Found {
    key: SharedString,
    device: usize,
    entry: SessionEntry,
    snippet: Option<SharedString>,
}

impl Workspace {
    pub(super) fn open_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Page::Search, cx);
        let input = self.finder.input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |input, cx| input.focus(window, cx));
        });
    }

    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.finder.input.read(cx).value().trim().to_owned();
        if query == self.finder.query {
            return;
        }

        self.finder.query.clone_from(&query);
        self.finder.serial += 1;
        self.finder.pending = 0;
        for search in self.finder.searches.drain(..) {
            search.abort();
        }
        cx.notify();
        if query.is_empty() {
            self.finder.hits.clear();
            return;
        }

        let serial = self.finder.serial;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                if this.finder.serial == serial {
                    this.search_devices(&query, serial, cx);
                }
            });
        })
        .detach();
    }

    fn search_devices(&mut self, query: &str, serial: usize, cx: &mut Context<Self>) {
        let mut stale = std::mem::take(&mut self.finder.hits);
        for (index, device) in self.devices.iter().enumerate() {
            if !matches!(device.listing, Listing::Ready(_)) || !self.visible(index) {
                continue;
            }

            let remote = device.remote.clone();
            let id = remote.id.to_string();
            if let Some(hits) = stale.remove(&id) {
                self.finder.hits.insert(id.clone(), hits);
            }
            let query = query.to_owned();
            let (search, running) = abortable(async move { remote.search(&query).await });
            let found = crate::spawn(cx, search);
            self.finder.searches.push(running);
            self.finder.pending += 1;
            cx.spawn(async move |this, cx| {
                let hits = found.await;
                let _ = this.update(cx, |this, cx| {
                    if this.finder.serial != serial {
                        return;
                    }
                    this.finder.pending = this.finder.pending.saturating_sub(1);
                    this.finder.landed += 1;
                    this.finder.hits.remove(&id);
                    match hits {
                        Ok(Ok(Ok(hits))) => {
                            let hits = hits.into_iter().map(|hit| {
                                let key = key_text(&(id.clone(), hit.harness, hit.id));
                                (key, hit.snippet.into())
                            });
                            this.finder.hits.insert(id.clone(), hits.collect());
                        }
                        Ok(Ok(Err(error))) => log::warn!("cannot search a device: {error:#}"),
                        Ok(Err(_)) | Err(_) => {}
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn found(&self) -> Rc<Vec<Found>> {
        let finder = &self.finder;
        let key = (
            finder.query.clone(),
            finder.serial + finder.landed,
            finder.picked(),
            self.listings(),
        );
        let mut cache = finder.found.borrow_mut();
        if let Some((known, found)) = cache.as_ref()
            && *known == key
        {
            return found.clone();
        }

        let now = jiff::Timestamp::now();
        let mut found = Vec::new();

        for (index, device) in self.devices.iter().enumerate() {
            let Listing::Ready(sessions) = &device.listing else {
                continue;
            };
            if !self.visible(index) || finder.device.is_some_and(|only| only != index) {
                continue;
            }

            let id = device.remote.id.to_string();
            let hits = finder.hits.get(&id);
            for entry in sessions.iter() {
                if finder
                    .harness
                    .as_ref()
                    .is_some_and(|harness| *harness != entry.harness)
                {
                    continue;
                }
                if let Some(hours) = finder.since.hours() {
                    let recent = entry
                        .updated_at
                        .as_deref()
                        .and_then(|at| at.parse::<jiff::Timestamp>().ok())
                        .is_some_and(|at| now.duration_since(at).as_hours() <= hours);
                    if !recent {
                        continue;
                    }
                }

                let text = key_text(&(id.clone(), entry.harness.clone(), entry.id.clone()));
                let snippet = hits.and_then(|hits| hits.get(&text)).cloned();
                let titled = !find_all(&entry.label(), &finder.query).is_empty();
                if finder.query.is_empty() || titled || snippet.is_some() {
                    found.push(Found {
                        key: text.into(),
                        device: index,
                        entry: entry.clone(),
                        snippet,
                    });
                }
            }
        }

        found.sort_by_cached_key(|found| recency(&found.entry));
        found.truncate(SHOWN);
        let found = Rc::new(found);
        *cache = Some((key, found.clone()));

        found
    }

    pub(super) fn render_finder(
        &self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let found = self.found();
        let searching = self.finder.pending > 0;

        let status = if searching {
            SharedString::from("Searching messages")
        } else if found.is_empty() {
            SharedString::from("No sessions found")
        } else {
            SharedString::from(format!("{} sessions", found.len()))
        };
        let status = motion::slot(
            motion::presence("finder-status", Some(status), window, cx),
            |status| div().child(status.clone()).into_any_element(),
        );

        let status = h_flex()
            .justify_end()
            .text_sm()
            .text_color(palette.muted)
            .child(status);

        let found = self.render_results(found, window, cx);

        v_flex()
            .size_full()
            .child(header(
                h_flex()
                    .flex_1()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_2()
                            .when(back, |row| {
                                row.child(back_button().on_click(
                                    cx.listener(|this, _, _, cx| this.show(Page::Home, cx)),
                                ))
                            })
                            .child(page_title("Search")),
                    )
                    .when(back, |row| {
                        row.child(div().occlude().child(self.facets_menu(cx)))
                    }),
                cx,
            ))
            .child(
                v_flex()
                    .px_5()
                    .gap_3()
                    .child(menu::search(&self.finder.input, window, cx))
                    .child(status),
            )
            .child(found)
            .into_any_element()
    }

    fn render_results(
        &self,
        found: Rc<Vec<Found>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = (found.iter().enumerate())
            .map(|(at, row)| (row.key.clone(), (found.clone(), at)))
            .collect();
        let phases = motion::presence_list("found", items, window, cx);
        let texts = found
            .iter()
            .filter_map(|row| Some((row.key.clone(), (row.key.clone(), row.snippet.clone()?))))
            .collect();
        let snippets: HashMap<SharedString, (SharedString, f32)> =
            motion::presence_list("found-snippets", texts, window, cx)
                .into_iter()
                .map(|phase| {
                    let (key, text) = phase.value;
                    (key, (text, phase.level))
                })
                .collect();
        let snippets = Rc::new(snippets);

        let wide = window.viewport_size().width >= px(super::WIDE);
        let lines = if wide { 1 } else { 2 };
        let rem = window.rem_size();
        let levels = snippets.clone();
        let places: Vec<SharedString> = (self.devices.iter())
            .map(|device| device.remote.name.clone().into())
            .collect();
        let query = SharedString::from(self.finder.query.clone());
        let view = cx.entity().downgrade();
        let list = roll(
            "found-list",
            phases,
            rems(0.75).to_pixels(rem),
            move |(found, at)| {
                let snippet = found.get(*at).and_then(|row| levels.get(&row.key));
                let level = snippet.map_or(0., |(_, level)| *level);

                rems(ROW + depth(lines) * level).to_pixels(rem)
            },
            window,
            move |phase, _, _| {
                let (found, at) = &phase.value;
                let Some(row) = found.get(*at) else {
                    return div().into_any_element();
                };
                let row = FoundRow {
                    found: found.clone(),
                    at: *at,
                    snippet: snippets.get(&row.key).cloned(),
                    lines,
                    place: places.get(row.device).filter(|_| wide).cloned(),
                    query: query.clone(),
                    view: view.clone(),
                };

                row.into_any_element()
            },
        )
        .track_scroll(&self.finder.scroll)
        .flex_1()
        .min_h_0()
        .mt_3()
        .px_2();
        let handle = self.finder.scroll.0.borrow().base_handle.clone();

        smooth::scroll("found-scroll", handle, list, window, cx).into_any_element()
    }

    fn facet_items(&self) -> Vec<Item> {
        let mut items = vec![Item::Group("Devices"), Item::Facet(Facet::Device(None))];
        items.extend(
            (0..self.devices.len())
                .filter(|index| self.visible(*index))
                .map(|index| Item::Facet(Facet::Device(Some(index)))),
        );
        items.push(Item::Group("Harnesses"));
        items.push(Item::Facet(Facet::Harness(None)));
        items.extend(
            self.harnesses()
                .into_iter()
                .map(|harness| Item::Facet(Facet::Harness(Some(harness)))),
        );
        items.push(Item::Group("Time"));
        items.extend(Since::ALL.map(|since| Item::Facet(Facet::Since(since))));

        items
    }

    fn facet_label(&self, facet: &Facet) -> String {
        match facet {
            Facet::Device(None) => "All devices".to_owned(),
            Facet::Device(Some(index)) => self
                .devices
                .get(*index)
                .map(|known| known.remote.name.clone())
                .unwrap_or_default(),
            Facet::Harness(None) => "All harnesses".to_owned(),
            Facet::Harness(Some(harness)) => agents::name(harness),
            Facet::Since(since) => since.label().to_owned(),
        }
    }

    fn facet_active(&self, facet: &Facet) -> bool {
        match facet {
            Facet::Device(device) => self.finder.device == *device,
            Facet::Harness(harness) => self.finder.harness == *harness,
            Facet::Since(since) => self.finder.since == *since,
        }
    }

    fn pick_facet(&mut self, facet: Facet, cx: &mut Context<Self>) {
        match facet {
            Facet::Device(device) => self.finder.device = device,
            Facet::Harness(harness) => self.finder.harness = harness,
            Facet::Since(since) => self.finder.since = since,
        }
        cx.notify();
    }

    fn facets_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let filtered = self.finder.device.is_some()
            || self.finder.harness.is_some()
            || self.finder.since != Since::Any;
        let entries: Vec<(Item, String, bool)> = self
            .facet_items()
            .into_iter()
            .map(|item| match &item {
                Item::Group(title) => (item.clone(), (*title).to_owned(), false),
                Item::Facet(facet) => {
                    let (label, active) = (self.facet_label(facet), self.facet_active(facet));
                    (item, label, active)
                }
            })
            .collect();

        Button::new("facets")
            .ghost()
            .small()
            .icon(Icon::new(IconName::ListFilter))
            .selected(filtered)
            .cursor_pointer()
            .dropdown(Anchor::TopRight, move |menu, _, _| {
                entries
                    .iter()
                    .fold(menu, |menu, (item, label, active)| match item {
                        Item::Group(_) => menu.label(label.clone()),
                        Item::Facet(facet) => {
                            let (view, facet) = (view.clone(), facet.clone());
                            menu.item(menu::item(label.clone()).checked(*active).on_click(
                                move |_, _, cx| {
                                    let facet = facet.clone();
                                    let _ = view.update(cx, |this, cx| this.pick_facet(facet, cx));
                                },
                            ))
                        }
                    })
            })
    }

    pub(super) fn render_facets(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = self
            .facet_items()
            .into_iter()
            .map(|item| (item.clone(), item))
            .collect();
        let rows: Vec<AnyElement> = motion::presence_list("facets", items, window, cx)
            .iter()
            .map(|phase| {
                let row = match &phase.value {
                    Item::Group(title) => line::heading(*title, palette)
                        .pt_3()
                        .pb_1()
                        .into_any_element(),
                    Item::Facet(facet) => self.render_facet(facet, palette, window, cx),
                };
                motion::row(phase, row)
            })
            .collect();
        let list = div()
            .id("facets")
            .size_full()
            .px_2()
            .pb_3()
            .overflow_y_scroll()
            .children(rows);

        smooth::region("facets-scroll", list, window, cx).into_any_element()
    }

    fn render_facet(
        &self,
        facet: &Facet,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let glyph = |icon: IconName| {
            Icon::new(icon)
                .size_4()
                .text_color(palette.muted)
                .into_any_element()
        };
        let (key, icon) = match facet {
            Facet::Device(None) => ("device".to_owned(), glyph(IconName::MonitorSmartphone)),
            Facet::Device(Some(index)) => (format!("device/{index}"), glyph(IconName::Monitor)),
            Facet::Harness(None) => ("harness".to_owned(), glyph(IconName::Bot)),
            Facet::Harness(Some(harness)) => (
                format!("harness/{harness}"),
                agents::mark(harness, palette).into_any_element(),
            ),
            Facet::Since(since) => (format!("since/{}", since.label()), glyph(since.icon())),
        };
        let label = self.facet_label(facet);
        let active = self.facet_active(facet);
        let facet = facet.clone();
        let click = cx.listener(move |this, _, _, cx| this.pick_facet(facet.clone(), cx));

        nav_item(
            format!("facet/{key}"),
            icon,
            label,
            active,
            window,
            cx,
            click,
        )
        .into_any_element()
    }

    fn harnesses(&self) -> Vec<String> {
        let mut harnesses: Vec<String> = Vec::new();
        for device in &self.devices {
            if let Listing::Ready(sessions) = &device.listing {
                for entry in sessions.iter() {
                    if !harnesses.contains(&entry.harness) {
                        harnesses.push(entry.harness.clone());
                    }
                }
            }
        }
        harnesses.sort();

        harnesses
    }
}

const fn depth(lines: usize) -> f32 {
    LEAD + TEXT * lines as f32
}

#[derive(IntoElement)]
struct FoundRow {
    found: Rc<Vec<Found>>,
    at: usize,
    snippet: Option<(SharedString, f32)>,
    lines: usize,
    place: Option<SharedString>,
    query: SharedString,
    view: WeakEntity<Workspace>,
}

impl RenderOnce for FoundRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(Found {
            key, device, entry, ..
        }) = self.found.get(self.at)
        else {
            return div().into_any_element();
        };
        let palette = Palette::of(cx);
        let (lines, query) = (self.lines, self.query);
        let date = entry
            .updated_at
            .as_deref()
            .and_then(|at| at.parse::<jiff::Timestamp>().ok())
            .map(|at| {
                at.to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%b %-d")
                    .to_string()
            })
            .unwrap_or_default();
        let line = h_flex()
            .h(rems(1.5))
            .line_height(rems(1.5))
            .gap_2p5()
            .child(live_icon(key, entry, &palette, window, cx))
            .child(div().flex_1().min_w_0().truncate().child(marked(
                &entry.label(),
                &query,
                &palette,
            )))
            .children(
                atrix_client::split(&entry.harness)
                    .1
                    .map(|profile| agents::plan(profile.to_owned(), &palette, cx)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_3()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(SharedString::from(entry.folder()))
                    .children(self.place)
                    .child(SharedString::from(date)),
            );
        let snippet = self.snippet.map(|(text, level)| {
            div()
                .h(rems(depth(lines) * level))
                .overflow_hidden()
                .opacity(level)
                .child(
                    div()
                        .mt_1()
                        .pl_8()
                        .text_sm()
                        .line_height(rems(TEXT))
                        .text_color(palette.muted)
                        .line_clamp(lines)
                        .text_ellipsis()
                        .child(marked(&text, &query, &palette)),
                )
        });

        let (view, device, picked) = (self.view, *device, entry.clone());
        let row = v_flex()
            .id(SharedString::from(format!("found/{key}")))
            .w_full()
            .px_3()
            .py_2p5()
            .rounded_lg()
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                let picked = picked.clone();
                let _ = view.update(cx, |this, cx| this.select(device, picked, window, cx));
            })
            .child(line)
            .children(snippet);
        let hover = palette.hover;

        motion::hovered(
            SharedString::from(format!("found-hover/{key}")),
            row,
            window,
            cx,
            move |row, t| row.bg(hover.opacity(t)),
        )
        .into_any_element()
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Facet {
    Device(Option<usize>),
    Harness(Option<String>),
    Since(Since),
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Item {
    Group(&'static str),
    Facet(Facet),
}

fn marked(text: &str, query: &str, palette: &Palette) -> StyledText {
    let style = HighlightStyle {
        color: Some(palette.text),
        background_color: Some(hsla(45. / 360., 0.9, 0.55, 0.3)),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    let ranges = find_all(text, query)
        .into_iter()
        .map(|range| (range, style));

    StyledText::new(SharedString::from(text.to_owned())).with_highlights(ranges)
}
