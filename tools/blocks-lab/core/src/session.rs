//! Where the person is. Each menu entry is a context with its own trail of places, so leaving
//! Deals for People and coming back finds the same deal still open.
use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::app::App;

const TRAIL_MAX: usize = 50;

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub screen: String,
    pub params: Map<String, Value>,
}

impl Place {
    /// `person?id=42`: what a person can share and an agent can open.
    pub fn address(&self) -> String {
        let q: Vec<String> = self.params.iter()
            .map(|(k, v)| format!("{k}={}", v.as_str().map_or_else(|| v.to_string(), str::to_string)))
            .collect();
        if q.is_empty() { self.screen.clone() } else { format!("{}?{}", self.screen, q.join("&")) }
    }
}

pub struct Session {
    context: String,
    trails: BTreeMap<String, Vec<Place>>,
}

impl Session {
    pub fn from_json(v: &Value, app: &App) -> Session {
        let home = app.menu[0].clone();
        let mut trails = BTreeMap::new();
        for (context, places) in v["trails"].as_object().into_iter().flatten() {
            // A place whose screen is gone after an edit is dropped, and its values are checked again.
            let trail: Vec<Place> = places.as_array().into_iter().flatten()
                .filter_map(|p| place(p["screen"].as_str()?, p["params"].as_object()?, app).ok())
                .collect();
            if app.menu.contains(context) && !trail.is_empty() {
                trails.insert(context.clone(), trail);
            }
        }
        let context = v["context"].as_str().filter(|c| trails.contains_key(*c)).map(str::to_string);
        if context.is_none() {
            trails.entry(home.clone()).or_insert_with(|| vec![first(&home, app)]);
        }
        Session { context: context.unwrap_or(home), trails }
    }

    pub fn to_json(&self) -> Value {
        let trails: Map<String, Value> = self.trails.iter()
            .map(|(k, t)| (k.clone(), t.iter().map(|p| json!({"screen": p.screen, "params": p.params})).collect()))
            .collect();
        json!({ "context": self.context, "trails": trails })
    }

    pub fn place(&self) -> &Place {
        self.trails[&self.context].last().expect("a trail is never empty")
    }

    pub fn go(&mut self, screen: &str, values: &Map<String, Value>, app: &App) -> Result<(), String> {
        let to = place(screen, values, app)?;
        if app.menu.iter().any(|m| m == screen) && values.is_empty() {
            // The menu switches context. A second press on the same entry goes to its start.
            if self.context == screen {
                self.trails.insert(screen.into(), vec![to]);
            } else {
                self.context = screen.into();
                self.trails.entry(screen.into()).or_insert_with(|| vec![to]);
            }
            return Ok(());
        }
        let trail = self.trails.get_mut(&self.context).expect("the context has a trail");
        // The same screen with other values (a search, the next page) is not a new step for Back.
        let same_record = app.screens[screen].params.iter().all(|p| p.default.is_some());
        if same_record && trail.last().is_some_and(|p| p.screen == screen) {
            trail.pop();
        }
        if trail.last() != Some(&to) {
            trail.push(to);
        }
        if trail.len() > TRAIL_MAX {
            trail.remove(1);
        }
        Ok(())
    }

    pub fn back(&mut self) {
        let trail = self.trails.get_mut(&self.context).expect("the context has a trail");
        if trail.len() > 1 {
            trail.pop();
        }
    }

    /// `data.here` in a program.
    pub fn for_page(&self) -> Value {
        let mut m = self.place().params.clone();
        m.insert("screen".into(), json!(self.place().screen));
        m.insert("context".into(), json!(self.context));
        m.insert("back".into(), json!(self.trails[&self.context].len() > 1));
        Value::Object(m)
    }
}

fn first(screen: &str, app: &App) -> Place {
    place(screen, &Map::new(), app).expect("a menu screen has a default for each value (checked on read)")
}

/// Checks the values against the screen's route line and turns them into the right type.
fn place(screen: &str, values: &Map<String, Value>, app: &App) -> Result<Place, String> {
    let s = app.screens.get(screen).ok_or_else(|| {
        format!("no screen named {screen}. There is: {}", app.screens.keys().cloned().collect::<Vec<_>>().join(", "))
    })?;
    if let Some(extra) = values.keys().find(|k| !s.params.iter().any(|p| &p.name == *k)) {
        return Err(format!("screen {screen} takes no {extra}"));
    }
    Ok(Place { screen: screen.into(), params: crate::app::typed(&s.params, values, screen)? })
}
