//! The values of reading logic in an app with screens (full-apps FA-R291): each screen that names
//! it has them on its route, with the same types, as for a question (FA-R250).

use super::fault::{Bad, Faults};
use super::{App, Screen};
use crate::app_core::Place;

/// Checks each reading logic against the screens that name it, and the frame.
pub(super) fn fit(app: &mut App, faults: &mut Faults) {
    let mut warnings = Vec::new();
    for reading in &app.readings {
        let place = Place::Question(reading.name.clone());
        let fault = |wrong: String, fix: &str| {
            Bad::new(wrong, fix).at(&reading.file, Some(reading.line), Some(place.clone()))
        };
        let users: Vec<&Screen> = app
            .screens
            .iter()
            .filter(|screen| screen.questions.contains(&reading.name))
            .collect();
        let in_frame = app.frame.contains(&reading.name);
        if let Some(value) = reading.values.first() {
            let value = &value.name;
            if in_frame {
                faults.push(fault(
                    format!("`{value}` is a value, and reading logic of the frame takes none"),
                    "Use the reading logic in a screen only, or remove the value.",
                ));
            } else if users.is_empty() {
                faults.push(fault(
                    format!("`{value}` is a value, and no screen uses this reading logic"),
                    "Use it with `data.` in a screen whose route has the value, or remove the value.",
                ));
            }
        } else if users.is_empty() && !in_frame {
            warnings.push(fault(
                "no screen uses this reading logic".to_string(),
                "Use it with `data.` in a screen, or remove it.",
            ));
        }
        for screen in users {
            for value in &reading.values {
                let name = &value.name;
                match screen.values.iter().find(|own| own.name == *name) {
                    None => faults.push(fault(
                        format!(
                            "the screen `{}` uses this reading logic and has no value `{name}`",
                            screen.name
                        ),
                        "Add the value to the screen's route.",
                    )),
                    Some(own) if own.kind != value.kind => faults.push(fault(
                        format!(
                            "`{name}` is {} in the screen `{}` and {} in this reading logic",
                            own.kind.input_type(),
                            screen.name,
                            value.kind.input_type()
                        ),
                        "Give the value one type.",
                    )),
                    Some(_) => {}
                }
            }
        }
    }
    app.warnings.extend(warnings);
}

#[cfg(test)]
mod tests {
    use crate::app_files::{self, Files};

    fn read(frame: &str, route: &str, names: &str, header: &str) -> Result<Vec<String>, String> {
        let files: Files = [
            (
                "app.blocks",
                format!("root = Page(\"A\", [Nav([home]), {frame}screen])\n"),
            ),
            (
                "screens/home.blocks",
                format!("route home({route})\nscreen = Text({names})\n"),
            ),
            (
                "actions.sql",
                "-- name: a :free\ndelete from t;\n".to_string(),
            ),
            ("tables.sql", "create table t (x);\n".to_string()),
            (
                "logic/r.js",
                format!("// name: total {header}\nfunction total() {{ return 1 }}\n"),
            ),
        ]
        .map(|(name, text)| (name.to_string(), text))
        .into();
        app_files::read(&files)
            .map(|app| app.warnings.iter().map(ToString::to_string).collect())
            .map_err(|faults| faults[0].to_string())
    }

    /// FA-R291, with the rules of FA-R250.
    #[test]
    fn a_screen_has_each_value_of_its_reading_logic_with_its_type() {
        let ok = read("", "m: integer = 3", "data.total", "(m: integer) :read");
        assert_eq!(ok, Ok(Vec::new()));
        for (frame, route, names, header, words) in [
            (
                "",
                "",
                "data.total",
                "(m: integer) :read",
                "has no value `m`",
            ),
            (
                "",
                "m: text",
                "data.total",
                "(m: integer) :read",
                "`m` is string in the screen `home` and integer in this reading logic",
            ),
            (
                "Text(data.total), ",
                "",
                "\"x\"",
                "(m: integer) :read",
                "reading logic of the frame takes none",
            ),
            (
                "",
                "",
                "\"x\"",
                "(m: integer) :read",
                "no screen uses this reading logic",
            ),
        ] {
            let said = read(frame, route, names, header).unwrap_err();
            assert!(
                said.starts_with("logic/r.js, line 1, question total: "),
                "{said}"
            );
            assert!(said.contains(words), "{said}");
        }
        let unused = read("", "", "\"x\"", ":read").unwrap();
        assert!(
            unused[0].contains("no screen uses this reading logic"),
            "{unused:?}"
        );
    }
}
