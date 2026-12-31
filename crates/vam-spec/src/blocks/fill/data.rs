//! The data of a part as the engine reads it. The engine counts a comparison as one step, and
//! would compare two long lists item by item. Here a list and a set of fields are compared by
//! their text, made once: a step stays cheap, whatever the two hold.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use minijinja::value::{DynObject, Enumerator, Object, ObjectRepr};
use minijinja::Value;

#[derive(Debug)]
struct List {
    items: Vec<Value>,
    text: OnceLock<String>,
}

impl List {
    fn text(&self) -> &str {
        // What can't be written is equal to nothing but itself.
        self.text.get_or_init(|| {
            serde_json::to_string(&self.items)
                .unwrap_or_else(|_| format!("{:p}", self.items.as_ptr()))
        })
    }
}

impl Object for List {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Seq
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        self.items.get(key.as_usize()?).cloned()
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        Enumerator::Seq(self.items.len())
    }

    fn custom_cmp(self: &Arc<Self>, other: &DynObject) -> Option<Ordering> {
        Some(self.text().cmp(other.downcast_ref::<List>()?.text()))
    }
}

#[derive(Debug)]
struct Fields {
    fields: BTreeMap<String, Value>,
    text: OnceLock<String>,
}

impl Fields {
    fn text(&self) -> &str {
        self.text.get_or_init(|| {
            serde_json::to_string(&self.fields).unwrap_or_else(|_| format!("{:p}", self))
        })
    }
}

impl Object for Fields {
    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        self.fields.get(key.as_str()?).cloned()
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        Enumerator::Values(
            self.fields
                .keys()
                .map(|k| Value::from(k.as_str()))
                .collect(),
        )
    }

    fn enumerator_len(self: &Arc<Self>) -> Option<usize> {
        Some(self.fields.len())
    }

    fn custom_cmp(self: &Arc<Self>, other: &DynObject) -> Option<Ordering> {
        Some(self.text().cmp(other.downcast_ref::<Fields>()?.text()))
    }
}

pub(super) fn list(items: Vec<Value>) -> Value {
    Value::from_object(List {
        items,
        text: OnceLock::new(),
    })
}

/// What stands for a null in a second try of a filling: each of its names is nothing again, so
/// reading through it is no missing name. A filter and a hole get it as null ([`plain`]).
#[derive(Debug)]
struct Null;

impl Object for Null {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Seq
    }

    fn get_value(self: &Arc<Self>, _key: &Value) -> Option<Value> {
        Some(Value::from_object(Null))
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        Enumerator::Seq(0)
    }
}

pub(super) fn plain(value: Value) -> Value {
    match value.downcast_object_ref::<Null>() {
        Some(_) => Value::from(()),
        None => value,
    }
}

pub(super) fn has_null(data: &serde_json::Value) -> bool {
    match data {
        serde_json::Value::Null => true,
        serde_json::Value::Array(items) => items.iter().any(has_null),
        serde_json::Value::Object(fields) => fields.values().any(has_null),
        _ => false,
    }
}

/// A value of the page's data.
pub(super) fn value(data: &serde_json::Value) -> Value {
    read(data, false)
}

/// [`value`], with each null as one that can be read through.
pub(super) fn through_nulls(data: &serde_json::Value) -> Value {
    read(data, true)
}

fn read(data: &serde_json::Value, through: bool) -> Value {
    match data {
        serde_json::Value::Array(items) => list(items.iter().map(|v| read(v, through)).collect()),
        serde_json::Value::Object(fields) => Value::from_object(Fields {
            fields: fields
                .iter()
                .map(|(name, v)| (name.clone(), read(v, through)))
                .collect(),
            text: OnceLock::new(),
        }),
        serde_json::Value::Null if through => Value::from_object(Null),
        plain => Value::from_serialize(plain),
    }
}
