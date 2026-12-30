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

/// A value of the page's data.
pub(super) fn value(data: &serde_json::Value) -> Value {
    match data {
        serde_json::Value::Array(items) => list(items.iter().map(value).collect()),
        serde_json::Value::Object(fields) => Value::from_object(Fields {
            fields: fields
                .iter()
                .map(|(name, v)| (name.clone(), value(v)))
                .collect(),
            text: OnceLock::new(),
        }),
        plain => Value::from_serialize(plain),
    }
}
