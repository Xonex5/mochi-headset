//! The plugin's conversation with mochid, with `tests/fake-headsetcontrol`
//! in place of the real one: no test touches a headset.

use std::path::{Path, PathBuf};

use mochi_sdk::protocol::plugin::{CompositorState, FromPlugin, ToPlugin};
use mochi_sdk::protocol::{decode, encode};
use mochi_sdk::{ModuleCtx, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::task::{JoinHandle, LocalSet};

const PRO_X: &str = "046d:0aba";

/// A directory with the fake `headsetcontrol`, its files and the saved
/// values.
struct Desk(PathBuf);

impl Desk {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mochi-headset-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-headsetcontrol");
        std::os::unix::fs::symlink(fake, dir.join("headsetcontrol")).unwrap();
        Self(dir)
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.0.join(file), text).unwrap();
    }

    fn remove(&self, file: &str) {
        std::fs::remove_file(self.0.join(file)).unwrap();
    }

    /// What was set on the headset so far, like `-s 40`.
    fn set(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.0.join("log")).unwrap_or_default();
        assert!(!log.contains("OVERLAP"), "two ran at once:\n{log}");
        log.lines()
            .filter_map(|line| line.strip_prefix("-d ")?.split_once(' '))
            .map(|(_, rest)| rest.replace(" -b", "").replace(" -o json", ""))
            .collect()
    }

    fn saved(&self) -> Option<Value> {
        let text = std::fs::read_to_string(self.0.join("headset.json")).ok()?;
        Some(serde_json::from_str(&text).unwrap())
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// mochid's end of the conversation.
struct Mochid {
    lines: Lines<BufReader<OwnedReadHalf>>,
    writer: OwnedWriteHalf,
    running: JoinHandle<()>,
    state: Value,
    asked: u64,
}

type Answer = Result<Option<String>, String>;

impl Mochid {
    async fn start(desk: &Desk, settings: Value) -> Self {
        let (mochid, theirs) = UnixStream::pair().unwrap();
        let (reader, mut writer) = mochid.into_split();
        let hello = ToPlugin::Hello {
            api: mochi_sdk::API,
            version: "test".into(),
            module: "headset".into(),
            settings,
            data_dir: desk.0.clone(),
            session_dir: desk.0.clone(),
            compositor: CompositorState::default(),
        };
        writer.write_all(&encode(&hello).unwrap()).await.unwrap();
        let ctx = ModuleCtx::over(theirs).await.unwrap();
        let program = desk.0.join("headsetcontrol").into_os_string();
        let file = desk.0.join("headset.json");
        let running = tokio::task::spawn_local(async move {
            crate::run(ctx, program, file).await.unwrap();
        });
        Self {
            lines: BufReader::new(reader).lines(),
            writer,
            running,
            state: Value::Null,
            asked: 0,
        }
    }

    async fn next(&mut self) -> FromPlugin {
        let line = tokio::time::timeout(crate::Duration::from_secs(20), self.lines.next_line());
        let message = decode(&line.await.unwrap().unwrap().unwrap()).unwrap();
        if let FromPlugin::PublishState { state } = &message {
            self.state = state.clone();
        }
        message
    }

    async fn send(&mut self, action: &str, args: Value) -> u64 {
        self.asked += 1;
        let command = ToPlugin::Command {
            id: self.asked,
            action: action.into(),
            args: serde_json::from_value(args).unwrap(),
        };
        let bytes = encode(&command).unwrap();
        self.writer.write_all(&bytes).await.unwrap();
        self.asked
    }

    /// The battery module publishes `state`.
    async fn battery(&mut self, state: Value) {
        let state = ToPlugin::State {
            module: "battery".into(),
            state,
        };
        let bytes = encode(&state).unwrap();
        self.writer.write_all(&bytes).await.unwrap();
    }

    async fn answer(&mut self, asked: u64) -> Answer {
        loop {
            if let FromPlugin::Reply { id, output, error } = self.next().await
                && id == asked
            {
                return error.map_or(Ok(output), Err);
            }
        }
    }

    async fn ask(&mut self, action: &str, args: Value) -> Answer {
        let asked = self.send(action, args).await;
        self.answer(asked).await
    }

    /// Reads on until the state has `value` at `pointer`.
    async fn until(&mut self, pointer: &str, value: Value) {
        while self.state.pointer(pointer) != Some(&value) {
            self.next().await;
        }
    }

    async fn stop(self) {
        drop(self.writer);
        self.running.await.unwrap();
    }
}

#[tokio::test]
async fn sets_only_what_the_user_picked() {
    let desk = Desk::new("picked");
    LocalSet::new()
        .run_until(async {
            let mut mochid = Mochid::start(&desk, json!({})).await;
            // Commands before the first reading wait for it.
            let printed = mochid.ask("sidetone", json!({})).await.unwrap().unwrap();
            assert_eq!(printed, "PRO X Wireless Gaming Headset: not set");
            mochid.ask("refresh", json!({})).await.unwrap();
            assert_eq!(mochid.state["available"], true);
            assert_eq!(mochid.state["devices"][0]["level"], 60);
            let headset = &mochid.state["headsets"][0];
            assert_eq!(headset["id"], PRO_X);
            assert_eq!(headset["sidetone"]["value"], Value::Null);
            assert_eq!(headset.get("lights"), None);
            // Starting and reading wrote nothing, to the headset or the disk.
            assert!(desk.set().is_empty());
            assert_eq!(desk.saved(), None);

            let args = json!({ "level": 40, "headset": PRO_X });
            assert_eq!(mochid.ask("sidetone", args).await, Ok(None));
            let args = json!({ "minutes": 30 });
            assert_eq!(mochid.ask("auto-off", args).await, Ok(None));
            assert_eq!(desk.set(), ["-s 40", "-i 30"]);
            let kept = json!({ PRO_X: { "sidetone": 40, "auto_off": 30 } });
            assert_eq!(desk.saved(), Some(kept));
            let printed = mochid.ask("auto-off", json!({})).await.unwrap().unwrap();
            assert_eq!(printed, "PRO X Wireless Gaming Headset: 30 min");

            for (action, args) in [
                ("sidetone", json!({ "level": 129 })),
                ("auto-off", json!({ "minutes": -1 })),
                ("lights", json!({ "state": true })),
                ("sidetone", json!({ "level": 1, "headset": "Sony" })),
            ] {
                assert!(mochid.ask(action, args).await.is_err(), "{action}");
            }
            assert_eq!(desk.set().len(), 2);
            mochid.stop().await;
        })
        .await;
}

#[tokio::test]
async fn the_newest_value_wins_and_a_failure_goes_back() {
    let desk = Desk::new("newest");
    desk.write("slow", "0.3");
    LocalSet::new()
        .run_until(async {
            let mut mochid = Mochid::start(&desk, json!({})).await;
            mochid.ask("refresh", json!({})).await.unwrap();
            let first = mochid.send("sidetone", json!({ "level": 10 })).await;
            mochid.until("/headsets/0/sidetone/wanted", json!(10)).await;
            let second = mochid.send("sidetone", json!({ "level": 20 })).await;
            let refresh = mochid.send("refresh", json!({})).await;
            let third = mochid.send("sidetone", json!({ "level": 30 })).await;
            assert!(mochid.answer(second).await.unwrap_err().contains("newer"));
            assert_eq!(mochid.answer(first).await, Ok(None));
            assert_eq!(mochid.answer(third).await, Ok(None));
            assert_eq!(mochid.answer(refresh).await, Ok(None));
            assert_eq!(desk.set(), ["-s 10", "-s 30"]);

            desk.write("refuse", "Could not open device");
            let failed = mochid.ask("sidetone", json!({ "level": 90 })).await;
            assert_eq!(failed, Err("Could not open device".into()));
            mochid.ask("refresh", json!({})).await.unwrap();
            let sidetone = &mochid.state["headsets"][0]["sidetone"];
            let expected = json!({
                "value": 30, "wanted": null, "error": "Could not open device"
            });
            assert_eq!(sidetone, &expected);
            assert_eq!(desk.saved().unwrap()[PRO_X]["sidetone"], 30);
            desk.remove("refuse");
            mochid.ask("sidetone", json!({ "level": 0 })).await.unwrap();
            mochid.ask("refresh", json!({})).await.unwrap();
            assert_eq!(
                mochid.state["headsets"][0]["sidetone"]["error"],
                Value::Null
            );
            mochid.stop().await;
        })
        .await;
}

#[tokio::test]
async fn sets_the_saved_values_again_when_the_headset_comes_back() {
    let desk = Desk::new("back");
    desk.write("battery", "BATTERY_UNAVAILABLE\n");
    // Only the sidetone was ever set.
    desk.write("headset.json", r#"{"046d:0aba": {"sidetone": 40}}"#);
    LocalSet::new()
        .run_until(async {
            let mut mochid = Mochid::start(&desk, json!({})).await;
            mochid.ask("refresh", json!({})).await.unwrap();
            assert_eq!(mochid.state["available"], false);
            let off = mochid.ask("sidetone", json!({ "level": 5 })).await;
            assert!(off.unwrap_err().contains("turn it on"));
            assert!(desk.set().is_empty());

            desk.remove("battery");
            mochid.ask("refresh", json!({})).await.unwrap();
            // A setting goes before the next reading. Staying on, the
            // headset isn't set again.
            mochid.ask("refresh", json!({})).await.unwrap();
            mochid.ask("refresh", json!({})).await.unwrap();
            assert_eq!(desk.set(), ["-s 40"]);

            // Turned off since the last reading: the setting doesn't count.
            desk.write("battery", "BATTERY_UNAVAILABLE\n");
            assert!(
                mochid
                    .ask("sidetone", json!({ "level": 90 }))
                    .await
                    .is_err()
            );
            assert_eq!(desk.saved().unwrap()[PRO_X]["sidetone"], 40);
            mochid.until("/available", json!(false)).await;
            desk.remove("battery");
            // Set as it comes back, a new value goes in place of the saved.
            mochid
                .ask("sidetone", json!({ "level": 50 }))
                .await
                .unwrap();
            mochid.ask("refresh", json!({})).await.unwrap();
            assert_eq!(desk.set(), ["-s 40", "-s 90", "-s 50"]);
            mochid.stop().await;

            // Not with the setting off.
            let mut mochid = Mochid::start(&desk, json!({ "reapply": false })).await;
            mochid.ask("refresh", json!({})).await.unwrap();
            mochid.ask("refresh", json!({})).await.unwrap();
            assert_eq!(desk.set().len(), 3);
            assert_eq!(mochid.state["headsets"][0]["sidetone"]["value"], 50);
            mochid.stop().await;
        })
        .await;
}

#[tokio::test]
async fn the_battery_card_lists_the_headset_or_leaves_it_its_own() {
    let desk = Desk::new("card");
    LocalSet::new()
        .run_until(async {
            let mut mochid = Mochid::start(&desk, json!({})).await;
            mochid.ask("refresh", json!({})).await.unwrap();
            assert_eq!(mochid.state["alone"], true);
            assert_eq!(mochid.state["lines"][0]["icon"], "headset_mic");
            // A mouse turned on: the headset goes under it, on its card.
            let mouse = json!({ "id": "/m", "name": "MX Master 3", "icon": "mouse", "level": 40 });
            mochid
                .battery(json!({ "present": false, "batteries": [], "devices": [mouse] }))
                .await;
            mochid.until("/alone", json!(false)).await;
            assert_eq!(mochid.state["lines"][0]["name"], "MX Master 3");
            assert_eq!(mochid.state["lines"][1]["icon"], "headset_mic");
            mochid.stop().await;
        })
        .await;
}
