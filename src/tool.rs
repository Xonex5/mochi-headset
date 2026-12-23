//! Running `headsetcontrol`: a reading of every headset, or one setting
//! written to one headset. Only the main loop starts these, one at a time.

use std::ffi::OsString;
use std::process::Stdio;
use std::time::Duration;

use mochi_sdk::Value;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::controls::Control;

/// How long `headsetcontrol` may take before it counts as no answer.
const TIMEOUT: Duration = Duration::from_secs(10);

/// What one run of `headsetcontrol` gave.
#[derive(Debug)]
pub enum Output {
    /// What it printed. It exits with an error when no headset is plugged
    /// in, and prints the JSON all the same.
    Printed(Vec<u8>),
    /// It isn't installed.
    Missing,
    /// It couldn't run, or gave no answer in time.
    Failed(String),
}

impl Output {
    /// Nothing to watch: no `headsetcontrol`, or it found no headset.
    pub fn idle(&self) -> bool {
        match self {
            Self::Missing => true,
            Self::Printed(output) => serde_json::from_slice::<Value>(output)
                .ok()
                .and_then(|json| json["devices"].as_array().map(Vec::is_empty))
                .unwrap_or(false),
            Self::Failed(_) => false,
        }
    }
}

/// Runs `headsetcontrol -b -o json`.
pub async fn read(program: OsString) -> Output {
    let output = run(&program, &["-b", "-o", "json"]).await;
    if let Output::Failed(problem) = &output {
        eprintln!("{problem}");
    }
    output
}

/// Sets `control` to `value` on the headset `id`, a `vendor:product`.
///
/// `-b` asks for the battery in the same run, after the setting: some
/// headsets, the PRO X among them, never confirm a sidetone, so with the
/// headset off `headsetcontrol` would say it was set.
pub async fn write(
    program: OsString,
    id: String,
    control: Control,
    value: u8,
    has_battery: bool,
) -> Result<(), String> {
    let value = value.to_string();
    let mut args = vec!["-d", &id, control.flag(), &value];
    if has_battery {
        args.push("-b");
    }
    args.extend(["-o", "json"]);
    match run(&program, &args).await {
        Output::Printed(output) => check(&output, control),
        Output::Missing => Err("headsetcontrol isn't installed".to_owned()),
        Output::Failed(problem) => Err(problem),
    }
}

/// Whether `headsetcontrol` set `control`, from what it printed: it exits
/// with 0 even when the headset refused.
fn check(output: &[u8], control: Control) -> Result<(), String> {
    let json = serde_json::from_slice::<Value>(output)
        .map_err(|_| "headsetcontrol printed something other than JSON".to_owned())?;
    let action = json["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|action| action["capability"] == control.capability())
        .ok_or("The headset isn't plugged in")?;
    if action["status"] != "success" {
        return Err(action["error_message"]
            .as_str()
            .filter(|message| !message.is_empty())
            .unwrap_or("The headset refused it")
            .to_owned());
    }
    if json["devices"][0]["battery"]["status"] == "BATTERY_UNAVAILABLE" {
        return Err("The headset is off or doesn't answer".to_owned());
    }
    Ok(())
}

async fn run(program: &OsString, args: &[&str]) -> Output {
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Output::Missing,
        Err(error) => return Output::Failed(format!("headsetcontrol didn't start: {error}")),
    };
    let mut stdout = child.stdout.take();
    let finished = async {
        let mut printed = Vec::new();
        if let Some(stdout) = &mut stdout {
            stdout.read_to_end(&mut printed).await?;
        }
        child.wait().await?;
        Ok::<_, std::io::Error>(printed)
    };
    match tokio::time::timeout(TIMEOUT, finished).await {
        Ok(Ok(printed)) => Output::Printed(printed),
        Ok(Err(error)) => Output::Failed(format!("headsetcontrol failed: {error}")),
        Err(_) => {
            // Gone before the next one starts: they share the USB device.
            let _ = child.kill().await;
            Output::Failed(format!(
                "headsetcontrol gave no answer in {} s",
                TIMEOUT.as_secs()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idles_without_headsetcontrol_or_a_headset() {
        let printed = |text: &str| Output::Printed(text.as_bytes().to_vec());
        assert!(Output::Missing.idle());
        assert!(printed(r#"{"devices": []}"#).idle());
        assert!(!printed(r#"{"devices": [{"battery": {}}]}"#).idle());
        assert!(!printed("").idle());
        assert!(!Output::Failed(String::new()).idle());
    }

    #[test]
    fn reads_whether_a_setting_took() {
        let check = |text: &str| check(text.as_bytes(), Control::Sidetone);
        let done = r#"{"devices": [{"battery": {"status": "BATTERY_AVAILABLE"}}],
            "actions": [{"capability": "CAP_SIDETONE", "status": "success", "value": 40}]}"#;
        assert_eq!(check(done), Ok(()));
        // The sidetone went to a headset that's off, and nothing said so.
        let off = done.replace("BATTERY_AVAILABLE", "BATTERY_UNAVAILABLE");
        assert_eq!(
            check(&off),
            Err("The headset is off or doesn't answer".into())
        );
        let refused = r#"{"devices": [{}], "actions": [{"capability": "CAP_SIDETONE",
            "status": "failure", "error_message": "Could not open device"}]}"#;
        assert_eq!(check(refused), Err("Could not open device".into()));
        assert!(check(r#"{"devices": []}"#).is_err());
        assert!(check("").is_err());
    }
}
