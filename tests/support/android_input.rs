use std::process::Command;
use std::time::{Duration, Instant};

use super::{Client, server_command};
use serde_json::{Value, json};

// This fixture uses the same stdio protocol as the other integration tests.
fn foreground(serial: &str) -> String {
    let output = Command::new("adb")
        .args(["-s", serial, "shell", "dumpsys", "window"])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|line| line.contains("mCurrentFocus=Window{"))
        .and_then(|line| line.split_whitespace().last())
        .expect("foreground activity")
        .to_owned()
}

fn await_change(serial: &str, previous: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        std::thread::sleep(Duration::from_millis(350));
        let current = foreground(serial);
        if current != previous {
            return current;
        }
        assert!(
            Instant::now() < deadline,
            "foreground activity did not change"
        );
    }
}

#[test]
#[ignore = "Requires an unlocked uinput test phone and a navigation target"]
fn uinput_navigation() {
    let serial = std::env::var("UINPUT_TEST_SERIAL").unwrap();
    let coordinate = |name| std::env::var(name).unwrap().parse::<f64>().unwrap();
    let x = coordinate("UINPUT_TEST_X");
    let y = coordinate("UINPUT_TEST_Y");
    let launcher = std::env::var("UINPUT_TEST_LAUNCHER").unwrap();
    assert!(!launcher.is_empty());
    let mut client = Client::start_target(server_command(), Some(&serial));
    let mut call = |name: &str, arguments: Value| {
        let response = client.request("tools/call", json!({"name":name,"arguments":arguments}));
        let result = &response["result"];
        assert_eq!(
            result["isError"], false,
            "{name}: {}",
            result["content"][0]["text"]
        );
        result["content"][0].clone()
    };
    let capabilities = call("device_capabilities", json!({}));
    let caps: Value = serde_json::from_str(capabilities["text"].as_str().unwrap()).unwrap();
    assert_eq!(caps["input_backend"], "uinput");
    assert_eq!(caps["controls"]["text"], false);
    let before = foreground(&serial);
    call("device_tap", json!({"x":x,"y":y}));
    let after = await_change(&serial, &before);
    assert!(!after.contains(&launcher));
    call(
        "device_swipe",
        json!({"x1":0.5,"y1":0.98,"x2":0.5,"y2":0.35}),
    );
    let home = await_change(&serial, &after);
    call("device_stop", json!({}));
    assert!(home.contains(&launcher));
}
