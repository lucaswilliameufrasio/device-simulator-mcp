//! Legacy platform CLI I/O. No MCP framework or presentation dependencies.
use crate::{
    device, ios,
    process::{CommandOutput, CommandRunner},
};
use std::{
    io,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

#[derive(Clone, Copy, Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Orientation {
    Portrait,
    PortraitUpsideDown,
    LandscapeLeft,
    LandscapeRight,
}

impl Orientation {
    pub(crate) fn serve_sim_value(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::PortraitUpsideDown => "portrait_upside_down",
            Self::LandscapeLeft => "landscape_left",
            Self::LandscapeRight => "landscape_right",
        }
    }

    fn android_rotation(self) -> u8 {
        match self {
            Self::Portrait => 0,
            Self::LandscapeLeft => 1,
            Self::PortraitUpsideDown => 2,
            Self::LandscapeRight => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Ios,
    Android,
}

pub(crate) fn configured_platform() -> anyhow::Result<Platform> {
    parse_platform(&std::env::var("DEVICE_PLATFORM").unwrap_or_else(|_| "ios".to_owned()))
}

pub(crate) fn parse_platform(platform: &str) -> anyhow::Result<Platform> {
    match platform.to_ascii_lowercase().as_str() {
        "ios" => Ok(Platform::Ios),
        "android" => Ok(Platform::Android),
        platform => anyhow::bail!("unsupported DEVICE_PLATFORM '{platform}'; use ios or android"),
    }
}

pub(crate) async fn discover_ios_simulators(
    runner: &dyn CommandRunner,
) -> anyhow::Result<Vec<device::DeviceTarget>> {
    discover_ios_simulators_with_backend(runner, device::ios_simulator_backend()?).await
}

pub(crate) async fn discover_ios_simulators_with_backend(
    runner: &dyn CommandRunner,
    backend: device::IosSimulatorBackend,
) -> anyhow::Result<Vec<device::DeviceTarget>> {
    let output = run_command(
        runner,
        "xcrun",
        &[
            "simctl".to_owned(),
            "list".to_owned(),
            "devices".to_owned(),
            "--json".to_owned(),
        ],
    )
    .await?;
    let inventory: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let groups = inventory
        .get("devices")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("invalid iOS Simulator inventory"))?;
    let mut devices = Vec::new();
    for runtime in groups.values() {
        let Some(entries) = runtime.as_array() else {
            continue;
        };
        for entry in entries {
            let Some(udid) = entry.get("udid").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if ios::validate_udid(udid).is_err() {
                continue;
            }
            let name = entry
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("iOS Simulator")
                .to_owned();
            let state = entry
                .get("state")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            let available = entry
                .get("isAvailable")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            let availability = if available {
                state.to_ascii_lowercase()
            } else {
                "unavailable".to_owned()
            };
            devices.push(device::DeviceTarget::IosSimulator {
                udid: udid.to_ascii_lowercase(),
                name,
                availability,
                backend: backend.clone(),
            });
        }
    }
    Ok(devices)
}

pub(crate) async fn discover_android_devices(
    runner: &dyn CommandRunner,
) -> anyhow::Result<Vec<device::DeviceTarget>> {
    let output = run_command(runner, "adb", &["devices".to_owned(), "-l".to_owned()]).await?;
    let listing = String::from_utf8_lossy(&output.stdout);
    let mut devices = Vec::new();
    for line in listing.lines().skip(1) {
        let mut columns = line.split_whitespace();
        let Some(serial) = columns.next() else {
            continue;
        };
        let Some(state) = columns.next() else {
            continue;
        };
        let model = columns
            .find_map(|column| column.strip_prefix("model:"))
            .map(|model| model.replace('_', " "));
        let name = model.unwrap_or_else(|| serial.to_owned());
        let availability = match state {
            "device" => "available",
            "offline" => "offline",
            "unauthorized" => "unauthorized",
            other => other,
        };
        devices.push(device::android_adb_target(
            serial.to_owned(),
            name,
            availability.to_owned(),
        ));
    }
    Ok(devices)
}

pub(crate) async fn start_device(
    platform: Platform,
    device_id: &str,
    runner: &dyn CommandRunner,
) -> anyhow::Result<String> {
    match platform {
        Platform::Ios => anyhow::bail!("iOS lifecycle must use the ownership-aware helper"),
        Platform::Android => {
            run_command(runner, "adb", &["start-server".to_owned()])
                .await
                .map(output_text)?;
            tokio::time::timeout(
                Duration::from_secs(15),
                run_adb(runner, device_id, &["wait-for-device"]),
            )
            .await
            .map_err(|_| anyhow::anyhow!("Android Emulator did not become ready"))??;
            Ok("Android Emulator is ready".to_owned())
        }
    }
}

pub(crate) async fn status_device(
    platform: Platform,
    device_id: &str,
    runner: &dyn CommandRunner,
) -> anyhow::Result<String> {
    match platform {
        Platform::Ios => run_serve_sim_for_device(runner, device_id, &["--list"]).await,
        Platform::Android => run_adb(runner, device_id, &["get-state"]).await,
    }
}

pub(crate) async fn capture_device(
    platform: Platform,
    device_id: &str,
    name: &str,
    runner: &dyn CommandRunner,
) -> anyhow::Result<(Vec<u8>, String)> {
    match platform {
        Platform::Ios => {
            let directory = tempfile::tempdir()?;
            let path = directory.path().join(format!("{name}.png"));
            let output = run_command(
                runner,
                "xcrun",
                &[
                    "simctl".to_owned(),
                    "io".to_owned(),
                    device_id.to_owned(),
                    "screenshot".to_owned(),
                    path.display().to_string(),
                ],
            )
            .await?;
            let image_bytes = if output.stdout.is_empty() {
                tokio::fs::read(&path).await?
            } else {
                output.stdout
            };
            let _ = tokio::fs::remove_file(&path).await;
            Ok((image_bytes, "Captured iOS Simulator display".to_owned()))
        }
        Platform::Android => Ok((
            run_adb_bytes(runner, device_id, &["exec-out", "screencap", "-p"]).await?,
            "Captured Android Emulator display".to_owned(),
        )),
    }
}

pub(crate) async fn inspect_android_accessibility(
    serial: &str,
    runner: &dyn CommandRunner,
) -> anyhow::Result<serde_json::Value> {
    static NEXT_DUMP: AtomicU64 = AtomicU64::new(0);
    let remote_path = format!(
        "/sdcard/device-simulator-mcp-{}-{}.xml",
        std::process::id(),
        NEXT_DUMP.fetch_add(1, Ordering::Relaxed)
    );
    let script = format!(
        "path={remote_path}; trap 'rm -f \"$path\" >/dev/null 2>&1' EXIT HUP INT TERM; uiautomator dump --compressed \"$path\" >/dev/null && test -s \"$path\" || {{ echo 'uiautomator dump failed or produced no XML' >&2; exit 1; }}; cat \"$path\""
    );
    let xml = run_adb_bytes(runner, serial, &["shell", &script]).await?;
    crate::android_accessibility::parse(&xml)
}

pub(crate) enum AndroidAction<'a> {
    Tap(f64, f64),
    Hold(f64, f64, u32),
    Swipe((f64, f64, f64, f64)),
    Type(&'a str),
}

/// What a dimmed display did to a submitted uinput gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DimmedDisplay {
    /// The gesture was sent while dimmed; it may only have restored brightness.
    GestureUncertain,
    /// A neutral touch restored brightness before the gesture was sent.
    WokenFirst,
}

impl DimmedDisplay {
    pub(crate) fn annotate(self, report: &mut serde_json::Value) {
        report["display_was_dimmed"] = true.into();
        report["display_woken_first"] = (self == Self::WokenFirst).into();
        if self == Self::GestureUncertain {
            report["warning"] = "the display was dimmed; this gesture may only have restored brightness without reaching the app. Observe the screen before deciding to repeat it, or set wake_if_dimmed=true".into();
        }
    }
}

#[derive(Debug)]
pub(crate) struct Submission {
    message: String,
    pub(crate) dimmed: Option<DimmedDisplay>,
}

impl From<String> for Submission {
    fn from(message: String) -> Self {
        Self {
            message,
            dimmed: None,
        }
    }
}

impl Submission {
    pub(crate) fn into_text(self) -> String {
        match self.dimmed {
            None => self.message,
            Some(dimmed) => {
                let mut report = serde_json::json!({"message": self.message});
                dimmed.annotate(&mut report);
                report.to_string()
            }
        }
    }
}

/// The first power request belongs to the default display. Unknown output and
/// failed queries count as not dimmed so that the check never blocks input.
async fn android_display_dimmed(runner: &dyn CommandRunner, serial: &str) -> bool {
    let script = "dumpsys display | grep -o 'mPowerRequest=policy=[A-Z]*'";
    run_adb(runner, serial, &["shell", script])
        .await
        .is_ok_and(|output| {
            output.lines().next().map(str::trim) == Some("mPowerRequest=policy=DIM")
        })
}

/// Touches the top edge (status bar) and waits until the display is bright.
async fn wake_dimmed_display(
    serial: &str,
    binary: &[u8],
    runner: &dyn CommandRunner,
    screens: &crate::android_uinput::Touchscreens,
) -> anyhow::Result<()> {
    screens
        .send(serial, binary, runner, "touch 16384 150 16384 150 40\n")
        .await?;
    for _ in 0..10 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        if !android_display_dimmed(runner, serial).await {
            return Ok(());
        }
    }
    anyhow::bail!("the display stayed dimmed after a wake touch; the gesture was not submitted")
}

pub(crate) async fn android_action(
    serial: &str,
    backend: device::AndroidInput,
    action: AndroidAction<'_>,
    wake_if_dimmed: bool,
    runner: &dyn CommandRunner,
    screens: &crate::android_uinput::Touchscreens,
) -> anyhow::Result<Submission> {
    use crate::device::AndroidInput;
    use AndroidAction::*;
    let mut dimmed = None;
    let message = match backend {
        AndroidInput::Adb => match action {
            Tap(x, y) => tap_device(Platform::Android, serial, x, y, runner).await,
            Swipe(points) => swipe_device(Platform::Android, serial, points, runner).await,
            Type(text) => type_on_device(Platform::Android, serial, text, runner).await,
            Hold(x, y, ms) => {
                let (x, y) = normalized_pixels(x, y, android_dimensions(runner, serial).await?);
                run_adb(
                    runner,
                    serial,
                    &["shell", "input", "swipe", &x, &y, &x, &y, &ms.to_string()],
                )
                .await
            }
        },
        AndroidInput::Uinput(binary) => {
            let (x, y, ex, ey, ms) = match action {
                Type(_) => anyhow::bail!(
                    "Text input is unavailable on the Android uinput touchscreen backend"
                ),
                Tap(x, y) => (x, y, x, y, 80),
                Hold(x, y, ms) => (x, y, x, y, ms),
                Swipe((x, y, ex, ey)) => (x, y, ex, ey, 300),
            };
            let (size, is_dimmed) = tokio::join!(
                android_dimensions(runner, serial),
                android_display_dimmed(runner, serial)
            );
            let size = size?;
            let (x, y) = axes(x, y, size);
            let (ex, ey) = axes(ex, ey, size);
            if is_dimmed && wake_if_dimmed {
                wake_dimmed_display(serial, binary, runner, screens).await?;
                dimmed = Some(DimmedDisplay::WokenFirst);
            } else if is_dimmed {
                dimmed = Some(DimmedDisplay::GestureUncertain);
            }
            screens
                .send(
                    serial,
                    binary,
                    runner,
                    &format!("touch {x} {y} {ex} {ey} {ms}\n"),
                )
                .await
        }
    }?;
    Ok(Submission { message, dimmed })
}

pub(crate) async fn tap_device(
    platform: Platform,
    device_id: &str,
    x: f64,
    y: f64,
    runner: &dyn CommandRunner,
) -> anyhow::Result<String> {
    match platform {
        Platform::Ios => {
            run_serve_sim_for_device(runner, device_id, &["tap", &x.to_string(), &y.to_string()])
                .await
        }
        Platform::Android => {
            let (x, y) = normalized_pixels(x, y, android_dimensions(runner, device_id).await?);
            run_adb(runner, device_id, &["shell", "input", "tap", &x, &y]).await
        }
    }
}

pub(crate) async fn swipe_device(
    platform: Platform,
    device_id: &str,
    (x1, y1, x2, y2): (f64, f64, f64, f64),
    runner: &dyn CommandRunner,
) -> anyhow::Result<String> {
    match platform {
        Platform::Ios => {
            for gesture in [
                gesture_payload("begin", x1, y1),
                gesture_payload("move", x2, y2),
                gesture_payload("end", x2, y2),
            ] {
                run_serve_sim_for_device(runner, device_id, &["gesture", &gesture]).await?;
            }
            Ok("Swipe completed".to_owned())
        }
        Platform::Android => {
            let dimensions = android_dimensions(runner, device_id).await?;
            let (start_x, start_y) = normalized_pixels(x1, y1, dimensions);
            let (end_x, end_y) = normalized_pixels(x2, y2, dimensions);
            run_adb(
                runner,
                device_id,
                &[
                    "shell", "input", "swipe", &start_x, &start_y, &end_x, &end_y, "300",
                ],
            )
            .await
        }
    }
}

pub(crate) async fn type_on_device(
    platform: Platform,
    device_id: &str,
    text: &str,
    runner: &dyn CommandRunner,
) -> anyhow::Result<String> {
    match platform {
        Platform::Ios => run_serve_sim_for_device(runner, device_id, &["type", text]).await,
        Platform::Android => {
            run_adb(
                runner,
                device_id,
                &["shell", "input", "text", &escape_android_text(text)],
            )
            .await
        }
    }
}

pub(crate) async fn rotate_device(
    platform: Platform,
    device_id: &str,
    orientation: Orientation,
    runner: &dyn CommandRunner,
) -> anyhow::Result<String> {
    match platform {
        Platform::Ios => {
            run_serve_sim_for_device(
                runner,
                device_id,
                &["rotate", orientation.serve_sim_value()],
            )
            .await
        }
        Platform::Android => {
            let rotation = orientation.android_rotation().to_string();
            run_adb(
                runner,
                device_id,
                &[
                    "shell",
                    "settings",
                    "put",
                    "system",
                    "accelerometer_rotation",
                    "0",
                ],
            )
            .await?;
            run_adb(
                runner,
                device_id,
                &[
                    "shell",
                    "settings",
                    "put",
                    "system",
                    "user_rotation",
                    &rotation,
                ],
            )
            .await?;
            Ok(format!(
                "Android Emulator rotated to {}; automatic rotation is disabled",
                orientation.serve_sim_value()
            ))
        }
    }
}

pub(crate) fn escape_android_text(text: &str) -> String {
    let mut escaped_text = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            ' ' => escaped_text.push_str("%s"),
            '\\' | '&' | ';' | '|' | '<' | '>' | '(' | ')' | '~' | '*' | '?' | '!' | '#' | '$'
            | '\'' | '"' => {
                escaped_text.push('\\');
                escaped_text.push(character);
            }
            _ => escaped_text.push(character),
        }
    }
    escaped_text
}

async fn android_dimensions(
    runner: &dyn CommandRunner,
    serial: &str,
) -> anyhow::Result<(f64, f64)> {
    let output = run_adb(runner, serial, &["shell", "wm", "size"]).await?;
    let dimensions = output
        .lines()
        .rev()
        .find_map(|line| line.rsplit_once(' ').map(|(_, value)| value.trim()))
        .ok_or_else(|| anyhow::anyhow!("could not determine Android display size"))?;
    parse_display_size(dimensions)
}

fn normalized_pixels(x: f64, y: f64, (width, height): (f64, f64)) -> (String, String) {
    (pixel(x, width).to_string(), pixel(y, height).to_string())
}

fn pixel(value: f64, extent: f64) -> u32 {
    (value * (extent - 1.0)).round() as u32
}

fn axes(x: f64, y: f64, (width, height): (f64, f64)) -> (u32, u32) {
    let scale = |v, extent| pixel(v, extent) * 32767 / (extent as u32 - 1).max(1);
    (scale(x, width), scale(y, height))
}

#[test]
fn axes_are_quantized_to_display_pixels_before_scaling() {
    assert_eq!(axes(0., 1., (1440., 3200.)), (0, 32767));
    assert_eq!(axes(1., 0., (1440., 3200.)), (32767, 0));
    assert_eq!(axes(0.5, 0.25, (4., 5.)), (21844, 8191));
    assert_eq!(axes(1., 1., (1., 1.)), (0, 0));
}

pub(crate) async fn run_serve_sim_for_device(
    runner: &dyn CommandRunner,
    device_id: &str,
    arguments: &[&str],
) -> anyhow::Result<String> {
    run_serve_sim_with_device(runner, Some(device_id), arguments).await
}

async fn run_serve_sim_with_device(
    runner: &dyn CommandRunner,
    device_id: Option<&str>,
    arguments: &[&str],
) -> anyhow::Result<String> {
    let mut command_arguments = Vec::new();
    if let Some(device) = device_id {
        if arguments
            .first()
            .is_some_and(|argument| !argument.starts_with('-'))
        {
            command_arguments.push(arguments[0].to_owned());
            command_arguments.extend(["--device".to_owned(), device.to_owned()]);
            command_arguments.extend(arguments[1..].iter().map(|argument| (*argument).to_owned()));
        } else {
            command_arguments.extend(arguments.iter().map(|argument| (*argument).to_owned()));
            command_arguments.push(device.to_owned());
        }
    } else {
        command_arguments.extend(arguments.iter().map(|argument| (*argument).to_owned()));
    }
    let (program, command_arguments) = ios::command(command_arguments)?;
    run_command(runner, &program, &command_arguments)
        .await
        .map(output_text)
}

pub(crate) fn adb_arguments(serial: &str, arguments: &[&str]) -> Vec<String> {
    let mut result = Vec::with_capacity(arguments.len() + 2);
    result.extend(["-s".to_owned(), serial.to_owned()]);
    result.extend(arguments.iter().map(|argument| (*argument).to_owned()));
    result
}

pub(crate) async fn run_adb(
    runner: &dyn CommandRunner,
    serial: &str,
    arguments: &[&str],
) -> anyhow::Result<String> {
    run_command(runner, "adb", &adb_arguments(serial, arguments))
        .await
        .map(output_text)
}

pub(crate) fn parse_display_size(dimensions: &str) -> anyhow::Result<(f64, f64)> {
    let (width, height) = dimensions
        .split_once('x')
        .ok_or_else(|| anyhow::anyhow!("invalid Android display size: {dimensions}"))?;
    let dimensions = (width.parse::<f64>()?, height.parse::<f64>()?);
    anyhow::ensure!(
        dimensions.0.is_finite()
            && dimensions.1.is_finite()
            && dimensions.0 >= 1.0
            && dimensions.1 >= 1.0
            && dimensions.0 <= 8192.0
            && dimensions.1 <= 8192.0,
        "invalid Android display dimensions"
    );
    Ok(dimensions)
}

async fn run_adb_bytes(
    runner: &dyn CommandRunner,
    serial: &str,
    arguments: &[&str],
) -> anyhow::Result<Vec<u8>> {
    run_command(runner, "adb", &adb_arguments(serial, arguments))
        .await
        .map(|output| output.stdout)
}

async fn run_command(
    runner: &dyn CommandRunner,
    command: &str,
    arguments: &[String],
) -> anyhow::Result<CommandOutput> {
    let output = runner
        .run(command, arguments)
        .await
        .map_err(|error| actionable_command_error(command, error))?;
    if !output.success {
        let message = command_output(
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        );
        if let Some(error) = actionable_device_failure(command, &message) {
            return Err(error);
        }
        anyhow::bail!("{command} failed with {}: {}", output.status, message);
    }
    Ok(output)
}

fn output_text(output: CommandOutput) -> String {
    command_output(
        &String::from_utf8_lossy(&output.stdout),
        &String::from_utf8_lossy(&output.stderr),
    )
}

pub(crate) fn actionable_command_error(command: &str, error: anyhow::Error) -> anyhow::Error {
    if !error
        .downcast_ref::<io::Error>()
        .is_some_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
        return error;
    }
    let message = match command {
        "adb" => "`adb` was not found. Install Android SDK Platform-Tools, add its platform-tools directory to PATH, and retry.".to_owned(),
        "npx" => "`npx` was not found. Install Node.js 24.22.1 or newer, ensure npx is on PATH, and retry.".to_owned(),
        "xcrun" => "`xcrun` was not found. Install Xcode Command Line Tools with `xcode-select --install`, then retry.".to_owned(),
        _ => format!("`{command}` was not found. Install it and ensure it is on PATH, then retry."),
    };
    anyhow::anyhow!(message)
}

pub(crate) fn actionable_device_failure(command: &str, output: &str) -> Option<anyhow::Error> {
    if command == "adb"
        && (output.contains("no devices/emulators found") || output.contains("device offline"))
    {
        return Some(anyhow::anyhow!(
            "No usable Android device was found. Start an Android Emulator or connect a device, then retry. Set ANDROID_SERIAL when more than one device is available."
        ));
    }
    if command == "npx" && output.contains("could not determine executable to run") {
        return Some(anyhow::anyhow!(
            "`serve-sim` could not be started through npx. Install Node.js 24.22.1 or newer, ensure npx is on PATH, and retry."
        ));
    }
    None
}

pub(crate) fn gesture_payload(gesture_type: &str, x: f64, y: f64) -> String {
    format!(r#"{{"type":"{gesture_type}","x":{x},"y":{y}}}"#)
}

pub(crate) fn command_output(standard_output: &str, standard_error: &str) -> String {
    let output = standard_output.trim();
    if !output.is_empty() {
        return output.to_owned();
    }
    standard_error.trim().to_owned()
}
