//! Signed runner builds that are kept and reused. Only building needs the
//! keychain and a development team; later starts just install and run it.
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::Context;

use super::{
    configure_physical_signing, runner_bundle_identifiers, signing, validate_team_id,
    with_xcodebuild_diagnostics, write_runner_project, write_runner_project_to,
};
use crate::process::{CommandRunner, ProcessCommandRunner};

const BUILD_TIMEOUT: Duration = Duration::from_secs(170);
const COMPLETE_MARKER: &str = "prepared";

/// Builds survive MCP upgrades as long as the runner sources and Xcode match.
fn builds_directory() -> anyhow::Result<PathBuf> {
    if let Some(path) = std::env::var_os("IOS_RUNNER_CACHE_DIR") {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is required to keep the signed iPhone runner")?;
    Ok(home.join("Library/Application Support/device-simulator-mcp/ios-runner/builds"))
}

fn sources_revision() -> anyhow::Result<String> {
    let directory = tempfile::tempdir()?;
    write_runner_project_to(directory.path(), "ABCDEFGHIJ")?;
    let mut files = Vec::new();
    let mut pending = vec![directory.path().to_path_buf()];
    while let Some(path) = pending.pop() {
        for entry in fs::read_dir(path)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    // FNV-1a: stable between releases, unlike the standard library hasher.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for file in files {
        for byte in fs::read(file)? {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    Ok(format!("{hash:016x}"))
}

async fn xcode_build_version() -> anyhow::Result<String> {
    let output = ProcessCommandRunner
        .run("xcodebuild", &["-version".to_owned()])
        .await
        .context("physical iPhone control requires Xcode")?;
    anyhow::ensure!(
        output.success,
        "xcodebuild is unavailable; install Xcode and select it with xcode-select"
    );
    parse_xcode_build_version(&String::from_utf8_lossy(&output.stdout))
}

fn parse_xcode_build_version(output: &str) -> anyhow::Result<String> {
    output
        .lines()
        .find_map(|line| line.strip_prefix("Build version "))
        .map(str::trim)
        .filter(|version| {
            !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
        .map(str::to_owned)
        .context("xcodebuild returned no build version")
}

fn embedded_profiles(products: &Path) -> [PathBuf; 2] {
    ["DeviceRunner.app", "DeviceRunnerUITests-Runner.app"].map(|application| {
        products
            .join("Debug-iphoneos")
            .join(application)
            .join("embedded.mobileprovision")
    })
}

fn test_run_file(products: &Path) -> Option<PathBuf> {
    fs::read_dir(products)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "xctestrun")
        })
}

/// Returns the reusable test run when both apps are still signed for the device.
fn reusable_build(directory: &Path, team_id: &str, udid: &str) -> Option<PathBuf> {
    if !directory.join(COMPLETE_MARKER).is_file() {
        return None;
    }
    let products = directory.join("Build/Products");
    let (runner, tests) = runner_bundle_identifiers(team_id);
    let now = SystemTime::now();
    let valid = embedded_profiles(&products)
        .iter()
        .zip([runner, tests])
        .all(|(profile, bundle)| signing::file_allows(profile, team_id, udid, &bundle, now));
    valid.then(|| test_run_file(&products)).flatten()
}

/// The team chosen earlier for this device, even if that build has expired.
pub(super) fn prepared_team(udid: &str) -> anyhow::Result<String> {
    let mut teams = Vec::new();
    for team in fs::read_dir(builds_directory()?)
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(team_id) = team.file_name().into_string() else {
            continue;
        };
        if validate_team_id(&team_id).is_err() {
            continue;
        }
        let (runner, _) = runner_bundle_identifiers(&team_id);
        let prepared = fs::read_dir(team.path())
            .into_iter()
            .flatten()
            .flatten()
            .any(|build| {
                let [profile, _] = embedded_profiles(&build.path().join("Build/Products"));
                signing::file_allows(&profile, &team_id, udid, &runner, SystemTime::UNIX_EPOCH)
            });
        if prepared {
            teams.push(team_id);
        }
    }
    match teams.as_slice() {
        [team] => Ok(team.clone()),
        [] => anyhow::bail!(
            "this iPhone is not prepared yet. Run `device-simulator-mcp prepare-ios-runner` once in a terminal on the Mac to see the available teams and the exact command; IOS_DEVICE_TEAM_ID also selects a team"
        ),
        _ => anyhow::bail!(
            "this iPhone is prepared for several development teams; choose one with IOS_DEVICE_TEAM_ID"
        ),
    }
}

async fn lock(directory: &Path) -> anyhow::Result<fs::File> {
    fs::create_dir_all(directory)?;
    let file = fs::File::create(directory.join(".lock"))?;
    let deadline = tokio::time::Instant::now() + BUILD_TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "another process is still building the iPhone runner"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Reuses the signed build or creates it. `provisioning_updates` overrides
/// the environment, which is off by default.
pub(super) async fn ensure(
    team_id: &str,
    udid: &str,
    provisioning_updates: Option<bool>,
) -> anyhow::Result<PathBuf> {
    validate_team_id(team_id)?;
    let team_directory = builds_directory()?.join(team_id);
    let _lock = lock(&team_directory).await?;
    let revision = format!("{}-{}", sources_revision()?, xcode_build_version().await?);
    let directory = team_directory.join(revision);
    if let Some(test_run) = reusable_build(&directory, team_id, udid) {
        return Ok(test_run);
    }

    let project = write_runner_project(team_id)?;
    let provisioning_updates = match provisioning_updates {
        Some(updates) => updates,
        None => configure_physical_signing(project.path(), team_id, udid)?,
    };
    if directory.exists() {
        fs::remove_dir_all(&directory)?;
    }
    build(
        project.path(),
        &directory,
        &format!("platform=iOS,id={udid}"),
        team_id,
        udid,
        Some(provisioning_updates),
    )
    .await?;
    // The products run on their own; intermediates only take disk space.
    for unused in [
        "Build/Intermediates.noindex",
        "ModuleCache.noindex",
        "SDKStatCaches.noindex",
        "Index.noindex",
        "Logs",
    ] {
        let _ = fs::remove_dir_all(directory.join(unused));
    }
    fs::write(directory.join(COMPLETE_MARKER), "")?;
    reusable_build(&directory, team_id, udid).ok_or_else(|| {
        anyhow::anyhow!(
            "Xcode built the iPhone runner, but its profile does not include this iPhone"
        )
    })
}

/// `signing` is `None` for unsigned Simulator builds.
async fn build(
    project: &Path,
    derived_data: &Path,
    destination: &str,
    team_id: &str,
    udid: &str,
    signing: Option<bool>,
) -> anyhow::Result<()> {
    let arguments = build_arguments(project, derived_data, destination, team_id, signing);
    let output = ProcessCommandRunner
        .run_with_timeout("xcodebuild", &arguments, BUILD_TIMEOUT)
        .await
        .context("building the iPhone runner")?;
    if output.success {
        return Ok(());
    }
    let log = project.join("xcodebuild.log");
    fs::write(&log, [output.stdout, output.stderr].concat())?;
    Err(with_xcodebuild_diagnostics(
        anyhow::anyhow!("Xcode could not build and sign the iPhone runner"),
        &log,
        udid,
        team_id,
    ))
}

fn build_arguments(
    project: &Path,
    derived_data: &Path,
    destination: &str,
    team_id: &str,
    signing: Option<bool>,
) -> Vec<String> {
    let project = project.join("DeviceRunner.xcodeproj").display().to_string();
    let derived_data = derived_data.display().to_string();
    let team = format!("DEVELOPMENT_TEAM={team_id}");
    let mut arguments = vec![
        "build-for-testing",
        "-quiet",
        "-project",
        &project,
        "-scheme",
        "DeviceRunner",
        "-destination",
        destination,
        "-destination-timeout",
        "30",
        "-derivedDataPath",
        &derived_data,
        &team,
        "CODE_SIGN_STYLE=Automatic",
        if signing.is_some() {
            "CODE_SIGNING_ALLOWED=YES"
        } else {
            "CODE_SIGNING_ALLOWED=NO"
        },
    ];
    if signing == Some(true) {
        arguments.push("-allowProvisioningUpdates");
        arguments.push("-allowProvisioningDeviceRegistration");
    }
    arguments.into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
pub(super) async fn simulator(project: &Path, udid: &str) -> anyhow::Result<PathBuf> {
    let derived_data = project.join("derived");
    let destination = format!("platform=iOS Simulator,id={udid}");
    build(
        project,
        &derived_data,
        &destination,
        "ABCDEFGHIJ",
        udid,
        None,
    )
    .await?;
    test_run_file(&derived_data.join("Build/Products")).context("no Simulator test run was built")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_depends_only_on_the_runner_sources() {
        let revision = sources_revision().unwrap();
        assert_eq!(revision.len(), 16);
        assert_eq!(revision, sources_revision().unwrap());
    }

    #[test]
    fn reads_the_xcode_build_version() {
        assert_eq!(
            parse_xcode_build_version("Xcode 27.3\nBuild version 27C47\n").unwrap(),
            "27C47"
        );
        assert!(parse_xcode_build_version("Xcode 27.3\n").is_err());
        assert!(parse_xcode_build_version("Build version ../x\n").is_err());
    }

    #[test]
    fn never_reuses_an_unfinished_build() {
        let directory = tempfile::tempdir().unwrap();
        let products = directory.path().join("Build/Products");
        fs::create_dir_all(&products).unwrap();
        fs::write(products.join("DeviceRunner.xctestrun"), "").unwrap();
        assert!(test_run_file(&products).is_some());
        assert!(reusable_build(directory.path(), "ABCDEFGHIJ", "device-123").is_none());
        fs::write(directory.path().join(COMPLETE_MARKER), "").unwrap();
        assert!(reusable_build(directory.path(), "ABCDEFGHIJ", "device-123").is_none());
    }

    #[test]
    fn provisioning_and_device_registration_require_explicit_opt_in() {
        let arguments = |signing| {
            build_arguments(
                Path::new("/runner"),
                Path::new("/derived"),
                "platform=iOS,id=device-123",
                "ABCDEFGHIJ",
                signing,
            )
        };
        let local = arguments(Some(false));
        assert!(local.contains(&"platform=iOS,id=device-123".to_owned()));
        assert!(local.contains(&"DEVELOPMENT_TEAM=ABCDEFGHIJ".to_owned()));
        assert!(local.contains(&"CODE_SIGNING_ALLOWED=YES".to_owned()));
        assert!(!local.iter().any(|argument| argument.contains("allowProv")));
        let updates = arguments(Some(true));
        assert!(updates.contains(&"-allowProvisioningUpdates".to_owned()));
        assert!(updates.contains(&"-allowProvisioningDeviceRegistration".to_owned()));
        assert!(arguments(None).contains(&"CODE_SIGNING_ALLOWED=NO".to_owned()));
    }
}
