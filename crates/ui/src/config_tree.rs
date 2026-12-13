use atrix_client::ConfigFormat;
use serde_json::Value as Json;
use toml_edit::{DocumentMut, Item, Value as Toml};

const TOO_LARGE: &str = "The number is out of range. Enter fewer digits.";

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Key(String),
    Index(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scalar {
    Text,
    Integer,
    Float,
    Bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Leaf {
    Bool(bool),
    Text(String),
    Number(String, Scalar),
    List(Vec<String>, Scalar),
    Fixed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Leaf(Leaf),
    Group(Vec<Node>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub key: String,
    pub path: Vec<Step>,
    pub kind: Kind,
}

impl Node {
    pub fn id(&self) -> String {
        self.path
            .iter()
            .map(|step| match step {
                Step::Key(key) => key.clone(),
                Step::Index(index) => index.to_string(),
            })
            .collect::<Vec<_>>()
            .join("/")
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Edit {
    Bool(bool),
    Text(String),
    Integer(i128),
    Float(f64),
    List(Vec<Edit>),
}

#[derive(Debug, Clone)]
pub enum Doc {
    Json(Json),
    Toml(DocumentMut),
}

impl Doc {
    pub fn parse(format: ConfigFormat, text: &str) -> Option<Self> {
        match format {
            ConfigFormat::Json => serde_json::from_str(text).ok().map(Doc::Json),
            ConfigFormat::Toml => text.parse().ok().map(Doc::Toml),
            ConfigFormat::Jsonc => None,
        }
    }

    pub fn empty(format: ConfigFormat) -> &'static str {
        match format {
            ConfigFormat::Json | ConfigFormat::Jsonc => "{}\n",
            ConfigFormat::Toml => "",
        }
    }

    pub fn text(&self) -> String {
        match self {
            Doc::Json(value) => {
                let mut text = serde_json::to_string_pretty(value).unwrap_or_default();
                text.push('\n');
                text
            }
            Doc::Toml(doc) => doc.to_string(),
        }
    }

    pub fn nodes(&self) -> Vec<Node> {
        match self {
            Doc::Json(Json::Object(map)) => map
                .iter()
                .map(|(key, value)| json_node(key, vec![Step::Key(key.clone())], value))
                .collect(),
            Doc::Json(_) => Vec::new(),
            Doc::Toml(doc) => doc
                .iter()
                .filter_map(|(key, item)| toml_item(key, vec![Step::Key(key.to_owned())], item))
                .collect(),
        }
    }

    pub fn set_bool(&mut self, path: &[Step], on: bool) -> Result<(), String> {
        self.apply(path, Edit::Bool(on))
    }

    pub fn set_input(&mut self, path: &[Step], leaf: &Leaf, input: &str) -> Result<(), String> {
        let edit = match leaf {
            Leaf::Text(_) => Edit::Text(input.to_owned()),
            Leaf::Number(_, kind) => scalar(input.trim(), *kind)?,
            Leaf::List(_, kind) => Edit::List(
                input
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(|line| scalar(line, *kind))
                    .collect::<Result<_, _>>()?,
            ),
            Leaf::Bool(_) | Leaf::Fixed(_) => return Ok(()),
        };

        self.apply(path, edit)
    }

    fn apply(&mut self, path: &[Step], edit: Edit) -> Result<(), String> {
        let missing = || "This setting moved. Reload the page.".to_owned();

        match self {
            Doc::Json(root) => {
                let mut value = root;
                for step in path {
                    value = match step {
                        Step::Key(key) => value.get_mut(key.as_str()),
                        Step::Index(index) => value.get_mut(*index),
                    }
                    .ok_or_else(missing)?;
                }
                *value = json_value(edit)?;
            }
            Doc::Toml(doc) => {
                let mut item = doc.as_item_mut();
                for step in path {
                    item = match step {
                        Step::Key(key) => item.get_mut(key.as_str()),
                        Step::Index(index) => item.get_mut(*index),
                    }
                    .ok_or_else(missing)?;
                }
                let value = item.as_value_mut().ok_or_else(missing)?;
                let decor = value.decor().clone();
                *value = toml_value(edit)?;
                *value.decor_mut() = decor;
            }
        }

        Ok(())
    }
}

fn scalar(text: &str, kind: Scalar) -> Result<Edit, String> {
    match kind {
        Scalar::Text => Ok(Edit::Text(text.to_owned())),
        Scalar::Integer => text
            .parse()
            .map(Edit::Integer)
            .map_err(|_| format!("{text} is not a whole number. Enter digits only.")),
        Scalar::Float => text
            .parse()
            .map(Edit::Float)
            .map_err(|_| format!("{text} is not a number. Enter a numeric value.")),
        Scalar::Bool => text
            .parse()
            .map(Edit::Bool)
            .map_err(|_| format!("{text} is not true or false. Enter one of them.")),
    }
}

fn json_value(edit: Edit) -> Result<Json, String> {
    Ok(match edit {
        Edit::Bool(on) => Json::Bool(on),
        Edit::Text(text) => Json::String(text),
        Edit::Integer(number) => i64::try_from(number)
            .map(Json::from)
            .or_else(|_| u64::try_from(number).map(Json::from))
            .map_err(|_| TOO_LARGE.to_owned())?,
        Edit::Float(number) => serde_json::Number::from_f64(number)
            .map(Json::Number)
            .ok_or_else(|| "The number is out of range. Enter a finite value.".to_owned())?,
        Edit::List(items) => Json::Array(
            items
                .into_iter()
                .map(json_value)
                .collect::<Result<_, _>>()?,
        ),
    })
}

fn toml_value(edit: Edit) -> Result<Toml, String> {
    Ok(match edit {
        Edit::Bool(on) => Toml::from(on),
        Edit::Text(text) => Toml::from(text),
        Edit::Integer(number) => {
            Toml::from(i64::try_from(number).map_err(|_| TOO_LARGE.to_owned())?)
        }
        Edit::Float(number) => Toml::from(number),
        Edit::List(items) => Toml::Array(
            items
                .into_iter()
                .map(toml_value)
                .collect::<Result<_, _>>()?,
        ),
    })
}

fn json_scalar(value: &Json) -> Option<(String, Scalar)> {
    match value {
        Json::Bool(on) => Some((on.to_string(), Scalar::Bool)),
        Json::String(text) => Some((text.clone(), Scalar::Text)),
        Json::Number(number) if number.is_i64() || number.is_u64() => {
            Some((number.to_string(), Scalar::Integer))
        }
        Json::Number(number) => Some((number.to_string(), Scalar::Float)),
        Json::Null | Json::Array(_) | Json::Object(_) => None,
    }
}

fn json_node(key: &str, path: Vec<Step>, value: &Json) -> Node {
    let kind = match value {
        Json::Bool(on) => Kind::Leaf(Leaf::Bool(*on)),
        Json::String(text) => Kind::Leaf(Leaf::Text(text.clone())),
        Json::Number(_) => match json_scalar(value) {
            Some((text, kind)) => Kind::Leaf(Leaf::Number(text, kind)),
            None => Kind::Leaf(Leaf::Fixed(value.to_string())),
        },
        Json::Null => Kind::Leaf(Leaf::Fixed("null".to_owned())),
        Json::Array(items) => {
            let scalars: Option<Vec<_>> = items.iter().map(json_scalar).collect();
            match scalars.and_then(list) {
                Some(leaf) => Kind::Leaf(leaf),
                None => Kind::Group(
                    items
                        .iter()
                        .enumerate()
                        .map(|(index, item)| {
                            let path = [path.clone(), vec![Step::Index(index)]].concat();
                            json_node(&(index + 1).to_string(), path, item)
                        })
                        .collect(),
                ),
            }
        }
        Json::Object(map) => Kind::Group(
            map.iter()
                .map(|(child, item)| {
                    let path = [path.clone(), vec![Step::Key(child.clone())]].concat();
                    json_node(child, path, item)
                })
                .collect(),
        ),
    };

    Node {
        key: key.to_owned(),
        path,
        kind,
    }
}

fn list(items: Vec<(String, Scalar)>) -> Option<Leaf> {
    let kind = items.first().map_or(Scalar::Text, |(_, kind)| *kind);
    let same = items.iter().all(|(_, other)| *other == kind);

    same.then(|| Leaf::List(items.into_iter().map(|(text, _)| text).collect(), kind))
}

fn toml_scalar(value: &Toml) -> Option<(String, Scalar)> {
    match value {
        Toml::String(text) => Some((text.value().clone(), Scalar::Text)),
        Toml::Integer(number) => Some((number.value().to_string(), Scalar::Integer)),
        Toml::Float(number) => Some((number.value().to_string(), Scalar::Float)),
        Toml::Boolean(on) => Some((on.value().to_string(), Scalar::Bool)),
        Toml::Datetime(_) | Toml::Array(_) | Toml::InlineTable(_) => None,
    }
}

fn toml_item(key: &str, path: Vec<Step>, item: &Item) -> Option<Node> {
    let kind = match item {
        Item::None => return None,
        Item::Value(value) => return Some(toml_node(key, path, value)),
        Item::Table(table) => Kind::Group(
            table
                .iter()
                .filter_map(|(child, item)| {
                    let path = [path.clone(), vec![Step::Key(child.to_owned())]].concat();
                    toml_item(child, path, item)
                })
                .collect(),
        ),
        Item::ArrayOfTables(tables) => Kind::Group(
            tables
                .iter()
                .enumerate()
                .map(|(index, table)| {
                    let path = [path.clone(), vec![Step::Index(index)]].concat();
                    let children = table
                        .iter()
                        .filter_map(|(child, item)| {
                            let path = [path.clone(), vec![Step::Key(child.to_owned())]].concat();
                            toml_item(child, path, item)
                        })
                        .collect();
                    Node {
                        key: (index + 1).to_string(),
                        path,
                        kind: Kind::Group(children),
                    }
                })
                .collect(),
        ),
    };

    Some(Node {
        key: key.to_owned(),
        path,
        kind,
    })
}

fn toml_node(key: &str, path: Vec<Step>, value: &Toml) -> Node {
    let kind = match value {
        Toml::Boolean(on) => Kind::Leaf(Leaf::Bool(*on.value())),
        Toml::String(text) => Kind::Leaf(Leaf::Text(text.value().clone())),
        Toml::Integer(_) | Toml::Float(_) => match toml_scalar(value) {
            Some((text, kind)) => Kind::Leaf(Leaf::Number(text, kind)),
            None => Kind::Leaf(Leaf::Fixed(value.to_string())),
        },
        Toml::Datetime(time) => Kind::Leaf(Leaf::Fixed(time.value().to_string())),
        Toml::Array(items) => {
            let scalars: Option<Vec<_>> = items.iter().map(toml_scalar).collect();
            match scalars.and_then(list) {
                Some(leaf) => Kind::Leaf(leaf),
                None => Kind::Group(
                    items
                        .iter()
                        .enumerate()
                        .map(|(index, item)| {
                            let path = [path.clone(), vec![Step::Index(index)]].concat();
                            toml_node(&(index + 1).to_string(), path, item)
                        })
                        .collect(),
                ),
            }
        }
        Toml::InlineTable(table) => Kind::Group(
            table
                .iter()
                .map(|(child, item)| {
                    let path = [path.clone(), vec![Step::Key(child.to_owned())]].concat();
                    toml_node(child, path, item)
                })
                .collect(),
        ),
    };

    Node {
        key: key.to_owned(),
        path,
        kind,
    }
}
