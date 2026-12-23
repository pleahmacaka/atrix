use std::path::PathBuf;
use std::rc::Rc;

use atrix_client::extensions::{Scope, Server, Transport};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window};

use super::preferences::{failure, group, row};
use super::shelf::{self, Chip, Draft, Editor, Entry, Shelf, area, field, input};
use crate::settings::Settings;
use crate::style::Palette;
use crate::touch::Touch;
use crate::{menu, motion};

const ATRIX: &str = "atrix";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Stdio,
    Http,
    Sse,
}

const KINDS: [(Kind, &str); 3] = [
    (Kind::Stdio, "Stdio"),
    (Kind::Http, "HTTP"),
    (Kind::Sse, "SSE"),
];

#[derive(Clone)]
pub(super) struct Form {
    kind: Kind,
    name: Entity<InputState>,
    command: Entity<InputState>,
    args: Entity<TextareaState>,
    env: Entity<TextareaState>,
    url: Entity<InputState>,
    headers: Entity<TextareaState>,
}

pub struct McpSettings {
    shelf: Shelf<Form>,
}

impl McpSettings {
    fn save(&mut self, cx: &mut Context<Self>) {
        self.shelf.settle(Ok(()));
        cx.notify();
    }

    fn server(&mut self, name: &str) -> Option<&mut Server> {
        let servers = &mut self.shelf.extensions.servers;

        servers.iter_mut().find(|server| server.name == name)
    }

    fn render_atrix(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let on = Settings::get(cx).atrix_mcp;
        let switch = row("Atrix MCP").child(
            Switch::new("atrix-mcp")
                .checked(on)
                .cursor_pointer()
                .on_click(|checked: &bool, window, cx| {
                    let checked = *checked;
                    Settings::change(window, cx, |settings| settings.atrix_mcp = checked);
                }),
        );
        let view = cx.entity().downgrade();
        let change: shelf::Change = Rc::new(move |scope: Scope, _: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.shelf.extensions.atrix = scope;
                this.save(cx);
            });
        });
        let shown = motion::presence("mcp-atrix-scope", on.then_some(()), window, cx);
        let own = &self.shelf;

        v_flex()
            .child(switch)
            .child(motion::band(shown, |_| {
                let scope = &own.extensions.atrix;
                shelf::editor(
                    "mcp-atrix",
                    scope,
                    &own.agents,
                    false,
                    window,
                    cx,
                    change.clone(),
                )
            }))
            .into_any_element()
    }
}

impl Editor for McpSettings {
    type Form = Form;

    const ID: &'static str = "mcp";

    const SKILLS: bool = false;

    fn create(dir: PathBuf) -> Self {
        McpSettings {
            shelf: Shelf::new(dir),
        }
    }

    fn shelf(&self) -> &Shelf<Form> {
        &self.shelf
    }

    fn shelf_mut(&mut self) -> &mut Shelf<Form> {
        &mut self.shelf
    }

    fn toggle(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        if let Some(server) = self.server(key) {
            server.enabled = on;
        }
        self.save(cx);
    }

    fn edit(&mut self, key: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let server = key
            .as_deref()
            .and_then(|key| self.shelf.extensions.servers.iter().find(|s| s.name == key));
        let transport = server.map(|server| &server.transport);
        let kind = match transport {
            Some(Transport::Http { .. }) => Kind::Http,
            Some(Transport::Sse { .. }) => Kind::Sse,
            Some(Transport::Stdio { .. }) | None => Kind::Stdio,
        };
        let ((command, args, env), (url, headers)) = match transport {
            Some(Transport::Stdio { command, args, env }) => (
                (command.clone(), args.join("\n"), pairs_text(env, "=")),
                Default::default(),
            ),
            Some(Transport::Http { url, headers } | Transport::Sse { url, headers }) => {
                (Default::default(), (url.clone(), pairs_text(headers, ": ")))
            }
            None => Default::default(),
        };
        let name = server.map(|server| server.name.clone()).unwrap_or_default();
        let scope = server
            .map(|server| server.scope.clone())
            .unwrap_or_default();
        let mut line = |placeholder: &'static str, text: String| {
            cx.new(|cx| menu::field(placeholder, window, cx).default_value(text))
        };
        let (name, command, url) = (
            line("server-name", name),
            line("npx", command),
            line("https://", url),
        );
        let mut area = |placeholder: &'static str, text: String| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 8)
                    .placeholder(placeholder)
                    .default_value(text)
            })
        };
        let form = Form {
            kind,
            name,
            command,
            url,
            args: area("-y\n@scope/server", args),
            env: area("KEY=value", env),
            headers: area("Authorization: Bearer token", headers),
        };

        self.shelf.open(key, scope, form);
        cx.notify();
    }

    fn delete(&mut self, key: &str, cx: &mut Context<Self>) {
        self.shelf
            .extensions
            .servers
            .retain(|server| server.name != key);
        self.save(cx);
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.shelf.draft.as_ref() else {
            return;
        };
        let form = &draft.form;
        let name = form.name.read(cx).value().trim().to_owned();
        let taken = name == ATRIX
            || self.shelf.extensions.servers.iter().any(|server| {
                server.name == name && draft.key.as_deref() != Some(server.name.as_str())
            });
        let error = if name.is_empty() {
            Some("Enter a name to save the server.")
        } else if taken {
            Some("This name is taken. Choose another name.")
        } else {
            None
        };
        let url = form.url.read(cx).value().trim().to_owned();
        let headers = pairs(&form.headers.read(cx).value(), ':');
        let transport = match form.kind {
            Kind::Stdio => {
                let command = form.command.read(cx).value().trim().to_owned();
                (!command.is_empty()).then(|| Transport::Stdio {
                    command,
                    args: lines(&form.args.read(cx).value()),
                    env: pairs(&form.env.read(cx).value(), '='),
                })
            }
            Kind::Http => (!url.is_empty()).then_some(Transport::Http { url, headers }),
            Kind::Sse => (!url.is_empty()).then_some(Transport::Sse { url, headers }),
        };
        let missing = match form.kind {
            Kind::Stdio => "Enter a command to save the server.",
            Kind::Http | Kind::Sse => "Enter a URL to save the server.",
        };
        let Some(transport) = transport.filter(|_| error.is_none()) else {
            self.shelf.error = Some(error.unwrap_or(missing).into());
            cx.notify();
            return;
        };

        let scope = draft.scope.clone();
        let key = draft.key.clone();
        let current = key.as_deref().and_then(|key| self.server(key));
        let server = Server {
            name,
            enabled: current.as_ref().is_none_or(|server| server.enabled),
            scope,
            transport,
        };
        match current {
            Some(current) => *current = server,
            None => self.shelf.extensions.servers.push(server),
        }
        self.shelf.draft = None;
        self.save(cx);
    }

    fn fields(
        &self,
        draft: &Draft<Form>,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let form = &draft.form;
        let kinds: Vec<AnyElement> = KINDS
            .iter()
            .map(|&(kind, label)| {
                let entry = Chip {
                    id: SharedString::from(format!("mcp-kind/{label}")),
                    label: label.into(),
                    on: kind == form.kind,
                    enabled: true,
                };
                let view = cx.entity().downgrade();
                shelf::chip(entry, window, cx, move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(draft) = this.shelf.draft.as_mut() {
                            draft.form.kind = kind;
                        }
                        cx.notify();
                    });
                })
            })
            .collect();
        let stdio = form.kind == Kind::Stdio;
        let shown = motion::presence(
            SharedString::from(format!("mcp-fields/{}", draft.serial)),
            Some(stdio),
            window,
            cx,
        );
        let transport = motion::band(shown, |stdio| {
            let column = v_flex().gap_2();
            let column = if *stdio {
                column
                    .child(field("Command", palette, input(&form.command, window, cx)))
                    .child(field("Arguments", palette, area(&form.args)))
                    .child(field("Environment", palette, area(&form.env)))
            } else {
                column
                    .child(field("URL", palette, input(&form.url, window, cx)))
                    .child(field("Headers", palette, area(&form.headers)))
            };

            column.into_any_element()
        });

        v_flex()
            .gap_2()
            .child(field("Name", palette, input(&form.name, window, cx)))
            .child(field("Type", palette, h_flex().gap_1p5().children(kinds)))
            .child(transport)
            .into_any_element()
    }
}

impl Render for McpSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let atrix = self.render_atrix(window, cx);
        let entries = self
            .shelf
            .extensions
            .servers
            .iter()
            .map(|server| Entry {
                key: server.name.clone(),
                title: server.name.clone(),
                summary: summary(&server.transport),
                enabled: server.enabled,
            })
            .collect();
        let add = Button::new("mcp-add")
            .small()
            .reach()
            .ghost()
            .icon(Icon::new(IconName::Plus))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx)));
        let servers = shelf::list(
            self,
            entries,
            ("Add server", add.into_any_element()),
            &palette,
            window,
            cx,
        );
        let error = self.shelf.error.clone();

        v_flex()
            .child(group("mcp-atrix", true, &palette, atrix, window, cx))
            .child(group("mcp-servers", true, &palette, servers, window, cx))
            .child(failure("mcp-error", error, &palette, window, cx))
    }
}

fn summary(transport: &Transport) -> String {
    match transport {
        Transport::Stdio { command, args, .. } => std::iter::once(command)
            .chain(args)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        Transport::Http { url, .. } | Transport::Sse { url, .. } => url.clone(),
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn pairs(text: &str, separator: char) -> Vec<(String, String)> {
    lines(text)
        .iter()
        .filter_map(|line| line.split_once(separator))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .filter(|(key, _)| !key.is_empty())
        .collect()
}

fn pairs_text(pairs: &[(String, String)], separator: &str) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{key}{separator}{value}"))
        .collect::<Vec<_>>()
        .join("\n")
}
