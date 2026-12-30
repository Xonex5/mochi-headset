//! Headset battery: the battery of a USB headset whose dongle doesn't give it
//! to the kernel, so UPower never sees it, like a Logitech PRO X Wireless.
//!
//! The backend asks `headsetcontrol -b -o json` on a timer and publishes the
//! headsets it reports as `devices`, shaped like the battery module's own
//! `devices`. The plugin's `battery/Card` override adds them to the battery
//! card, under the mouse, from `lines`. A headset dropping to `low` shows a
//! notice once, and again only after it charges.
//!
//! It also sets the headset's sidetone, automatic power-off, lights and
//! voice prompts, those it has, from a control center page and from actions.
//! Most headsets can't say what theirs are, so the last values that worked
//! are kept in `$XDG_STATE_HOME/mochi/headset.json`, and set again when the
//! headset comes back on. Nothing the user didn't choose goes to the headset.

mod card;
mod controls;
mod panel;
#[cfg(test)]
mod talk;
mod tool;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use mochi_sdk::{ActivitySpec, ModuleCommand, ModuleCtx, ModuleEvent, Priority, Value, json};
use serde::Deserialize;
use tokio::time::Instant;

use card::{Battery, Line};
use controls::{Saved, state_file};
use panel::Panel;
use tool::Output;

/// How long a notice stays, as the battery module's.
const NOTICE: Duration = Duration::from_millis(3000);
/// How far over `low` a headset climbs before it can be low again, as the
/// battery module does for its devices.
const RECOVERED: u32 = 5;
/// How many failed readings in a row a headset keeps its last level
/// through, before it leaves the card, and its controls the page.
const KEPT_THROUGH: u32 = 2;
/// How often to look again while `headsetcontrol` isn't installed or finds
/// no headset: plugging one in is rare, and `refresh` reads at once.
const IDLE: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Seconds between two readings.
    interval: u64,
    /// Percent at which a notice says the headset is low; 0 turns it off.
    low: u32,
    /// Set the saved values again when a headset comes back on.
    reapply: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval: 30,
            low: 15,
            reapply: true,
        }
    }
}

/// One headset with a battery, as `headsetcontrol` reports it.
#[derive(Debug, Clone, PartialEq)]
struct Headset {
    /// `headsetcontrol:<vendor id>:<product id>`: stays the same across
    /// connections.
    id: String,
    name: String,
    level: u32,
    charging: bool,
    /// Minutes until empty, when it says.
    minutes_left: Option<u64>,
}

impl Headset {
    fn low(&self, low: u32) -> bool {
        !self.charging && self.level <= low
    }
}

fn main() -> std::process::ExitCode {
    mochi_sdk::run(|ctx| run(ctx, "headsetcontrol".into(), state_file()))
}

/// The run of `headsetcontrol` going on now.
type Job = Pin<Box<dyn Future<Output = Done>>>;

/// What it was for, with what it gave.
enum Done {
    Read(Output),
    Wrote(Result<(), String>),
}

/// The plugin, with the `headsetcontrol` to run and the file to keep the
/// values in.
///
/// This loop is the only one that starts `headsetcontrol`, and waits for it
/// to end before starting another: they'd share the USB device. Settings go
/// before readings.
async fn run(
    mut ctx: ModuleCtx,
    program: OsString,
    state_file: PathBuf,
) -> Result<(), mochi_sdk::Error> {
    let settings: Settings = ctx.settings()?;
    if settings.low > 100 {
        return Err(format!("low = {} is over 100%", settings.low).into());
    }
    let interval = Duration::from_secs(settings.interval.max(5));

    let mut job: Option<Job> = None;
    let mut next_read = Instant::now();
    // Commands that wait for a reading: `refresh`, and those for a headset
    // that wasn't on in the last one. The reading under way answers those in
    // `answering`; those in `asked` came after it started, and take the next.
    let mut asked: Vec<ModuleCommand> = Vec::new();
    let mut answering: Vec<ModuleCommand> = Vec::new();
    let mut missing = false;

    let mut headsets: Vec<Headset> = Vec::new();
    let mut hold = Hold::default();
    let mut warnings = Warnings::default();
    let mut panel = Panel::new(Saved::load(state_file));
    // What the battery module has from UPower. It sends its own notice for
    // the devices it lists.
    let mut battery = Battery::default();
    // Nothing yet: the card shows UPower's devices alone until the first
    // reading.
    let mut published = state(&headsets, settings.low, &panel, &battery);
    ctx.publish_state(published.clone());

    loop {
        if job.is_none() {
            if let Some(write) = panel.start() {
                let run = tool::write(
                    program.clone(),
                    write.id.clone(),
                    write.control,
                    write.value,
                    write.has_battery,
                );
                job = Some(Box::pin(async { Done::Wrote(run.await) }));
            } else if !asked.is_empty() || Instant::now() >= next_read {
                answering.append(&mut asked);
                let run = tool::read(program.clone());
                job = Some(Box::pin(async { Done::Read(run.await) }));
            }
        }
        // `refresh` commands to answer once the new state is published.
        let mut refreshed: Vec<ModuleCommand> = Vec::new();
        tokio::select! {
            event = ctx.next_event() => match event {
                // mochid closed the connection: time to go.
                None => return Ok(()),
                Some(ModuleEvent::Command(command)) => match command.action.as_str() {
                    "status" => command.answer(Ok(status(&headsets))),
                    "refresh" => asked.push(command),
                    _ => asked.extend(panel.command(command, false)),
                },
                Some(ModuleEvent::State { module, state }) if module == "battery" => {
                    battery = Battery::read(&state);
                }
                Some(_) => {}
            },
            () = tokio::time::sleep_until(next_read), if job.is_none() => {}
            done = finished(&mut job) => match done {
                Done::Wrote(result) => {
                    // The headset may be off: a reading tells.
                    if result.is_err() {
                        next_read = Instant::now();
                    }
                    panel.wrote(result);
                }
                Done::Read(output) => {
                    let wait = if output.idle() { interval.max(IDLE) } else { interval };
                    next_read = Instant::now() + wait;
                    // Said once, not on every reading.
                    let was_missing =
                        std::mem::replace(&mut missing, matches!(output, Output::Missing));
                    if missing && !was_missing {
                        eprintln!(
                            "headsetcontrol isn't installed: looking for it again every {} minutes",
                            IDLE.as_secs() / 60
                        );
                    }
                    let (reading, devices) = match &output {
                        Output::Printed(json) => (parse(json, &headsets), controls::parse(json)),
                        Output::Missing => (Some(Reading::default()), Some(Vec::new())),
                        Output::Failed(_) => (None, None),
                    };
                    headsets = hold.apply(&headsets, reading);
                    for headset in warnings.apply(&headsets, settings.low) {
                        if !battery.lists(&headset.name) {
                            notify(&ctx, headset);
                        }
                    }
                    let back = panel.devices.apply(devices);
                    // Before the saved values: a new one replaces its saved one.
                    for command in answering.drain(..) {
                        if command.action == "refresh" {
                            refreshed.push(command);
                        } else {
                            panel.command(command, true);
                        }
                    }
                    for id in back {
                        panel.came_back(&id, settings.reapply);
                    }
                }
            }
        }
        let now = state(&headsets, settings.low, &panel, &battery);
        if now != published {
            published = now;
            ctx.publish_state(published.clone());
        }
        for command in refreshed {
            command.reply(Ok(()));
        }
    }
}

/// Waits for the run under way, and forever without one.
async fn finished(job: &mut Option<Job>) -> Done {
    let done = match job {
        Some(running) => running.await,
        None => std::future::pending().await,
    };
    *job = None;
    done
}

/// What one reading of `headsetcontrol` says about the headsets.
#[derive(Debug, Clone, Default, PartialEq)]
struct Reading {
    /// The headsets it read a battery from.
    headsets: Vec<Headset>,
    /// The headsets it found but couldn't read, by id: a HID error, a
    /// timeout, or a status this plugin doesn't know.
    failed: Vec<String>,
}

/// The headsets in `headsetcontrol`'s JSON, or `None` when it printed none.
/// A headset that's off reports `BATTERY_UNAVAILABLE`, and is left out.
/// Some headsets report a negative level while charging: they keep their
/// level from `previous`, or are left out until a reading has one.
fn parse(output: &[u8], previous: &[Headset]) -> Option<Reading> {
    let json = serde_json::from_slice::<Value>(output).ok()?;
    let devices = json["devices"].as_array()?;
    let mut reading = Reading::default();
    for device in devices {
        let text = |key: &str| device[key].as_str().unwrap_or_default().trim().to_owned();
        let id = format!(
            "headsetcontrol:{}:{}",
            text("id_vendor"),
            text("id_product")
        );
        let battery = &device["battery"];
        let charging = match (device["status"].as_str(), battery["status"].as_str()) {
            (_, Some("BATTERY_UNAVAILABLE")) => continue,
            (Some("success"), Some("BATTERY_AVAILABLE")) => false,
            (Some("success"), Some("BATTERY_CHARGING")) => true,
            _ => {
                reading.failed.push(id);
                continue;
            }
        };
        let level = match battery["level"].as_f64() {
            Some(level) if level >= 0.0 => level.min(100.0).round() as u32,
            Some(_) => match previous.iter().find(|headset| headset.id == id) {
                Some(headset) => headset.level,
                None => continue,
            },
            None => {
                reading.failed.push(id);
                continue;
            }
        };
        reading.headsets.push(Headset {
            id,
            name: name(device),
            level,
            charging,
            minutes_left: battery["time_to_empty_min"]
                .as_u64()
                .filter(|minutes| *minutes > 0),
        });
    }
    Some(reading)
}

/// What to call a headset in `headsetcontrol`'s JSON.
fn name(device: &Value) -> String {
    ["product", "device"]
        .iter()
        .filter_map(|key| device[*key].as_str())
        .map(str::trim)
        .find(|name| !name.is_empty())
        .unwrap_or("Headset")
        .to_owned()
}

/// Keeps a headset's last level through up to `KEPT_THROUGH` failed
/// readings in a row, so a timeout or a HID error doesn't take it off the
/// card for a whole interval.
#[derive(Debug, Default)]
struct Hold {
    /// Failed readings in a row, by headset id.
    failures: HashMap<String, u32>,
}

impl Hold {
    /// The headsets to show after `reading`, given those shown now.
    /// `None` is a run that failed as a whole: every headset failed.
    fn apply(&mut self, previous: &[Headset], reading: Option<Reading>) -> Vec<Headset> {
        let Reading {
            mut headsets,
            failed,
        } = reading.unwrap_or_else(|| Reading {
            headsets: Vec::new(),
            failed: previous.iter().map(|headset| headset.id.clone()).collect(),
        });
        for headset in &headsets {
            self.failures.remove(&headset.id);
        }
        for id in failed {
            if headsets.iter().any(|headset| headset.id == id) {
                continue;
            }
            let Some(last) = previous.iter().find(|headset| headset.id == id) else {
                continue;
            };
            let failures = self.failures.entry(id).or_default();
            *failures += 1;
            if *failures <= KEPT_THROUGH {
                headsets.push(last.clone());
            }
        }
        // A headset that left the card starts over when it comes back.
        self.failures
            .retain(|id, _| headsets.iter().any(|headset| &headset.id == id));
        headsets.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        headsets
    }
}

/// The plugin's state. `devices` are the headsets with a battery, each
/// shaped like an entry of the battery module's `devices`. `lines` are what
/// the battery card lists, headsets included, and `alone` says that the
/// headsets need their own card. `headsets` are those with something to set;
/// without any, `available` is false and the control center leaves the page
/// out.
fn state(headsets: &[Headset], low: u32, panel: &Panel, battery: &Battery) -> Value {
    let settable = panel.state();
    let lines = headsets
        .iter()
        .map(|headset| Line {
            id: headset.id.clone(),
            name: headset.name.clone(),
            icon: "headset_mic".into(),
            level: f64::from(headset.level),
            charging: headset.charging,
            low: headset.low(low),
        })
        .collect();
    json!({
        "lines": card::lines(battery, lines),
        "alone": card::alone(battery, headsets.len()),
        "available": !settable.is_empty(),
        "headsets": settable,
        "devices": headsets
            .iter()
            .map(|headset| json!({
                "id": headset.id,
                "name": headset.name,
                "kind": "Headset",
                "icon": "headset_mic",
                "level": headset.level,
                "charging": headset.charging,
                "low": headset.low(low),
                "left": headset.minutes_left.map(duration),
            }))
            .collect::<Vec<_>>(),
    })
}

/// What `mochi ipc headset status` prints.
fn status(headsets: &[Headset]) -> String {
    if headsets.is_empty() {
        return "no headset reports its battery".to_owned();
    }
    headsets
        .iter()
        .map(|headset| {
            let mut line = format!("{} (headset): {}%", headset.name, headset.level);
            if headset.charging {
                line.push_str(", charging");
            } else if let Some(minutes) = headset.minutes_left {
                line.push_str(&format!(", {} left", duration(minutes)));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `3 h 20 min`, `45 min`, from minutes.
fn duration(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// Remembers which headsets were said to be low, by id, so the notice comes
/// once per discharge. The first reading is only a baseline: a headset
/// already low when Mochi starts says nothing, as the battery module does.
#[derive(Debug, Default)]
struct Warnings {
    started: bool,
    warned: HashSet<String>,
}

impl Warnings {
    /// Each headset that just got low.
    fn apply<'a>(&mut self, headsets: &'a [Headset], low: u32) -> Vec<&'a Headset> {
        let first = !self.started;
        self.started = true;
        if low == 0 {
            return Vec::new();
        }
        let mut notices = Vec::new();
        for headset in headsets {
            if headset.charging || headset.level > low + RECOVERED {
                self.warned.remove(&headset.id);
                continue;
            }
            if headset.level > low || !self.warned.insert(headset.id.clone()) || first {
                continue;
            }
            notices.push(headset);
        }
        notices
    }
}

/// A short notice on the island, as the battery module shows for a mouse.
/// Its key is the headset's own, so two headsets low at once both show.
fn notify(ctx: &ModuleCtx, headset: &Headset) {
    ctx.present(
        ActivitySpec::new("Notice")
            .key(format!("low:{}", headset.id))
            .priority(Priority::HIGH)
            .passive()
            .fleeting()
            .timeout(NOTICE)
            .payload(json!({
                "text": notice(headset),
                "level": headset.level,
                "icon": "headset_mic",
            })),
    );
}

/// `PRO X Wireless Gaming Headset battery low · 15%`.
fn notice(headset: &Headset) -> String {
    format!("{} battery low · {}%", headset.name, headset.level)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRO_X: &str = r#"{
      "devices": [{
        "status": "success",
        "device": "Logitech G PRO Series",
        "vendor": "Logitech",
        "product": "PRO X Wireless Gaming Headset",
        "id_vendor": "0x046d",
        "id_product": "0x0aba",
        "battery": { "status": "BATTERY_AVAILABLE", "level": 26, "time_to_empty_min": 234 }
      }]
    }"#;

    fn headset(level: u32, charging: bool) -> Headset {
        Headset {
            id: "headsetcontrol:0x046d:0x0aba".into(),
            name: "PRO X".into(),
            level,
            charging,
            minutes_left: None,
        }
    }

    /// The headsets in `output`, as `parse` reads them with nothing before.
    fn read(output: &str, previous: &[Headset]) -> Vec<Headset> {
        Hold::default().apply(previous, parse(output.as_bytes(), previous))
    }

    #[test]
    fn reads_the_pro_x() {
        let headsets = read(PRO_X, &[]);
        assert_eq!(
            headsets,
            vec![Headset {
                id: "headsetcontrol:0x046d:0x0aba".into(),
                name: "PRO X Wireless Gaming Headset".into(),
                level: 26,
                charging: false,
                minutes_left: Some(234),
            }]
        );
        let panel = Panel::new(Saved::default());
        let state = state(&headsets, 15, &panel, &Battery::default());
        assert_eq!(state["available"], false);
        assert_eq!(state["devices"][0]["icon"], "headset_mic");
        assert_eq!(state["devices"][0]["low"], false);
        assert_eq!(state["devices"][0]["left"], "3 h 54 min");
        assert_eq!(
            status(&headsets),
            "PRO X Wireless Gaming Headset (headset): 26%, 3 h 54 min left"
        );
    }

    #[test]
    fn leaves_out_a_headset_that_is_off() {
        let off = PRO_X.replace("BATTERY_AVAILABLE", "BATTERY_UNAVAILABLE");
        let before = read(PRO_X, &[]);
        assert!(read(&off, &before).is_empty());
        assert!(read("", &[]).is_empty());
        assert!(read(r#"{"devices": []}"#, &before).is_empty());
        let charging = PRO_X.replace("BATTERY_AVAILABLE", "BATTERY_CHARGING");
        assert!(read(&charging, &[])[0].charging);
        // A negative level while charging keeps the last one, or waits.
        let unknown = charging.replace("\"level\": 26", "\"level\": -1");
        assert!(read(&unknown, &[]).is_empty());
        let now = read(&unknown, &before);
        assert_eq!(now[0].level, 26);
        assert!(now[0].charging);
    }

    #[test]
    fn keeps_the_level_through_two_failed_readings() {
        let hid_error = PRO_X
            .replace("\"success\"", "\"partial\"")
            .replace("BATTERY_AVAILABLE", "BATTERY_HIDERROR");
        let off = PRO_X.replace("BATTERY_AVAILABLE", "BATTERY_UNAVAILABLE");
        for failed in [None, parse(hid_error.as_bytes(), &[])] {
            let mut hold = Hold::default();
            let read = parse(PRO_X.as_bytes(), &[]);
            let shown = hold.apply(&[], read);
            assert_eq!(shown.len(), 1);
            // Two failures keep it, the third takes it off the card.
            let once = hold.apply(&shown, failed.clone());
            assert_eq!(once, shown);
            let twice = hold.apply(&once, failed.clone());
            assert_eq!(twice, shown);
            assert!(hold.apply(&twice, failed.clone()).is_empty());
            // A good reading starts the count over.
            let back = hold.apply(&[], parse(PRO_X.as_bytes(), &[]));
            assert_eq!(hold.apply(&back, failed.clone()), shown);
            let again = hold.apply(&back, parse(PRO_X.as_bytes(), &back));
            assert_eq!(hold.apply(&again, failed.clone()), shown);
            assert_eq!(hold.apply(&again, failed.clone()), shown);
            // A headset turned off leaves at once.
            assert!(hold.apply(&again, parse(off.as_bytes(), &again)).is_empty());
        }
    }

    #[test]
    fn says_once_when_the_headset_gets_low() {
        let mut warnings = Warnings::default();
        // Low at the start: only a baseline.
        assert!(warnings.apply(&[headset(10, false)], 15).is_empty());
        assert!(warnings.apply(&[headset(9, false)], 15).is_empty());
        // Charged past low + 5, it can be low again.
        assert!(warnings.apply(&[headset(30, false)], 15).is_empty());
        let low = [headset(15, false)];
        let notices = warnings.apply(&low, 15);
        assert_eq!(notices.len(), 1);
        assert_eq!(notice(notices[0]), "PRO X battery low · 15%");
        assert!(warnings.apply(&[headset(14, false)], 15).is_empty());
        // Off, then back on still low: no second notice.
        assert!(warnings.apply(&[], 15).is_empty());
        assert!(warnings.apply(&[headset(13, false)], 15).is_empty());
        // Charging rearms it.
        assert!(warnings.apply(&[headset(13, true)], 15).is_empty());
        assert_eq!(warnings.apply(&[headset(13, false)], 15).len(), 1);
        // 0 turns the notices off.
        let mut off = Warnings::default();
        off.apply(&[], 0);
        assert!(off.apply(&[headset(5, false)], 0).is_empty());
    }
}
