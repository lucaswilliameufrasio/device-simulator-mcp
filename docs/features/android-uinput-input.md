# Android input on restricted devices

Some Xiaomi/HyperOS builds deny `INJECT_EVENTS` to the ADB shell unless
**USB debugging (Security settings)** is enabled. Enabling that separate
toggle may require a physical SIM. With an already authorized ADB connection,
the MCP can use an accessible virtual touchscreen without changing settings,
granting permissions, requiring a SIM or using root.

## Selection and limits

For a selected ADB serial, `device_capabilities` refreshes the probe;
the first input runs it if needed. Successful results are cached per
serial until stop, refresh or input failure. The probe runs
`adb -s SERIAL shell input keyevent 0` (unknown key). Success selects
`input_backend: "adb"`. Only a failing probe with `SecurityException` or
`INJECT_EVENTS` on stderr triggers the fallback check. The shell must have
write access to the `/dev/uinput` character device and belong to its owning
group. Supported helper ABIs: `arm64-v8a` and `x86_64` (Android API 30+).
Other failures report `input_backend: "unavailable"` with `input_error`.
The probe does not create a device: execution, SELinux and kernel ioctl
failures can still occur on first use. No gesture is replayed on failure.

With `input_backend: "uinput"` the transport remains `backend: "adb"`.
`controls.text` and `controls.multitouch` are false. `device_type` returns
a touchscreen-specific error, including within `device_step`. Capture and
UI Automator inspection still use ADB. iOS and emulator gRPC use their own
input paths.

- `device_tap` takes normalized `x` and `y` and defaults to an 80 ms
  uinput contact. For a standalone long press on either ADB input path,
  use `{"x":0.5,"y":0.5,"hold_ms":750}` (1–10000 ms).
- `device_swipe` takes `x1`, `y1`, `x2`, `y2` and lasts 300 ms.
  Coordinates map to integer pixels using `wm size` (override if present),
  then to the inclusive 0–32767 axis range. Use the default display
  in its natural orientation.

The server embeds both binaries. On first touch it pushes one to a unique
path in `/data/local/tmp`, applies mode 755 and opens a non-PTY shell. One
helper per serial reads `touch X Y END_X END_Y MS` lines on stdin. It sends
`ready` after creating the touchscreen and `ok` after each release.
`device_stop` or server shutdown closes stdin; the helper destroys the
touchscreen and the shell removes the executable on exit.

## Dimmed displays

HyperOS dims an idle display, even while charging with "stay awake" on. The
first touch then only restores brightness and never reaches the app. Before
each uinput gesture the server reads the default display's policy from
`dumpsys display`. If it is `DIM`, there are two behaviors:

- **Default: report.** The gesture is sent once and the result becomes JSON
  with `display_was_dimmed: true`, `display_woken_first: false` and a
  `warning`. Observe the screen before deciding to repeat the gesture.
  `device_step` stops with `failure_stage: "display_dimmed"` if more actions
  remain, because they would assume a screen the gesture may not have reached.
- **`wake_if_dimmed: true`** on `device_tap`, `device_swipe` or `device_step`.
  The server first touches the top edge (status bar), waits for the display to
  leave `DIM`, then sends the gesture and reports `display_woken_first: true`.
  If the display stays dimmed, the call fails without sending the gesture.
  A device that delivers touches while dimmed also delivers this extra one,
  which a full-screen app could receive.

Bright displays keep the plain text result. An unreadable policy counts as
not dimmed. The check applies only to `input_backend: "uinput"`; with
`input_backend: "adb"` the option has no effect, and targets other than
Android ADB reject it.

## Rebuild and test

From the repository root with Android NDK r30 (30.0.16248370) on Linux:

```sh
ANDROID_NDK_HOME="$HOME/Android/Sdk/ndk/30.0.16248370" bash scripts/build-uitouch.sh
git diff --exit-code -- native/uitouch-arm64-v8a native/uitouch-x86_64
cargo build --locked
```

For Darwin set `NDK_HOST_TAG=darwin-x86_64`. Commit both regenerated
binaries with source changes. End users do not need the NDK.

The ignored integration test sends real gestures. On an unlocked test device
with gesture navigation and `input_backend: "uinput"`, open a screen with
a safe link that launches a different activity. Set its normalized center
and the expected launcher package, for example:

```sh
UINPUT_TEST_SERIAL=SERIAL UINPUT_TEST_X=0.4 UINPUT_TEST_Y=0.36 \
UINPUT_TEST_LAUNCHER=com.miui.home \
cargo test --locked --test mcp_integration uinput_navigation -- --ignored
```

The test checks foreground transitions after tap and swipe. On the POCO,
also compare the Flutter counter before and after three FAB taps, switch
a native tab, and check `device_capture` and `device_inspect` on both targets.
