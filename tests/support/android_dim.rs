//! A fake adb whose display starts dimmed and swallows the first touch.
use std::os::unix::fs::PermissionsExt;

use super::{Client, server_command};
use serde_json::{Value, json};

const WAKE: &str = "touch 16384 150 16384 150 40";
const TAP: &str = "touch 16399 16399 16399 16399 80";

const FAKE_ADB: &str = r#"#!/bin/sh
state=$(dirname "$0")
case "$*" in
  *"input keyevent 0"*) echo "SecurityException: INJECT_EVENTS" >&2; exit 255 ;;
  *"test -c /dev/uinput"*) echo x86_64 ;;
  *"wm size"*) echo "Physical size: 1000x1000" ;;
  *"dumpsys display"*) echo "mPowerRequest=policy=$(cat "$state/policy")" ;;
  *" push "*) ;;
  *"shell -T"*)
    echo ready
    while read -r line; do
      echo "$line" >> "$state/touches"
      test -e "$state/stuck" || echo BRIGHT > "$state/policy"
      echo ok
    done ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#;

struct Fixture {
    directory: tempfile::TempDir,
    client: Client,
}

impl Fixture {
    fn new(policy: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let adb = directory.path().join("adb");
        std::fs::write(&adb, FAKE_ADB).unwrap();
        std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(directory.path().join("policy"), policy).unwrap();
        let mut command = server_command();
        let path = std::env::var("PATH").unwrap_or_default();
        command.env("PATH", format!("{}:{path}", directory.path().display()));
        let client = Client::start_target(command, Some("fake"));
        Self { directory, client }
    }

    fn call(&mut self, name: &str, arguments: Value) -> (bool, String) {
        let response = self
            .client
            .request("tools/call", json!({"name":name,"arguments":arguments}));
        let result = &response["result"];
        (
            result["isError"].as_bool().unwrap(),
            result["content"][0]["text"].as_str().unwrap().to_owned(),
        )
    }

    fn touches(&self) -> Vec<String> {
        std::fs::read_to_string(self.directory.path().join("touches"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn bright_display_keeps_the_plain_result() {
    let mut fixture = Fixture::new("BRIGHT");
    let result = fixture.call("device_tap", json!({"x":0.5,"y":0.5,"wake_if_dimmed":true}));
    assert_eq!(result, (false, "Android touch completed".to_owned()));
    assert_eq!(fixture.touches(), [TAP]);
}

#[test]
fn dimmed_display_is_reported_without_repeating_the_gesture() {
    let mut fixture = Fixture::new("DIM");
    let (is_error, text) = fixture.call("device_tap", json!({"x":0.5,"y":0.5}));
    assert!(!is_error);
    let report = parse(&text);
    assert_eq!(report["display_was_dimmed"], true);
    assert_eq!(report["display_woken_first"], false);
    assert!(report["warning"].is_string());
    assert_eq!(fixture.touches(), [TAP]);
}

#[test]
fn wake_restores_brightness_before_taps_and_swipes() {
    for (tool, arguments) in [
        ("device_tap", json!({"x":0.5,"y":0.5,"wake_if_dimmed":true})),
        (
            "device_tap",
            json!({"x":0.5,"y":0.5,"hold_ms":700,"wake_if_dimmed":true}),
        ),
        (
            "device_swipe",
            json!({"x1":0.5,"y1":0.9,"x2":0.5,"y2":0.1,"wake_if_dimmed":true}),
        ),
    ] {
        let mut fixture = Fixture::new("DIM");
        let (is_error, text) = fixture.call(tool, arguments);
        assert!(!is_error, "{text}");
        let report = parse(&text);
        assert_eq!(report["display_woken_first"], true);
        assert!(report["warning"].is_null());
        let touches = fixture.touches();
        assert_eq!(touches.len(), 2);
        assert_eq!(touches[0], WAKE);
    }
}

#[test]
fn display_that_stays_dimmed_rejects_the_gesture() {
    let mut fixture = Fixture::new("DIM");
    std::fs::write(fixture.directory.path().join("stuck"), "").unwrap();
    let (is_error, text) =
        fixture.call("device_tap", json!({"x":0.5,"y":0.5,"wake_if_dimmed":true}));
    assert!(is_error);
    assert!(text.contains("not submitted"), "{text}");
    assert_eq!(fixture.touches(), [WAKE]);
}

#[test]
fn steps_stop_after_an_uncertain_gesture_unless_woken() {
    let tap = json!({"kind":"tap","x":0.5,"y":0.5});

    let mut fixture = Fixture::new("DIM");
    let (is_error, text) = fixture.call("device_step", json!({"actions":[tap, tap]}));
    assert!(is_error);
    let report = parse(&text);
    assert_eq!(report["failure_stage"], "display_dimmed");
    assert_eq!(report["completed_actions"], 0);
    assert_eq!(report["current_action_may_have_applied"], true);
    assert_eq!(report["display_was_dimmed"], true);
    assert_eq!(fixture.touches(), [TAP]);

    let mut fixture = Fixture::new("DIM");
    let (is_error, text) = fixture.call("device_step", json!({"actions":[tap]}));
    assert!(!is_error);
    let report = parse(&text);
    assert_eq!(report["completed_actions"], 1);
    assert_eq!(report["display_woken_first"], false);

    let mut fixture = Fixture::new("DIM");
    let (is_error, text) = fixture.call(
        "device_step",
        json!({"actions":[tap, tap],"wake_if_dimmed":true}),
    );
    assert!(!is_error, "{text}");
    let report = parse(&text);
    assert_eq!(report["completed_actions"], 2);
    assert_eq!(report["display_woken_first"], true);
    assert_eq!(fixture.touches(), [WAKE, TAP, TAP]);
}
