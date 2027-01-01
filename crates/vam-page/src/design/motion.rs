//! Motion that ends (full-apps FA-R335, FA-R340): read from what the parser typed.

use super::value::{typed, wrong, Wrong, PROPERTIES};
use lightningcss::properties::animation::{
    AnimationDirection, AnimationIterationCount, AnimationName, AnimationPlayState,
    AnimationTimeline,
};
use lightningcss::properties::{Property, PropertyId};

/// The longest that a motion takes, its delay included, in milliseconds.
pub(super) const LONGEST: f32 = 2000.0;
const MOST_TIMES: f32 = 3.0;

/// Words of the `animation` short form, which can't be the name of keyframes.
pub(super) const WORDS: [&str; 24] = [
    "none",
    "inherit",
    "initial",
    "unset",
    "revert",
    "revert-layer",
    "default",
    "infinite",
    "normal",
    "reverse",
    "alternate",
    "alternate-reverse",
    "running",
    "paused",
    "forwards",
    "backwards",
    "both",
    "linear",
    "ease",
    "ease-in",
    "ease-out",
    "ease-in-out",
    "step-start",
    "step-end",
];

/// What one value of a motion says.
#[derive(Debug, Default)]
pub(super) struct Said {
    /// The keyframes it names.
    pub(super) names: Vec<String>,
    /// Delay, one run and runs of each item of a short form.
    pub(super) items: Vec<(f32, f32, f32)>,
    /// What a long form says, for a short or long form of another rule to add up with.
    pub(super) delay: f32,
    pub(super) duration: f32,
    pub(super) count: f32,
    /// A long form of a time or a count.
    pub(super) long: bool,
    /// Runs backwards at times.
    pub(super) turns: bool,
}

fn too_long(total: f32) -> Wrong {
    wrong(
        format!("the motion takes {}s, at most 2s", total / 1000.0),
        "shorten it, its delay or its repeats",
    )
}

fn delay(ms: f32) -> Result<f32, Wrong> {
    if ms.is_finite() && ms >= 0.0 {
        Ok(ms)
    } else {
        Err(wrong("a time of a motion is below 0", "write 0 or more"))
    }
}

fn times(count: &AnimationIterationCount) -> Result<f32, Wrong> {
    match count {
        AnimationIterationCount::Number(n)
            if (1.0..=MOST_TIMES).contains(n) && n.fract() == 0.0 =>
        {
            Ok(*n)
        }
        AnimationIterationCount::Number(n) => Err(wrong(
            format!("`{n}` repeats are not allowed"),
            "repeat a whole number of times, 1 to 3",
        )),
        AnimationIterationCount::Infinite => Err(wrong(
            "`infinite` motion is not allowed",
            "repeat at most 3 times",
        )),
    }
}

fn keyframes(name: &AnimationName<'_>, said: &mut Said) {
    match name {
        AnimationName::None => {}
        AnimationName::Ident(ident) => said.names.push(ident.0.to_string()),
        AnimationName::String(text) => said.names.push(text.to_string()),
    }
}

/// Whether a transition names a property, `all` or `none`. The parser takes every other word for
/// the name of one, and a browser may read more in it.
fn changes(id: &PropertyId<'_>) -> Result<(), Wrong> {
    let name = id.name();
    let known = !matches!(id, PropertyId::Custom(_))
        || name == "none"
        || name.starts_with("--")
        || PROPERTIES.contains(&name);
    if known {
        Ok(())
    } else {
        Err(wrong(
            format!("`{name}` is no property that a `transition` can name"),
            "name a property, such as `color`, or `all`",
        ))
    }
}

/// Reads a value of `animation…` or `transition…`, with house names already put as values.
pub(super) fn read(name: &str, value: &str) -> Result<Said, Wrong> {
    let mut said = Said::default();
    let unreadable = || {
        wrong(
            format!("`{value}` is no value of `{name}` that can be read"),
            "write a plain value",
        )
    };
    let property = typed(name, value).ok_or_else(unreadable)?;
    match &property {
        Property::Animation(list, _) => {
            for one in list {
                keyframes(&one.name, &mut said);
                if one.play_state != AnimationPlayState::Running {
                    return Err(wrong("a paused motion is not allowed", "remove `paused`"));
                }
                if one.timeline != AnimationTimeline::Auto {
                    return Err(wrong(
                        "a motion can't follow a scroll or a view",
                        "give it a time",
                    ));
                }
                said.turns |= one.direction != AnimationDirection::Normal;
                let wait = delay(one.delay.to_ms())?;
                let run = delay(one.duration.to_ms())?;
                said.items.push((wait, run, times(&one.iteration_count)?));
            }
        }
        Property::AnimationName(list, _) => {
            list.iter().for_each(|n| keyframes(n, &mut said));
        }
        Property::AnimationDuration(list, _) => {
            said.long = true;
            for time in list {
                said.duration = said.duration.max(delay(time.to_ms())?);
            }
        }
        Property::AnimationDelay(list, _) => {
            said.long = true;
            for time in list {
                said.delay = said.delay.max(delay(time.to_ms())?);
            }
        }
        Property::AnimationIterationCount(list, _) => {
            said.long = true;
            for count in list {
                said.count = said.count.max(times(count)?);
            }
        }
        Property::AnimationDirection(list, _) => {
            said.turns = list.iter().any(|d| *d != AnimationDirection::Normal);
        }
        Property::Transition(list, _) => {
            for one in list {
                changes(&one.property)?;
                let wait = delay(one.delay.to_ms())?;
                let run = delay(one.duration.to_ms())?;
                said.items.push((wait, run, 1.0));
            }
        }
        Property::TransitionDuration(list, _) => {
            said.long = true;
            for time in list {
                said.duration = said.duration.max(delay(time.to_ms())?);
            }
        }
        Property::TransitionDelay(list, _) => {
            said.long = true;
            for time in list {
                said.delay = said.delay.max(delay(time.to_ms())?);
            }
        }
        Property::TransitionProperty(list, _) => list.iter().try_for_each(changes)?,
        // Words and curves, which take no time.
        Property::TransitionTimingFunction(..)
        | Property::AnimationTimingFunction(..)
        | Property::AnimationFillMode(..) => {}
        other => {
            let shown = other.value_to_css_string(Default::default());
            return Err(wrong(
                format!("`{}` can't be read", shown.unwrap_or_default()),
                "write a plain value",
            ));
        }
    }
    for (wait, run, count) in &said.items {
        let total = wait + run * count;
        if !total.is_finite() || total > LONGEST {
            return Err(too_long(total));
        }
    }
    Ok(said)
}

/// The times of a kind of motion over the whole design, as long forms of one rule add to the
/// short forms of another.
#[derive(Debug, Default)]
pub(super) struct Sum {
    delay: f32,
    duration: f32,
    count: f32,
    long: bool,
}

impl Sum {
    pub(super) fn add(&mut self, said: &Said) {
        self.long |= said.long;
        self.delay = self.delay.max(said.delay);
        self.duration = self.duration.max(said.duration);
        self.count = self.count.max(said.count);
        for (wait, run, count) in &said.items {
            self.delay = self.delay.max(*wait);
            self.duration = self.duration.max(*run);
            self.count = self.count.max(*count);
        }
    }

    pub(super) fn check(&self) -> Result<(), Wrong> {
        let total = self.delay + self.duration * self.count.max(1.0);
        if self.long && (!total.is_finite() || total > LONGEST) {
            return Err(wrong(
                format!(
                    "the long forms of the motions add up to {}s, at most 2s",
                    total / 1000.0
                ),
                "write each motion in one short form, or shorten the times",
            ));
        }
        Ok(())
    }
}
