# Changelog

All notable changes to this project will be documented in this file.

## [0.5.0] - 2026-12-22

Physical iPhone control:

- Sign the runner once with `prepare-ios-runner --team-id T --device D` and reuse that build. Later starts need no team ID, keychain or open Xcode, even over SSH. Without arguments, the command lists teams, connected iPhones and what to run.
- **Changed default:** connect through the USB service built into macOS, without `iproxy`; input and accessibility now work in `device_step`. Set `IOS_RUNNER_TRANSPORT=xcode` to keep the previous cable-free file exchange.
- **Changed output:** inspection uses one snapshot, names roles (`button` instead of a raw type), skips anonymous containers, and `visible` means inside the app frame.
- List system alerts that cover the app first in `device_inspect`, with role `systemAlert`.
- Return an error when XCTest rejects input, such as typing without a focused field, and include the reason in `device_step`.
- Add `keep_app_state` to `device_start` to open an app without relaunching it.
- Refuse a second session on a busy iPhone, and report a locked iPhone immediately.
- Fix local signing being blocked by unrelated App Store profiles, and restarts failing while the runner port was still held.
- Stop Xcode from collecting device diagnostics when the runner fails.

## [0.4.2] - 2026-12-21

- Report `display_was_dimmed` when an Android uinput gesture is sent to a dimmed display, where HyperOS uses the first touch only to restore brightness. `device_step` stops before the remaining actions.
- Add optional `wake_if_dimmed` to `device_tap`, `device_swipe` and `device_step` to restore brightness before the gesture.

## [0.4.1] - 2026-12-19

- Restore Apple Silicon release builds with cargo-dist 0.34.0 and an explicit macOS 26 runner.
- Refresh Rust dependencies, serve-sim, Android NDK helpers, GitHub Actions and documentation tooling.
- Bundle documentation fonts locally and update the SVG selector parser.

## [0.4.0] - 2026-12-18

- Fix Android inspection by sending the complete dump script to the device shell and reporting empty dumps.
- Probe Android input access and use a persistent uinput touchscreen when shell injection is denied. Expose text availability and optional `device_tap.hold_ms`.

## [0.3.0] - 2026-10-22

### Bug Fixes

- Tolerate denied process-group cleanup


### Features

- Add multi-device and native iPhone control

## [0.2.0] - 2026-10-10

### Features

- Add persistent device sessions and bounded observations

- Add bounded accessibility inspection filters

- Expand cross-platform device inspection and control


### Other

- Separate platform I/O and expose backend capabilities

- Compare equivalent CLI captures and idle MCP resources

## [0.1.5] - 2026-09-26

### Features

- Add AI client MCP installer CLI

## [0.1.4] - 2026-09-26

### Bug Fixes

- Expose iOS simulator input repair


### Chores

- Add release notes and project skills


### Other

- Serialize platform environment tests

## [0.1.3] - 2026-09-13

### Bug Fixes

- Keep public installer executable

- Replace Astro favicon

- Clarify platform setup instructions

- Explain missing device dependencies


### Documentation

- Prepare repository for public release

## [0.1.2] - 2026-09-13

### CI / Build

- Configure cargo-dist action pins


### Features

- Redesign device simulator landing page


### Other

- Add mocked backend and device e2e coverage

## [0.1.1] - 2026-09-12

### Features

- Harden private device distribution

## [0.1.0] - 2026-09-12

### Bug Fixes

- Harden device backends and project guidance

- Make release preparation retryable


### Features

- Add cross-platform device simulator MCP

