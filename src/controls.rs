//! What can be set on a headset, which headsets are on, and the values last
//! set through Mochi: most headsets can't say what theirs are.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use mochi_sdk::Value;

use crate::KEPT_THROUGH;

/// A setting of the headset, one `headsetcontrol` option each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Control {
    /// How loud you hear your own voice.
    Sidetone,
    /// Minutes without sound before the headset turns itself off.
    AutoOff,
    Lights,
    VoicePrompts,
}

impl Control {
    pub const ALL: [Self; 4] = [
        Self::Sidetone,
        Self::AutoOff,
        Self::Lights,
        Self::VoicePrompts,
    ];

    /// Its name in the saved file and in the published state.
    pub fn key(self) -> &'static str {
        match self {
            Self::Sidetone => "sidetone",
            Self::AutoOff => "auto_off",
            Self::Lights => "lights",
            Self::VoicePrompts => "voice_prompts",
        }
    }

    /// Its name in a sentence.
    pub fn label(self) -> &'static str {
        match self {
            Self::Sidetone => "sidetone",
            Self::AutoOff => "automatic power-off",
            Self::Lights => "lights",
            Self::VoicePrompts => "voice prompts",
        }
    }

    /// The action that sets it, with the argument that has its value.
    pub fn of_action(action: &str) -> Option<(Self, &'static str)> {
        match action {
            "sidetone" => Some((Self::Sidetone, "level")),
            "auto-off" => Some((Self::AutoOff, "minutes")),
            "lights" => Some((Self::Lights, "state")),
            "voice-prompts" => Some((Self::VoicePrompts, "state")),
            _ => None,
        }
    }

    pub fn capability(self) -> &'static str {
        match self {
            Self::Sidetone => "CAP_SIDETONE",
            Self::AutoOff => "CAP_INACTIVE_TIME",
            Self::Lights => "CAP_LIGHTS",
            Self::VoicePrompts => "CAP_VOICE_PROMPTS",
        }
    }

    pub fn flag(self) -> &'static str {
        match self {
            Self::Sidetone => "-s",
            Self::AutoOff => "-i",
            Self::Lights => "-l",
            Self::VoicePrompts => "-v",
        }
    }

    /// The highest value `headsetcontrol` takes; the lowest is 0.
    pub fn max(self) -> u8 {
        match self {
            Self::Sidetone => 128,
            Self::AutoOff => 90,
            Self::Lights | Self::VoicePrompts => 1,
        }
    }

    /// `value` in words, as the actions print it.
    pub fn text(self, value: Option<u8>) -> String {
        match (self, value) {
            (_, None) => "not set".to_owned(),
            (Self::AutoOff, Some(0)) => "never".to_owned(),
            (Self::AutoOff, Some(minutes)) => format!("{minutes} min"),
            (Self::Sidetone, Some(level)) => level.to_string(),
            (_, Some(0)) => "off".to_owned(),
            (_, Some(_)) => "on".to_owned(),
        }
    }
}

/// A headset that's plugged in, on or off.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// `046d:0aba`, the USB vendor and product, as `headsetcontrol -d`
    /// takes it.
    pub id: String,
    pub name: String,
    pub controls: Vec<Control>,
    /// It reports a battery, which tells whether it's on.
    pub has_battery: bool,
    /// Whether it's on; `None` when this reading couldn't tell.
    pub on: Option<bool>,
}

/// The headsets in `headsetcontrol`'s JSON, or `None` when it printed none.
/// One without a battery to ask counts as on while it's plugged in.
pub fn parse(output: &[u8]) -> Option<Vec<Device>> {
    let json = serde_json::from_slice::<Value>(output).ok()?;
    let mut devices: Vec<Device> = json["devices"]
        .as_array()?
        .iter()
        .filter_map(|device| {
            let id = format!(
                "{:04x}:{:04x}",
                usb_id(&device["id_vendor"])?,
                usb_id(&device["id_product"])?
            );
            let has = |capability: &str| {
                device["capabilities"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(|one| one == capability))
            };
            let has_battery = has("CAP_BATTERY_STATUS");
            let on = match device["battery"]["status"].as_str() {
                _ if !has_battery => Some(true),
                Some("BATTERY_AVAILABLE" | "BATTERY_CHARGING") => Some(true),
                Some("BATTERY_UNAVAILABLE") => Some(false),
                _ => None,
            };
            Some(Device {
                id,
                name: crate::name(device),
                controls: Control::ALL
                    .into_iter()
                    .filter(|control| has(control.capability()))
                    .collect(),
                has_battery,
                on,
            })
        })
        .collect();
    devices.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    Some(devices)
}

/// `0x046d` as a number. 0 would mean any headset to `headsetcontrol -d`.
fn usb_id(value: &Value) -> Option<u16> {
    let text = value.as_str()?.trim();
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u16::from_str_radix(digits, 16).ok().filter(|id| *id != 0)
}

/// The headsets plugged in, reading after reading.
#[derive(Debug, Default)]
pub struct Devices {
    list: Vec<Device>,
    /// Readings in a row that couldn't tell whether a headset is on, by id.
    misses: BTreeMap<String, u32>,
}

impl Devices {
    /// Takes in a reading, `None` when it failed as a whole. Returns the
    /// ids of the headsets that are on now and weren't before. A headset
    /// stays as it was through `KEPT_THROUGH` readings that can't tell.
    pub fn apply(&mut self, reading: Option<Vec<Device>>) -> Vec<String> {
        let mut list = reading.unwrap_or_else(|| {
            let unknown = |device: &Device| Device {
                on: None,
                ..device.clone()
            };
            self.list.iter().map(unknown).collect()
        });
        let mut back = Vec::new();
        for device in &mut list {
            let was_on = self.is_on(&device.id);
            if device.on.is_some() {
                self.misses.remove(&device.id);
            } else {
                let misses = self.misses.entry(device.id.clone()).or_default();
                *misses += 1;
                device.on = Some(was_on && *misses <= KEPT_THROUGH);
            }
            if device.on == Some(true) && !was_on {
                back.push(device.id.clone());
            }
        }
        self.misses
            .retain(|id, _| list.iter().any(|device| &device.id == id));
        self.list = list;
        back
    }

    pub fn get(&self, id: &str) -> Option<&Device> {
        self.list.iter().find(|device| device.id == id)
    }

    fn is_on(&self, id: &str) -> bool {
        self.get(id).is_some_and(|device| device.on == Some(true))
    }

    /// The headsets that are on.
    pub fn on(&self) -> impl Iterator<Item = &Device> {
        self.list.iter().filter(|device| device.on == Some(true))
    }

    /// The headsets with `control`, on or off: all, or those `wanted`
    /// names by id or by a part of their name.
    pub fn with(&self, control: Control, wanted: Option<&str>) -> Vec<&Device> {
        let wanted = wanted.map(str::to_lowercase);
        self.list
            .iter()
            .filter(|device| device.controls.contains(&control))
            .filter(|device| match &wanted {
                None => true,
                Some(text) => &device.id == text || device.name.to_lowercase().contains(text),
            })
            .collect()
    }

    /// The one headset that's on to set `control` on.
    pub fn target(&self, control: Control, wanted: Option<&str>) -> Result<&Device, String> {
        let found = self.with(control, wanted);
        let on: Vec<&Device> = found
            .iter()
            .copied()
            .filter(|device| device.on == Some(true))
            .collect();
        match (on.as_slice(), found.first()) {
            ([device], _) => Ok(device),
            ([], Some(device)) => Err(format!("{} is off: turn it on first", device.name)),
            ([], None) => Err(self.none_with(control, wanted)),
            (several, _) => Err(format!(
                "Several headsets are on: add one of {}",
                several
                    .iter()
                    .map(|device| format!("{} ({})", device.id, device.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Why no headset answers to `control` and `wanted`.
    pub fn none_with(&self, control: Control, wanted: Option<&str>) -> String {
        match wanted {
            Some(wanted) => format!("No headset called {wanted:?} has {}", control.label()),
            None => format!(
                "No headset with {} found: plug it in, and check that headsetcontrol lists it",
                control.label()
            ),
        }
    }
}

/// The values last set through Mochi that the headset took, by headset id.
#[derive(Debug, Default)]
pub struct Saved {
    path: PathBuf,
    values: BTreeMap<String, BTreeMap<&'static str, u8>>,
}

impl Saved {
    /// The saved values in `path`: none when it's missing or broken. What
    /// this version doesn't know, or is out of range, is left out.
    pub fn load(path: PathBuf) -> Self {
        let mut values: BTreeMap<String, BTreeMap<&'static str, u8>> = BTreeMap::new();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("reading {}: {error}", path.display());
                }
                return Self { path, values };
            }
        };
        match serde_json::from_str::<BTreeMap<String, BTreeMap<String, Value>>>(&text) {
            Ok(read) => {
                for (id, settings) in read {
                    for control in Control::ALL {
                        let value = settings
                            .get(control.key())
                            .and_then(Value::as_u64)
                            .and_then(|value| u8::try_from(value).ok())
                            .filter(|value| *value <= control.max());
                        if let Some(value) = value {
                            values
                                .entry(id.clone())
                                .or_default()
                                .insert(control.key(), value);
                        }
                    }
                }
            }
            Err(error) => eprintln!("{} is broken, ignored: {error}", path.display()),
        }
        Self { path, values }
    }

    pub fn get(&self, id: &str, control: Control) -> Option<u8> {
        self.values.get(id)?.get(control.key()).copied()
    }

    /// Keeps `value`, in memory even when the file can't be written.
    pub fn set(&mut self, id: &str, control: Control, value: u8) -> std::io::Result<()> {
        let before = self
            .values
            .entry(id.to_owned())
            .or_default()
            .insert(control.key(), value);
        if before == Some(value) {
            return Ok(());
        }
        store(&self.path, &serde_json::to_vec_pretty(&self.values)?)
    }
}

/// Writes a file next to `path`, then puts it in its place.
fn store(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = path.with_extension("json.new");
    let mut file = std::fs::File::create(&new)?;
    file.write_all(contents)?;
    file.sync_all()?;
    std::fs::rename(&new, path)
}

/// `$XDG_STATE_HOME/mochi/headset.json`.
pub fn state_file() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        });
    base.join("mochi/headset.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, on: Option<bool>) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            controls: vec![Control::Sidetone, Control::AutoOff],
            has_battery: true,
            on,
        }
    }

    #[test]
    fn offers_what_the_capabilities_say() {
        let output = br#"{"devices": [
            {"product": "PRO X", "id_vendor": "0x046d", "id_product": "0x0aba",
             "capabilities": ["CAP_SIDETONE", "CAP_BATTERY_STATUS", "CAP_INACTIVE_TIME"],
             "battery": {"status": "BATTERY_UNAVAILABLE", "level": -1}},
            {"device": "Elo", "id_vendor": "0x1e7d", "id_product": "0x3a37",
             "capabilities": ["CAP_LIGHTS", "CAP_EQUALIZER"]},
            {"device": "No ids", "capabilities": ["CAP_SIDETONE"]}
        ]}"#;
        let devices = parse(output).unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].id, "1e7d:3a37");
        assert_eq!(devices[0].controls, [Control::Lights]);
        // No battery to ask: on while it's plugged in.
        assert_eq!(devices[0].on, Some(true));
        assert_eq!(devices[1], device("046d:0aba", "PRO X", Some(false)));
        assert_eq!(parse(b"nonsense"), None);
    }

    #[test]
    fn says_which_headsets_came_back() {
        let on = || Some(vec![device("1:1", "A", Some(true))]);
        let off = || Some(vec![device("1:1", "A", Some(false))]);
        let unclear = || Some(vec![device("1:1", "A", None)]);
        let mut devices = Devices::default();
        assert_eq!(devices.apply(on()), ["1:1"]);
        assert!(devices.apply(on()).is_empty());
        // Two readings that can't tell change nothing.
        assert!(devices.apply(unclear()).is_empty());
        assert!(devices.apply(None).is_empty());
        assert_eq!(devices.on().count(), 1);
        assert!(devices.apply(on()).is_empty());
        // Three take it off, so it can come back.
        for _ in 0..3 {
            assert!(devices.apply(None).is_empty());
        }
        assert_eq!(devices.on().count(), 0);
        assert!(devices.apply(unclear()).is_empty());
        assert_eq!(devices.apply(on()), ["1:1"]);
        // Turned off, or unplugged.
        assert!(devices.apply(off()).is_empty());
        assert_eq!(devices.apply(on()), ["1:1"]);
        assert!(devices.apply(Some(Vec::new())).is_empty());
        assert_eq!(devices.apply(on()), ["1:1"]);
    }

    #[test]
    fn picks_the_headset_to_set() {
        let mut devices = Devices::default();
        let target = |devices: &Devices, wanted| {
            devices
                .target(Control::Sidetone, wanted)
                .map(|device| device.id.clone())
        };
        assert!(target(&devices, None).unwrap_err().contains("plug it in"));
        devices.apply(Some(vec![
            device("1:1", "Arctis", Some(true)),
            device("2:2", "PRO X", Some(false)),
        ]));
        assert_eq!(target(&devices, None).unwrap(), "1:1");
        assert_eq!(
            target(&devices, Some("pro")).unwrap_err(),
            "PRO X is off: turn it on first"
        );
        devices.apply(Some(vec![
            device("1:1", "Arctis", Some(true)),
            device("2:2", "PRO X", Some(true)),
        ]));
        assert!(target(&devices, None).unwrap_err().contains("2:2 (PRO X)"));
        assert_eq!(target(&devices, Some("2:2")).unwrap(), "2:2");
        assert_eq!(target(&devices, Some("arctis")).unwrap(), "1:1");
        assert!(target(&devices, Some("sony")).is_err());
        assert!(devices.target(Control::Lights, None).is_err());
    }

    #[test]
    fn keeps_the_values_across_restarts() {
        let dir = std::env::temp_dir().join(format!("mochi-headset-saved-{}", std::process::id()));
        let path = dir.join("mochi/headset.json");
        let mut saved = Saved::load(path.clone());
        assert_eq!(saved.get("1:1", Control::Sidetone), None);
        saved.set("1:1", Control::Sidetone, 40).unwrap();
        saved.set("1:1", Control::AutoOff, 0).unwrap();
        let saved = Saved::load(path.clone());
        assert_eq!(saved.get("1:1", Control::Sidetone), Some(40));
        assert_eq!(saved.get("1:1", Control::AutoOff), Some(0));
        assert_eq!(saved.get("1:1", Control::Lights), None);
        assert_eq!(saved.get("2:2", Control::Sidetone), None);
        // Out of range, unknown or broken: never written to a headset.
        std::fs::write(
            &path,
            r#"{"1:1": {"sidetone": 200, "auto_off": 30, "new": "x"}}"#,
        )
        .unwrap();
        let saved = Saved::load(path.clone());
        assert_eq!(saved.get("1:1", Control::Sidetone), None);
        assert_eq!(saved.get("1:1", Control::AutoOff), Some(30));
        std::fs::write(&path, "{").unwrap();
        assert_eq!(Saved::load(path).get("1:1", Control::AutoOff), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
