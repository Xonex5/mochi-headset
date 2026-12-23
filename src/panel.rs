//! Setting the headset: what's waiting to be written, what's being written,
//! and how it went.

use std::collections::{HashMap, VecDeque};

use mochi_sdk::{ModuleCommand, Value, json};

use crate::controls::{Control, Devices, Saved};

/// A setting on its way to a headset.
pub struct Write {
    pub id: String,
    pub control: Control,
    pub value: u8,
    pub has_battery: bool,
    /// Who asked for it; none when it's a saved value applied again.
    command: Option<ModuleCommand>,
}

impl Write {
    fn is(&self, id: &str, control: Control) -> bool {
        self.id == id && self.control == control
    }
}

/// How the tries to set one control went, for the page.
#[derive(Debug, Default)]
struct Tries {
    /// How many ended. The slider lets go of the pointer's value when this
    /// changes, whether it worked or not.
    count: u64,
    /// Why the last one failed.
    error: Option<String>,
}

pub struct Panel {
    pub devices: Devices,
    saved: Saved,
    tries: HashMap<(String, Control), Tries>,
    /// Waiting for `headsetcontrol` to be free, at most one for each
    /// headset's control: a newer value takes the older one's place.
    queue: VecDeque<Write>,
    /// The one `headsetcontrol` is writing now.
    writing: Option<Write>,
}

impl Panel {
    pub fn new(saved: Saved) -> Self {
        Self {
            devices: Devices::default(),
            saved,
            tries: HashMap::new(),
            queue: VecDeque::new(),
            writing: None,
        }
    }

    /// Runs an action that sets or prints a control. Gives the command back
    /// when no headset answers to it and `last` is false: a new reading may
    /// find one that was turned on since.
    pub fn command(&mut self, command: ModuleCommand, last: bool) -> Option<ModuleCommand> {
        let Some((control, argument)) = Control::of_action(&command.action) else {
            command.reply(Err("no such action".into()));
            return None;
        };
        let wanted = command.args.str("headset").map(str::to_owned);
        let wanted = wanted.as_deref();
        let value = match control {
            Control::Sidetone | Control::AutoOff => command.args.int(argument),
            Control::Lights | Control::VoicePrompts => command.args.bool(argument).map(i64::from),
        };
        let Some(value) = value else {
            let printed = self.print(control, wanted);
            if printed.is_err() && !last {
                return Some(command);
            }
            command.answer(printed);
            return None;
        };
        let max = control.max();
        let Some(value) = u8::try_from(value).ok().filter(|value| *value <= max) else {
            command.reply(Err(format!(
                "{value} is out of range: {} goes from 0 to {max}",
                control.label()
            )));
            return None;
        };
        match self.devices.target(control, wanted) {
            Ok(device) => {
                let write = Write {
                    id: device.id.clone(),
                    control,
                    value,
                    has_battery: device.has_battery,
                    command: Some(command),
                };
                self.push(write);
                None
            }
            Err(_) if !last => Some(command),
            Err(problem) => {
                command.reply(Err(problem));
                None
            }
        }
    }

    /// The last value set, a line for each headset.
    fn print(&self, control: Control, wanted: Option<&str>) -> Result<String, String> {
        let devices = self.devices.with(control, wanted);
        if devices.is_empty() {
            return Err(self.devices.none_with(control, wanted));
        }
        let lines: Vec<String> = devices
            .iter()
            .map(|device| {
                let value = control.text(self.saved.get(&device.id, control));
                format!("{}: {value}", device.name)
            })
            .collect();
        Ok(lines.join("\n"))
    }

    /// Queues `write` in place of an older one for the same control.
    fn push(&mut self, write: Write) {
        if let Some(tries) = self.tries.get_mut(&(write.id.clone(), write.control)) {
            tries.error = None;
        }
        let older = self
            .queue
            .iter_mut()
            .find(|waiting| waiting.is(&write.id, write.control));
        match older {
            Some(older) => {
                if let Some(command) = std::mem::replace(older, write).command {
                    command.reply(Err("A newer value took its place".into()));
                }
            }
            None => self.queue.push_back(write),
        }
    }

    /// The headset `id` just came on: what failed before is over, and with
    /// `reapply` its saved values go to it again. A value being set right
    /// now is newer than the saved one.
    pub fn came_back(&mut self, id: &str, reapply: bool) {
        for ((of, _), tries) in &mut self.tries {
            if of == id {
                tries.error = None;
            }
        }
        if !reapply {
            return;
        }
        let Some(device) = self.devices.get(id).cloned() else {
            return;
        };
        for control in device.controls {
            if self.wanted(id, control).is_some() {
                continue;
            }
            if let Some(value) = self.saved.get(id, control) {
                self.push(Write {
                    id: id.to_owned(),
                    control,
                    value,
                    has_battery: device.has_battery,
                    command: None,
                });
            }
        }
    }

    /// The next setting to write, now under way.
    pub fn start(&mut self) -> Option<&Write> {
        self.writing = self.queue.pop_front();
        self.writing.as_ref()
    }

    /// The write under way ended: a value that worked is kept.
    pub fn wrote(&mut self, result: Result<(), String>) {
        let Some(write) = self.writing.take() else {
            return;
        };
        let result = result.and_then(|()| {
            self.saved
                .set(&write.id, write.control, write.value)
                .map_err(|error| format!("Set, but Mochi couldn't save it: {error}"))
        });
        if let Err(problem) = &result {
            eprintln!(
                "setting {} on {}: {problem}",
                write.control.label(),
                write.id
            );
        }
        let tries = self.tries.entry((write.id, write.control)).or_default();
        tries.count += 1;
        tries.error = result.as_ref().err().cloned();
        if let Some(command) = write.command {
            command.reply(result);
        }
    }

    /// The value on its way to the headset, the newest one.
    fn wanted(&self, id: &str, control: Control) -> Option<u8> {
        self.queue
            .iter()
            .chain(&self.writing)
            .find(|write| write.is(id, control))
            .map(|write| write.value)
    }

    /// The headsets that are on and have something to set, with each
    /// control's last value that worked, the one on its way, and why the
    /// last try failed.
    pub fn state(&self) -> Vec<Value> {
        self.devices
            .on()
            .filter(|device| !device.controls.is_empty())
            .map(|device| {
                let mut entry = json!({ "id": device.id, "name": device.name });
                for control in &device.controls {
                    let tries = self.tries.get(&(device.id.clone(), *control));
                    entry[control.key()] = json!({
                        "value": self.saved.get(&device.id, *control),
                        "wanted": self.wanted(&device.id, *control),
                        "error": tries.and_then(|tries| tries.error.as_deref()),
                        "tries": tries.map_or(0, |tries| tries.count),
                    });
                }
                entry
            })
            .collect()
    }
}
