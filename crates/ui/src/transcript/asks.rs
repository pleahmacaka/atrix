use std::collections::BTreeMap;

use agent_client_protocol::v1::schema::{
    CreateElicitationRequest, ElicitationAction, ElicitationContentValue, ElicitationMode,
    ElicitationPropertySchema, ElicitationScope, EnumOption, MultiSelectItems,
};

const GENERIC: &str = "Please answer the following questions.";

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub key: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub choices: Vec<Choice>,
    pub multi: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub value: String,
    pub title: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub title: Option<String>,
    pub text: String,
}

impl Field {
    fn label(&self, value: &str) -> String {
        self.choices
            .iter()
            .find(|choice| choice.value == value)
            .map_or(value, |choice| choice.title.as_str())
            .to_owned()
    }

    fn said(&self, value: &ElicitationContentValue) -> String {
        match value {
            ElicitationContentValue::String(value) => self.label(value),
            ElicitationContentValue::StringArray(values) => values
                .iter()
                .map(|value| self.label(value))
                .collect::<Vec<_>>()
                .join(", "),
            ElicitationContentValue::Integer(value) => value.to_string(),
            ElicitationContentValue::Number(value) => value.to_string(),
            ElicitationContentValue::Boolean(value) => value.to_string(),
            _ => String::new(),
        }
    }
}

pub(super) fn fields(req: &CreateElicitationRequest) -> Vec<Field> {
    match &req.mode {
        ElicitationMode::Form(form) => form
            .requested_schema
            .properties
            .iter()
            .filter_map(|(key, schema)| field(key, schema))
            .collect(),
        _ => Vec::new(),
    }
}

pub(super) fn heading(message: String, fields: &[Field]) -> String {
    let own = fields
        .iter()
        .any(|field| !field.choices.is_empty() && field.description.is_some());

    if own && message.trim() == GENERIC {
        String::new()
    } else {
        message
    }
}

pub(super) fn caller(req: &CreateElicitationRequest) -> Option<String> {
    match req.scope() {
        ElicitationScope::Session(scope) => Some(scope.tool_call_id.as_ref()?.0.to_string()),
        _ => None,
    }
}

pub(super) fn replies(fields: &[Field], action: &ElicitationAction) -> Vec<Reply> {
    let ElicitationAction::Accept(accept) = action else {
        return Vec::new();
    };
    let none = BTreeMap::new();
    let content = accept.content.as_ref().unwrap_or(&none);
    let mut replies: Vec<(&str, Reply)> = Vec::new();

    for field in fields {
        let Some(text) = content.get(&field.key).map(|value| field.said(value)) else {
            continue;
        };
        let asked = fields
            .iter()
            .filter(|_| field.choices.is_empty())
            .find(|owner| !owner.choices.is_empty() && field.key.starts_with(&owner.key))
            .unwrap_or(field);
        match replies.iter_mut().find(|(key, _)| *key == asked.key) {
            Some((_, reply)) => reply.text = format!("{}, {text}", reply.text),
            None => replies.push((
                &asked.key,
                Reply {
                    title: asked.title.clone(),
                    text,
                },
            )),
        }
    }

    replies.into_iter().map(|(_, reply)| reply).collect()
}

fn field(key: &str, schema: &ElicitationPropertySchema) -> Option<Field> {
    let (title, description, choices, multi) = match schema {
        ElicitationPropertySchema::String(text) => {
            let choices = match (&text.one_of, &text.enum_values) {
                (Some(options), _) => options.iter().map(choice).collect(),
                (None, Some(values)) => values.iter().map(|value| plain(value)).collect(),
                (None, None) => Vec::new(),
            };
            (text.title.clone(), text.description.clone(), choices, false)
        }
        ElicitationPropertySchema::Array(list) => {
            let choices = match &list.items {
                MultiSelectItems::Titled(items) => items.options.iter().map(choice).collect(),
                MultiSelectItems::String(items) => {
                    items.values.iter().map(|value| plain(value)).collect()
                }
                _ => return None,
            };
            (list.title.clone(), list.description.clone(), choices, true)
        }
        _ => return None,
    };

    Some(Field {
        key: key.to_owned(),
        title,
        description,
        choices,
        multi,
    })
}

fn choice(option: &EnumOption) -> Choice {
    Choice {
        value: option.value.clone(),
        title: option.title.clone(),
        description: option.description.clone(),
    }
}

fn plain(value: &str) -> Choice {
    Choice {
        value: value.to_owned(),
        title: value.to_owned(),
        description: None,
    }
}
