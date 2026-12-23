mod line;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::AnimationExt;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, DispatchPhase, HitboxBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, ScrollEvent, ScrollSource,
    SharedString, Size, TouchDragEvent, TouchPhase, Window, canvas, div, point, px, size,
};

use self::line::{Line, tint};
use super::Knowledge;
use super::store::Doc;
use crate::motion;
use crate::style::Palette;
use crate::workspace::MOBILE;

const REPEL: f32 = 320.;
const DISTANCE: f32 = 90.;
const PULL: f32 = 0.5;
const GRAVITY: f32 = 0.04;
const FRICTION: f32 = 0.6;
const ALPHA_DECAY: f32 = 0.0228;
const ALPHA_MIN: f32 = 0.001;
const TICKS_PER_SECOND: f32 = 180.;
const GLIDE_PER_SECOND: f32 = 17.26;
const FOLLOW_PER_SECOND: f32 = 6.;
const LONGEST_STEP: f32 = 1. / 20.;
const PAD: f32 = 56.;
const MAX_FIT: f32 = 1.4;
const LABEL: f32 = 160.;
const LABEL_ZOOM: f32 = 1.15;
const MENTIONS: &str = "mentions";
const TAP_SLOP: f64 = 8.;
const TAP_TIME: Duration = Duration::from_millis(300);
const NODE_REACH: f32 = 14.;
const LABEL_DEPTH: f32 = 22.;

struct Node {
    id: String,
    key: String,
    title: String,
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    born: Instant,
    left: Option<Instant>,
}

impl Node {
    fn level(&self, now: Instant, reduce: bool) -> f32 {
        match self.left {
            Some(at) => motion::level(at, true, now, reduce),
            None => motion::level(self.born, false, now, reduce),
        }
    }

    fn gone(&self, now: Instant, reduce: bool) -> bool {
        self.left
            .is_some_and(|at| reduce || now.duration_since(at) >= motion::EXIT)
    }
}

#[derive(Clone, Copy)]
struct Fit {
    frame: Size<Pixels>,
    scale: f32,
    x: f32,
    y: f32,
}

impl Fit {
    fn toward(self, target: Self, part: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * part;

        Self {
            frame: target.frame,
            scale: mix(self.scale, target.scale),
            x: mix(self.x, target.x),
            y: mix(self.y, target.y),
        }
    }

    fn meets(self, target: Self) -> bool {
        let shift = (self.x - target.x).hypot(self.y - target.y) * target.scale;

        shift < 0.5 && (self.scale / target.scale - 1.).abs() < 0.001
    }
}

pub(super) struct Layout {
    nodes: Vec<Node>,
    links: Vec<(usize, usize)>,
    edges: Vec<(usize, usize, String)>,
    edge: Option<usize>,
    legend: bool,
    alpha: f32,
    zoom: f32,
    glide: f32,
    pan: Point<Pixels>,
    fit: Option<Fit>,
    fitted: bool,
    steered: bool,
    grab: Option<Point<Pixels>>,
    pressed: Point<Pixels>,
    dragged: bool,
    touch: Option<(Point<Pixels>, Instant)>,
    hovered: Option<String>,
    previous: Option<String>,
    since: Instant,
    stepped: Option<Instant>,
    ticks: f32,
    frame: Rc<Cell<Bounds<Pixels>>>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            links: Vec::new(),
            edges: Vec::new(),
            edge: None,
            legend: true,
            alpha: 0.,
            zoom: 1.,
            glide: 0.,
            pan: Point::default(),
            fit: None,
            fitted: false,
            steered: false,
            grab: None,
            pressed: Point::default(),
            dragged: false,
            touch: None,
            hovered: None,
            previous: None,
            since: Instant::now(),
            stepped: None,
            ticks: 0.,
            frame: Rc::new(Cell::new(Bounds::new(
                Point::default(),
                size(px(800.), px(600.)),
            ))),
        }
    }
}

impl Layout {
    pub(super) fn sync(&mut self, docs: &[Doc]) {
        let now = Instant::now();
        let live: HashMap<&str, &Doc> = docs.iter().map(|doc| (doc.id.as_str(), doc)).collect();
        let before: Vec<(String, String, String)> = self
            .edges
            .iter()
            .map(|(from, to, rel)| {
                let (from, to) = (&self.nodes[*from], &self.nodes[*to]);
                (from.id.clone(), to.id.clone(), rel.clone())
            })
            .collect();
        let mut fresh = false;
        let mut dropped = false;

        for node in &mut self.nodes {
            match live.get(node.id.as_str()) {
                Some(doc) => {
                    fresh |= node.left.take().is_some();
                    node.key.clone_from(&doc.key);
                    node.title.clone_from(&doc.title);
                }
                None if node.left.is_none() => {
                    node.left = Some(now);
                    dropped = true;
                }
                None => {}
            }
        }
        let known: HashSet<String> = self.nodes.iter().map(|node| node.id.clone()).collect();
        for (index, doc) in docs.iter().enumerate() {
            if known.contains(&doc.id) {
                continue;
            }
            fresh = true;
            let (x, y) = spiral(index);
            self.nodes.push(Node {
                id: doc.id.clone(),
                key: doc.key.clone(),
                title: doc.title.clone(),
                x,
                y,
                vx: 0.,
                vy: 0.,
                born: now,
                left: None,
            });
        }

        let index: HashMap<&str, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(at, node)| (node.id.as_str(), at))
            .collect();
        let fading = before.into_iter().filter(|(from, to, _)| {
            !live.contains_key(from.as_str()) || !live.contains_key(to.as_str())
        });
        let mut seen = HashSet::new();
        let edges: Vec<(usize, usize, String)> = docs
            .iter()
            .flat_map(|doc| {
                doc.edges()
                    .into_iter()
                    .map(|link| (doc.id.clone(), link.to, link.rel))
            })
            .chain(fading)
            .filter_map(|(from, to, rel)| {
                let from = *index.get(from.as_str())?;
                let to = *index.get(to.as_str())?;
                (to != from).then_some((from, to, rel))
            })
            .filter(|edge| seen.insert(edge.clone()))
            .collect();
        let mut paired = HashSet::new();
        let links: Vec<(usize, usize)> = edges
            .iter()
            .filter(|(from, to, _)| {
                self.nodes[*from].left.is_none() && self.nodes[*to].left.is_none()
            })
            .map(|&(from, to, _)| (from.min(to), from.max(to)))
            .filter(|pair| paired.insert(*pair))
            .collect();
        let changed = fresh || dropped || links != self.links;

        self.links = links;
        self.edges = edges;
        if changed {
            self.alpha = self.alpha.max(if fresh { 1. } else { 0.3 });
        }
    }

    fn prune(&mut self, reduce: bool) -> bool {
        let now = Instant::now();
        if self.nodes.iter().any(|node| node.gone(now, reduce)) {
            let mut kept = 0;
            let moved: Vec<Option<usize>> = self
                .nodes
                .iter()
                .map(|node| {
                    (!node.gone(now, reduce)).then(|| {
                        kept += 1;
                        kept - 1
                    })
                })
                .collect();
            self.edges = std::mem::take(&mut self.edges)
                .into_iter()
                .filter_map(|(from, to, rel)| Some((moved[from]?, moved[to]?, rel)))
                .collect();
            self.links = std::mem::take(&mut self.links)
                .into_iter()
                .filter_map(|(from, to)| Some((moved[from]?, moved[to]?)))
                .collect();
            self.nodes.retain(|node| !node.gone(now, reduce));
            self.edge = None;
        }

        self.nodes.iter().any(|node| node.left.is_some())
    }

    fn tick(&mut self) {
        let alpha = self.alpha;
        let count = self.nodes.len();

        for i in 0..count {
            for j in i + 1..count {
                let (a, b) = (&self.nodes[i], &self.nodes[j]);
                if a.left.is_some() || b.left.is_some() {
                    continue;
                }
                let (mut dx, mut dy) = (b.x - a.x, b.y - a.y);
                if dx == 0. && dy == 0. {
                    dx = (i as f32 - j as f32) * 0.01;
                    dy = 0.01;
                }
                let force = REPEL * alpha / (dx * dx + dy * dy).max(1.);
                self.nodes[i].vx -= dx * force;
                self.nodes[i].vy -= dy * force;
                self.nodes[j].vx += dx * force;
                self.nodes[j].vy += dy * force;
            }
        }

        for &(from, to) in &self.links {
            let (a, b) = (&self.nodes[from], &self.nodes[to]);
            let (dx, dy) = (b.x + b.vx - a.x - a.vx, b.y + b.vy - a.y - a.vy);
            let length = (dx * dx + dy * dy).sqrt().max(1.);
            let pull = (length - DISTANCE) / length * alpha * PULL * 0.5;
            self.nodes[to].vx -= dx * pull;
            self.nodes[to].vy -= dy * pull;
            self.nodes[from].vx += dx * pull;
            self.nodes[from].vy += dy * pull;
        }

        for node in self.nodes.iter_mut().filter(|node| node.left.is_none()) {
            node.vx -= node.x * GRAVITY * alpha;
            node.vy -= node.y * GRAVITY * alpha;
            node.vx *= FRICTION;
            node.vy *= FRICTION;
            node.x += node.vx;
            node.y += node.vy;
        }

        self.alpha -= self.alpha * ALPHA_DECAY;
    }

    pub(super) fn step(&mut self, reduce: bool) -> bool {
        let now = Instant::now();
        let elapsed = self
            .stepped
            .map_or(1. / 60., |last| now.duration_since(last).as_secs_f32())
            .min(LONGEST_STEP);
        let gliding = self.ease_zoom(reduce, elapsed);
        let leaving = self.prune(reduce);
        let settling = self.settle(reduce, elapsed);
        let following = self.follow(settling, reduce, elapsed);
        let moving = settling || following || gliding || leaving;
        self.stepped = moving.then_some(now);

        moving
    }

    fn ease_zoom(&mut self, reduce: bool, elapsed: f32) -> bool {
        if self.glide.abs() < 0.001 {
            self.glide = 0.;
            return false;
        }
        let part = if reduce {
            self.glide
        } else {
            self.glide * (1. - (-GLIDE_PER_SECOND * elapsed).exp())
        };
        let frame = self.frame.get();
        let center = frame.origin + point(frame.size.width / 2., frame.size.height / 2.);
        self.glide -= part;
        if !self.scale_at(center, part.exp()) {
            self.glide = 0.;
        }

        true
    }

    fn settle(&mut self, reduce: bool, elapsed: f32) -> bool {
        if self.alpha < ALPHA_MIN {
            self.ticks = 0.;
            return false;
        }
        let ticks = if reduce {
            usize::MAX
        } else {
            self.ticks += elapsed * TICKS_PER_SECOND;
            let whole = self.ticks.floor();
            self.ticks -= whole;
            whole as usize
        };
        for _ in 0..ticks {
            self.tick();
            if self.alpha < ALPHA_MIN {
                return false;
            }
        }

        true
    }

    fn follow(&mut self, settling: bool, reduce: bool, elapsed: f32) -> bool {
        if (self.steered && self.fit.is_some()) || (settling && self.fitted) {
            return false;
        }
        let target = self.target(self.frame.get().size);
        let Some(fit) = self.fit.filter(|_| !reduce) else {
            self.fit = Some(target);
            return false;
        };
        if fit.frame != target.frame || fit.meets(target) {
            self.fit = Some(target);
            self.fitted |= !settling;
            return false;
        }
        self.fit = Some(fit.toward(target, 1. - (-FOLLOW_PER_SECOND * elapsed).exp()));

        true
    }

    fn target(&self, frame: Size<Pixels>) -> Fit {
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (0f32, 0f32, 0f32, 0f32);
        for (index, node) in self.nodes.iter().enumerate() {
            if index == 0 {
                (min_x, max_x, min_y, max_y) = (node.x, node.x, node.y, node.y);
            }
            min_x = min_x.min(node.x);
            max_x = max_x.max(node.x);
            min_y = min_y.min(node.y);
            max_y = max_y.max(node.y);
        }
        let (width, height) = (f32::from(frame.width), f32::from(frame.height));
        let fit = MAX_FIT
            .min(width / (max_x - min_x + PAD * 2.))
            .min(height / (max_y - min_y + PAD * 2.));

        Fit {
            frame,
            scale: if fit.is_finite() && fit > 0. { fit } else { 1. },
            x: (min_x + max_x) / 2.,
            y: (min_y + max_y) / 2.,
        }
    }

    fn place(&self, frame: Size<Pixels>) -> (f32, impl Fn(f32, f32) -> Point<Pixels> + 'static) {
        let fit = self.fit.unwrap_or_else(|| self.target(frame));
        let (width, height) = (f32::from(frame.width), f32::from(frame.height));
        let scale = fit.scale * self.zoom;
        let (pan_x, pan_y) = (f32::from(self.pan.x), f32::from(self.pan.y));

        let place = move |x, y| {
            point(
                px(width / 2. + (x - fit.x) * scale + pan_x),
                px(height / 2. + (y - fit.y) * scale + pan_y),
            )
        };

        (scale, place)
    }

    fn pan_by(&mut self, delta: Point<Pixels>) {
        self.pan += delta;
        self.steered |= delta != Point::default();
    }

    fn zoom_at(&mut self, at: Point<Pixels>, delta: f32) {
        self.scale_at(at, (-delta * 0.0015).exp());
    }

    fn scale_at(&mut self, at: Point<Pixels>, factor: f32) -> bool {
        let frame = self.frame.get();
        let center = point(frame.size.width / 2., frame.size.height / 2.);
        let local = at - frame.origin - center - self.pan;
        let zoom = (self.zoom * factor).clamp(0.2, 5.);
        let ratio = zoom / self.zoom;

        self.pan = at - frame.origin - center - point(local.x * ratio, local.y * ratio);
        self.zoom = zoom;
        self.steered = true;

        ratio != 1.
    }

    fn nudge(&mut self, factor: f32) {
        self.glide += factor.ln();
    }

    fn node_at(&self, at: Point<Pixels>) -> Option<String> {
        let frame = self.frame.get();
        let (_, place) = self.place(frame.size);
        let local = at - frame.origin;

        self.nodes
            .iter()
            .filter(|node| node.left.is_none())
            .filter_map(|node| {
                let center = place(node.x, node.y);
                let dx = f32::from(local.x - center.x);
                let dy = f32::from(local.y - center.y);
                let inside = dx.abs() <= LABEL / 2. && (-NODE_REACH..=LABEL_DEPTH).contains(&dy);
                inside.then(|| (dx.hypot(dy), node))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, node)| node.key.clone())
    }

    fn hover(&mut self, id: Option<String>, focus: Option<&String>) {
        if self.hovered == id {
            return;
        }
        self.previous = self.hovered.clone().or_else(|| focus.cloned());
        self.hovered = id;
        self.since = Instant::now();
    }

    fn near(&self, key: Option<&String>) -> HashSet<usize> {
        let Some(at) = key.and_then(|key| self.nodes.iter().position(|node| &node.id == key))
        else {
            return HashSet::new();
        };

        self.links
            .iter()
            .filter_map(|&(from, to)| match (from == at, to == at) {
                (true, _) => Some(to),
                (_, true) => Some(from),
                _ => None,
            })
            .chain([at])
            .collect()
    }
}

fn spiral(index: usize) -> (f32, f32) {
    let radius = 10. * (0.5 + index as f32).sqrt();
    let angle = index as f32 * PI * (3. - 5f32.sqrt());

    (radius * angle.cos(), radius * angle.sin())
}

impl Knowledge {
    pub(super) fn render_graph(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = &self.graph;
        let frame = layout.frame.get();
        let (scale, place) = layout.place(frame.size);
        let focus = self.current().map(|doc| &doc.id);
        let key = layout.hovered.as_ref().or(focus);
        let near = layout.near(key);
        let before = layout.near(layout.previous.as_ref());
        let reduce = cx.reduce_motion();
        let now = Instant::now();
        let level = motion::level(layout.since, false, now, reduce);
        let arrived = |node: &Node| node.level(now, reduce);
        if window.is_window_active()
            && (level < 1.
                || layout
                    .nodes
                    .iter()
                    .any(|node| node.left.is_some() || arrived(node) < 1.))
        {
            window.request_animation_frame();
        }
        let accent = cx.theme().primary;
        let glow = |index: usize, set: &HashSet<usize>| set.contains(&index);
        let lines: Vec<Line> = layout
            .edges
            .iter()
            .map(|(from, to, rel)| {
                let (from, to) = (*from, *to);
                let (a, b) = (&layout.nodes[from], &layout.nodes[to]);
                let now = glow(from, &near) && glow(to, &near);
                let was = glow(from, &before) && glow(to, &before);
                let amount = match (now, was) {
                    (true, true) => 1.,
                    (true, false) => level,
                    (false, true) => 1. - level,
                    (false, false) => 0.,
                };
                let tint = tint(rel);
                let focused = focus == Some(&b.id);
                Line {
                    from: place(a.x, a.y),
                    to: place(b.x, b.y),
                    color: motion::mix(tint.opacity(0.32), tint.opacity(0.95), amount)
                        .opacity(arrived(a).min(arrived(b))),
                    dashed: rel == MENTIONS,
                    reach: if focused { 9. } else { 7. },
                }
            })
            .collect();
        let labels = self.render_edge_labels(scale, &place, palette, cx);
        let legend = self.render_legend(palette, window, cx);
        let shared = layout.frame.clone();
        let view = cx.entity_id();
        let weak = cx.entity().downgrade();
        let surface = canvas(
            move |bounds, window, cx| {
                if shared.get() != bounds {
                    shared.set(bounds);
                    cx.notify(view);
                }
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, _| {
                for line in lines {
                    line.paint(bounds.origin, window);
                }
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let over = hitbox.is_hovered(window);
                    let _ = weak.update(cx, |this, cx| this.drag_graph(event, over, window, cx));
                });
            },
        )
        .absolute()
        .size_full();
        let nodes = layout.nodes.iter().enumerate().map(|(index, node)| {
            let at = place(node.x, node.y);
            let focused = focus == Some(&node.id);
            let dim = key.is_some() && !near.contains(&index);
            let path = node.key.clone();
            let hovered = node.id.clone();
            let shown = arrived(node);
            let dot = if focused { 14. } else { 10. } * (0.4 + 0.6 * shown);
            let live = node.left.is_none();

            div()
                .id(SharedString::from(format!("kg-node/{}", node.id)))
                .absolute()
                .left(at.x - px(LABEL / 2.))
                .top(at.y - px(dot / 2.))
                .w(px(LABEL))
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(div().size(px(dot)).rounded_full().bg(if focused {
                    accent
                } else {
                    palette.muted
                }))
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .text_xs()
                        .text_color(palette.text)
                        .when(focused, |label| {
                            label.font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        })
                        .child(SharedString::from(node.title.clone())),
                )
                .when(live, |node| {
                    node.cursor_pointer()
                        .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                            let focus = this.current().map(|doc| doc.id.clone());
                            let next = inside.then(|| hovered.clone());
                            if !*inside && this.graph.hovered.as_ref() != Some(&hovered) {
                                return;
                            }
                            this.graph.hover(next, focus.as_ref());
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.graph.dragged {
                                this.select(path.clone(), cx);
                            }
                        }))
                })
                .with_spring(
                    SharedString::from(format!("kg-node-dim/{}", node.id)),
                    motion::spring(!dim),
                    move |node, phase| node.opacity((0.3 + 0.7 * phase.0.clamp(0., 1.)) * shown),
                )
        });

        div()
            .id("kg-graph")
            .relative()
            .size_full()
            .overflow_hidden()
            .child(surface)
            .children(labels)
            .children(nodes)
            .child(legend)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.graph.grab = Some(event.position);
                    this.graph.pressed = event.position;
                    this.graph.dragged = false;
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some(last) = this.graph.grab else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.graph.grab = None;
                    return;
                }
                this.graph.pan_by(event.position - last);
                this.graph.grab = Some(event.position);
                this.graph.dragged |= (event.position - this.graph.pressed).magnitude() >= TAP_SLOP;
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.graph.grab = None),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                match event.source {
                    ScrollSource::Touch => this.graph.pan_by(delta),
                    ScrollSource::Pointer => {
                        this.graph.zoom_at(event.position, -f32::from(delta.y))
                    }
                }
                cx.notify();
            }))
            .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                this.graph.scale_at(event.position, 1. + event.delta);
                cx.notify();
            }))
            .when(MOBILE, |graph| graph.child(self.render_zoom(palette, cx)))
            .into_any_element()
    }

    fn drag_graph(
        &mut self,
        event: &TouchDragEvent,
        over: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.phase {
            TouchPhase::Started if over => {
                window.prevent_default();
                self.graph.touch = Some((event.position, Instant::now()));
            }
            TouchPhase::Started => {}
            TouchPhase::Moved => {
                let Some((last, _)) = self.graph.touch.as_mut() else {
                    return;
                };
                let delta = event.position - *last;
                *last = event.position;
                self.graph.pan_by(delta);
                cx.notify();
            }
            TouchPhase::Ended => {
                let Some((last, started)) = self.graph.touch.take() else {
                    return;
                };
                self.graph.pan_by(event.position - last);
                let still = (event.position - event.start_position).magnitude() < TAP_SLOP;
                if still
                    && started.elapsed() < TAP_TIME
                    && let Some(key) = self.graph.node_at(event.position)
                {
                    self.select(key, cx);
                }
                cx.notify();
            }
            TouchPhase::Cancelled => self.graph.touch = None,
        }
    }
}

impl Knowledge {
    fn render_edge_labels(
        &self,
        scale: f32,
        place: &impl Fn(f32, f32) -> Point<Pixels>,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let layout = &self.graph;
        let mut stacked: HashMap<(usize, usize), usize> = HashMap::new();
        let backdrop = palette.window.opacity(0.8);
        let now = Instant::now();
        let reduce = cx.reduce_motion();

        layout
            .edges
            .iter()
            .enumerate()
            .map(|(index, (from, to, rel))| {
                let (from, to) = (*from, *to);
                let (a, b) = (&layout.nodes[from], &layout.nodes[to]);
                let row = stacked.entry((from.min(to), from.max(to))).or_default();
                let lift = *row as f32 * 16.;
                *row += 1;
                let (start, end) = (place(a.x, a.y), place(b.x, b.y));
                let middle = point((start.x + end.x) / 2., (start.y + end.y) / 2.);
                let touched = layout
                    .hovered
                    .as_ref()
                    .is_some_and(|id| *id == a.id || *id == b.id);
                let shown = scale >= LABEL_ZOOM || touched || layout.edge == Some(index);
                let color = motion::mix(palette.muted, tint(rel), 0.5);
                let arrived = a.level(now, reduce).min(b.level(now, reduce));
                let key = format!("{}/{}/{rel}", a.id, b.id);

                div()
                    .absolute()
                    .left(middle.x - px(LABEL / 2.))
                    .top(middle.y - px(8. + lift))
                    .w(px(LABEL))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("kg-edge-hit/{key}")))
                            .px_1()
                            .rounded_sm()
                            .bg(backdrop)
                            .text_xs()
                            .text_color(color)
                            .child(SharedString::from(rel.clone()))
                            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                                if *inside {
                                    this.graph.edge = Some(index);
                                } else if this.graph.edge == Some(index) {
                                    this.graph.edge = None;
                                }
                                cx.notify();
                            }))
                            .with_spring(
                                SharedString::from(format!("kg-edge/{key}")),
                                motion::spring(shown),
                                move |label, phase| label.opacity(phase.0.clamp(0., 1.) * arrived),
                            ),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn render_zoom(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let step = |id: &'static str, icon: IconName, factor: f32| {
            Button::new(id)
                .ghost()
                .icon(Icon::new(icon))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.graph.nudge(factor);
                    cx.notify();
                }))
        };

        v_flex()
            .id("kg-zoom")
            .absolute()
            .right_3()
            .bottom_3()
            .p_0p5()
            .rounded_lg()
            .bg(palette.panel)
            .border_1()
            .border_color(palette.border)
            .occlude()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(step("kg-zoom-in", IconName::Plus, 1.25))
            .child(step("kg-zoom-out", IconName::Minus, 0.8))
            .into_any_element()
    }

    fn render_legend(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.graph.legend;
        let mut rels: Vec<String> = self
            .graph
            .edges
            .iter()
            .map(|(_, _, rel)| rel.clone())
            .collect();
        rels.sort();
        rels.dedup();
        let shown = motion::presence("kg-legend", open.then_some(()), window, cx);
        let muted = palette.muted;
        let hover = palette.hover;
        let toggle = h_flex()
            .id("kg-legend-toggle")
            .h_6()
            .px_1()
            .gap_1()
            .rounded_md()
            .text_color(muted)
            .cursor_pointer()
            .child(motion::chevron("kg-legend-chevron", open))
            .child("Relations")
            .on_click(cx.listener(|this, _, _, cx| {
                this.graph.legend = !this.graph.legend;
                cx.notify();
            }));

        v_flex()
            .id("kg-legend")
            .absolute()
            .left_3()
            .bottom_3()
            .p_1()
            .rounded_lg()
            .bg(palette.panel)
            .border_1()
            .border_color(palette.border)
            .text_xs()
            .occlude()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(motion::hovered(
                "kg-legend-hover",
                toggle,
                window,
                cx,
                move |toggle, t| toggle.bg(hover.opacity(t)),
            ))
            .child(motion::band(shown, |_| {
                v_flex()
                    .px_1()
                    .pt_1()
                    .pb_0p5()
                    .gap_1()
                    .children(rels.iter().map(|rel| {
                        let swatch = div()
                            .w_4()
                            .h(px(2.))
                            .rounded_full()
                            .bg(tint(rel))
                            .when(rel == MENTIONS, |swatch| swatch.opacity(0.6));

                        h_flex()
                            .gap_2()
                            .child(swatch)
                            .child(SharedString::from(rel.clone()))
                    }))
                    .into_any_element()
            }))
            .into_any_element()
    }
}
