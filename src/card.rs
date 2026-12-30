//! The lines of the battery card, with the headsets among them. The builtin
//! card is `modules/battery/ui/src/card.rs` in Mochi, and `lines` follows its
//! `lines` and `shown`. A `.json` view can't choose lines or cut a long name,
//! so this does.

use mochi_sdk::{Value, json};
use serde::Deserialize;

/// How many lines fit in a control center card, and how many under the
/// laptop's own level.
const ROOM: usize = 6;
const ROOM_UNDER_LEVEL: usize = 4;
/// How long a name can be before its level, in letters like `a`, and when a
/// bolt takes some of the place.
const NAME: f32 = 30.0;
const NAME_CHARGING: f32 = 28.5;

/// What the battery module publishes, as far as the card needs it.
#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Battery {
    /// Whether the computer has a battery itself.
    present: bool,
    batteries: Vec<Own>,
    devices: Vec<Line>,
}

/// One of a laptop's batteries.
#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Own {
    name: String,
    level: f64,
    charging: bool,
}

/// A battery, or a device that reports its own.
#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Line {
    pub id: String,
    pub name: String,
    /// Empty for one of the laptop's batteries: the card draws a battery.
    pub icon: String,
    pub level: f64,
    pub charging: bool,
    pub low: bool,
}

impl Battery {
    /// The module's state. One that's off publishes nothing, and has no
    /// batteries and no devices.
    pub fn read(state: &Value) -> Self {
        Self::deserialize(state).unwrap_or_default()
    }

    /// Whether UPower lists a device under this name.
    pub fn lists(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.devices
            .iter()
            .any(|device| device.name.to_lowercase() == name)
    }

    /// Whether the battery card has nothing of its own, and steps aside.
    fn hides_its_card(&self) -> bool {
        !self.present && self.devices.is_empty()
    }
}

/// The lines under the laptop's level: each of its batteries when it has
/// several, UPower's devices, then the headsets UPower doesn't list. Without
/// room for all, the batteries go first, then the devices that aren't low,
/// and the last line says how many more there are.
pub fn lines(battery: &Battery, headsets: Vec<Line>) -> Vec<Value> {
    let room = if battery.present {
        ROOM_UNDER_LEVEL
    } else {
        ROOM
    };
    let mut devices = battery.devices.clone();
    devices.extend(
        headsets
            .into_iter()
            .filter(|headset| !battery.lists(&headset.name)),
    );
    let batteries: &[Own] = match battery.batteries.len() {
        0 | 1 => &[],
        _ => &battery.batteries,
    };
    if batteries.len() + devices.len() <= room {
        let batteries = batteries.iter().map(|own| Line {
            id: own.name.clone(),
            name: own.name.clone(),
            level: own.level,
            charging: own.charging,
            ..Line::default()
        });
        return batteries
            .chain(devices)
            .map(|line| line.payload())
            .collect();
    }
    if devices.len() <= room {
        return devices.iter().map(Line::payload).collect();
    }
    // The sort keeps the order among the low ones, and among the others.
    devices.sort_by_key(|device| !device.low);
    let more = devices.len() - (room - 1);
    let mut lines: Vec<Value> = devices[..room - 1].iter().map(Line::payload).collect();
    lines.push(json!({ "id": "more", "name": format!("{more} more"), "more": true }));
    lines
}

/// Whether the headsets need a card of their own: the battery card would
/// step aside, since it can't see that there are any.
pub fn alone(battery: &Battery, headsets: usize) -> bool {
    headsets > 0 && battery.hides_its_card()
}

impl Line {
    fn payload(&self) -> Value {
        let room = if self.charging { NAME_CHARGING } else { NAME };
        json!({
            "id": self.id,
            "name": shortened(&self.name, room),
            "icon": self.icon,
            "level": self.level.round() as u32,
            "charging": self.charging,
            "low": self.low,
        })
    }
}

/// `text`, cut with an ellipsis when it's wider than `room`, in letters like
/// `a`: a view draws a long text over what's next to it.
fn shortened(text: &str, room: f32) -> String {
    let width = |c: char| match c {
        'f' | 'i' | 'j' | 'l' | 'r' | 't' | '.' | ',' | ':' | ' ' | '-' => 0.6,
        'm' | 'w' | 'M' | 'W' | '@' => 1.6,
        c if c.is_uppercase() => 1.3,
        c if c >= '\u{2e80}' => 1.9,
        _ => 1.0,
    };
    let mut left = room;
    for (at, c) in text.char_indices() {
        left -= width(c);
        if left < 0.0 {
            return format!("{}…", text[..at].trim_end());
        }
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, low: bool) -> Value {
        json!({
            "id": format!("/{name}"), "name": name, "kind": "Mouse", "icon": "mouse",
            "level": 40, "charging": false, "low": low, "left": null
        })
    }

    fn headset(name: &str, low: bool) -> Line {
        Line {
            id: format!("headsetcontrol:{name}"),
            name: name.into(),
            icon: "headset_mic".into(),
            level: 26.0,
            charging: false,
            low,
        }
    }

    fn named(lines: &[Value]) -> Vec<&str> {
        lines
            .iter()
            .map(|line| line["name"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn the_headset_goes_under_the_mouse() {
        let battery = Battery::read(&json!({
            "present": false, "batteries": [], "devices": [device("MX Master 3", false)], "wavy": true
        }));
        let shown = lines(&battery, vec![headset("PRO X", true)]);
        assert_eq!(named(&shown), ["MX Master 3", "PRO X"]);
        assert_eq!(
            shown[1],
            json!({
                "id": "headsetcontrol:PRO X", "name": "PRO X", "icon": "headset_mic",
                "level": 26, "charging": false, "low": true
            })
        );
        assert!(!alone(&battery, 1));
    }

    #[test]
    fn a_headset_upower_lists_is_there_once() {
        let battery = Battery::read(&json!({ "devices": [device("pro x", false)] }));
        assert_eq!(
            named(&lines(&battery, vec![headset("PRO X", false)])),
            ["pro x"]
        );
    }

    #[test]
    fn the_headsets_have_their_own_card_when_the_battery_card_steps_aside() {
        // The battery module is off, or has nothing to say.
        for state in [
            Value::Null,
            json!({ "present": false, "batteries": [], "devices": [] }),
        ] {
            let battery = Battery::read(&state);
            assert!(alone(&battery, 1));
            assert!(!alone(&battery, 0));
            assert_eq!(
                named(&lines(&battery, vec![headset("PRO X", false)])),
                ["PRO X"]
            );
        }
        let laptop = Battery::read(&json!({ "present": true, "level": 57 }));
        assert!(!alone(&laptop, 1));
    }

    #[test]
    fn a_laptop_with_two_batteries_lists_them_first() {
        let own = |count: usize| {
            let batteries: Vec<Value> = (1..=count)
                .map(|n| json!({ "name": format!("Battery {n}"), "level": 60, "charging": n == 2 }))
                .collect();
            json!({ "present": true, "batteries": batteries, "devices": [device("Mouse", false)] })
        };
        let shown = lines(&Battery::read(&own(2)), vec![headset("PRO X", false)]);
        assert_eq!(named(&shown), ["Battery 1", "Battery 2", "Mouse", "PRO X"]);
        assert_eq!(shown[1]["icon"], "");
        assert_eq!(shown[1]["charging"], true);
        // The level above already says how much one battery has.
        let shown = lines(&Battery::read(&own(1)), Vec::new());
        assert_eq!(named(&shown), ["Mouse"]);
    }

    #[test]
    fn without_room_the_low_ones_stay_and_the_rest_are_counted() {
        let crowd = |present: bool, devices: usize| {
            let devices: Vec<Value> = (0..devices)
                .map(|n| device(&format!("d{n}"), n == 3))
                .collect();
            Battery::read(&json!({
                "present": present,
                "batteries": [{ "name": "Battery 1" }, { "name": "Battery 2" }],
                "devices": devices
            }))
        };
        // The devices fit without the batteries.
        let shown = lines(&crowd(true, 3), vec![headset("PRO X", false)]);
        assert_eq!(named(&shown), ["d0", "d1", "d2", "PRO X"]);
        let shown = lines(&crowd(true, 4), vec![headset("PRO X", true)]);
        assert_eq!(named(&shown), ["d3", "PRO X", "d0", "2 more"]);
        assert_eq!(shown[3]["more"], true);
        // More room without a level on top.
        let shown = lines(&crowd(false, 6), Vec::new());
        assert_eq!(named(&shown), ["d0", "d1", "d2", "d3", "d4", "d5"]);
        let shown = lines(&crowd(false, 6), vec![headset("PRO X", false)]);
        assert_eq!(named(&shown), ["d3", "d0", "d1", "d2", "d4", "2 more"]);
    }

    #[test]
    fn a_long_name_is_cut_before_the_level() {
        let name = "PRO X Wireless Gaming Headset";
        let mut line = headset(name, false);
        assert_eq!(line.payload()["name"], name);
        line.name = "SteelSeries Arctis Nova Pro Wireless".into();
        assert_eq!(line.payload()["name"], "SteelSeries Arctis Nova Pro Wirel…");
        line.charging = true;
        assert_eq!(line.payload()["name"], "SteelSeries Arctis Nova Pro Wir…");
    }
}
