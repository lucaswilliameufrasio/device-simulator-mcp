use std::{env, fs, path::PathBuf};

use anyhow::{Context, bail};
use serde_json::Value;

use crate::{
    cli::PrepareIosRunnerArgs,
    process::{CommandRunner, ProcessCommandRunner},
};

const GENERATED_MARKER: &str = "device-simulator-mcp-personal-team-runner";

#[derive(Debug, PartialEq)]
struct Phone {
    name: String,
    udid: String,
}

#[derive(Debug, PartialEq)]
struct Team {
    id: String,
    name: String,
    personal: bool,
}

pub(crate) async fn run(arguments: PrepareIosRunnerArgs) -> anyhow::Result<()> {
    anyhow::ensure!(
        cfg!(target_os = "macos"),
        "prepare-ios-runner requires macOS and Xcode"
    );
    let Some(team_id) = arguments.team_id else {
        return print_choices().await;
    };
    super::validate_team_id(&team_id)?;
    match arguments.device {
        Some(device) => {
            prepare_device(&team_id, &device, arguments.allow_provisioning_updates).await
        }
        None => write_project(&team_id, arguments.output_dir),
    }
}

async fn prepare_device(
    team_id: &str,
    device: &str,
    allow_provisioning_updates: bool,
) -> anyhow::Result<()> {
    let phone = find_phone(connected_phones().await?, device)?;
    super::ensure_unlocked(&phone.udid).await?;
    println!("Preparing the signed runner for {}...", phone.name);
    let test_run =
        super::build::ensure(team_id, &phone.udid, Some(allow_provisioning_updates)).await?;
    println!("Starting it once to confirm that the iPhone accepts it...");
    let session =
        super::RunningSession::start(super::Transport::Usb, &phone.udid, team_id, &test_run)
            .await?;
    session.stop().await;
    println!(
        "{} is ready. device_start now works without a team ID.",
        phone.name
    );
    Ok(())
}

fn find_phone(phones: Vec<Phone>, query: &str) -> anyhow::Result<Phone> {
    let mut matches = phones
        .into_iter()
        .filter(|phone| phone.name == query || phone.udid.eq_ignore_ascii_case(query));
    let phone = matches
        .next()
        .with_context(|| format!("no connected iPhone matches '{query}'"))?;
    anyhow::ensure!(
        matches.next().is_none(),
        "several iPhones are named '{query}'; pass the UDID"
    );
    Ok(phone)
}

async fn print_choices() -> anyhow::Result<()> {
    let teams = xcode_teams().await;
    let phones = connected_phones().await?;
    println!("Development teams in Xcode:");
    for team in &teams {
        let kind = if team.personal {
            "personal"
        } else {
            "organization"
        };
        println!("  {}  {} ({kind})", team.id, team.name);
    }
    if teams.is_empty() {
        println!("  none; sign in under Xcode > Settings > Accounts");
    }
    println!("Connected iPhones:");
    for phone in &phones {
        println!("  {}  {}", phone.udid, phone.name);
    }
    if phones.is_empty() {
        println!("  none; connect one by USB and unlock it");
    }
    let team = teams.first().map_or("<TEAM_ID>", |team| team.id.as_str());
    let phone = phones.first().map_or("<UDID>", |phone| phone.udid.as_str());
    println!("\nPrepare an iPhone once with the team you choose:");
    println!("  device-simulator-mcp prepare-ios-runner --team-id {team} --device {phone}");
    println!("If Xcode has no profile for it yet, add --allow-provisioning-updates.");
    println!("That lets Xcode register the app and the iPhone with that team at Apple.");
    Ok(())
}

/// Best effort: this is an Xcode preference, not a documented interface.
async fn xcode_teams() -> Vec<Team> {
    let arguments = ["export", "com.apple.dt.Xcode", "-"].map(str::to_owned);
    match ProcessCommandRunner.run("defaults", &arguments).await {
        Ok(output) if output.success => parse_teams(&output.stdout),
        _ => Vec::new(),
    }
}

fn parse_teams(preferences: &[u8]) -> Vec<Team> {
    let Ok(preferences) = plist::from_bytes::<plist::Value>(preferences) else {
        return Vec::new();
    };
    let mut teams = Vec::new();
    let accounts = preferences
        .as_dictionary()
        .and_then(|fields| fields.get("IDEProvisioningTeamByIdentifier"))
        .and_then(plist::Value::as_dictionary);
    for team in accounts
        .into_iter()
        .flat_map(plist::Dictionary::values)
        .filter_map(plist::Value::as_array)
        .flatten()
        .filter_map(plist::Value::as_dictionary)
    {
        let text = |key| team.get(key).and_then(plist::Value::as_string);
        let Some(id) = text("teamID").filter(|id| super::validate_team_id(id).is_ok()) else {
            continue;
        };
        let team = Team {
            id: id.to_owned(),
            name: text("teamName").unwrap_or("unnamed team").to_owned(),
            personal: team
                .get("isFreeProvisioningTeam")
                .and_then(plist::Value::as_boolean)
                .unwrap_or(false),
        };
        if !teams.contains(&team) {
            teams.push(team);
        }
    }
    // A personal team needs nobody else's approval, so it is the first example.
    teams.sort_by_key(|team| !team.personal);
    teams
}

async fn connected_phones() -> anyhow::Result<Vec<Phone>> {
    let arguments = ["devicectl", "list", "devices", "--json-output", "-"].map(str::to_owned);
    let output = ProcessCommandRunner.run("xcrun", &arguments).await?;
    anyhow::ensure!(output.success, "devicectl could not list devices");
    Ok(parse_phones(&serde_json::from_slice(&output.stdout)?))
}

fn parse_phones(inventory: &Value) -> Vec<Phone> {
    let devices = inventory
        .pointer("/result/devices")
        .and_then(Value::as_array);
    devices
        .into_iter()
        .flatten()
        .filter_map(|device| {
            let text = |path| device.pointer(path).and_then(Value::as_str);
            let udid = text("/hardwareProperties/udid")?;
            let is_simulated = text("/hardwareProperties/reality") == Some("simulated");
            let is_unavailable = text("/connectionProperties/tunnelState") == Some("unavailable");
            if is_simulated || is_unavailable || super::validate_udid(udid).is_err() {
                return None;
            }
            Some(Phone {
                name: text("/deviceProperties/name")
                    .unwrap_or("iPhone")
                    .to_owned(),
                udid: udid.to_owned(),
            })
        })
        .collect()
}

fn write_project(team_id: &str, output_dir: Option<PathBuf>) -> anyhow::Result<()> {
    let output_directory = match output_dir {
        Some(output_directory) if output_directory.is_absolute() => output_directory,
        Some(output_directory) => env::current_dir()?.join(output_directory),
        None => default_output_directory(team_id)?,
    };
    let marker_contents = format!(
        "{GENERATED_MARKER}\n{}\n{}\n",
        env!("CARGO_PKG_VERSION"),
        team_id
    );

    if output_directory.exists() {
        if is_prepared_project(&output_directory, &marker_contents)? {
            println!("Existing Xcode signing project left unchanged:");
            print_next_steps(&output_directory);
            return Ok(());
        }
        bail!(
            "output directory already exists and was left untouched: {}",
            output_directory.display()
        );
    }

    let parent_directory = output_directory
        .parent()
        .filter(|parent_directory| !parent_directory.as_os_str().is_empty())
        .context("output directory must have a parent")?;
    fs::create_dir_all(parent_directory).with_context(|| {
        format!(
            "creating persistent Xcode project parent directory {}",
            parent_directory.display()
        )
    })?;
    let staged_directory = tempfile::Builder::new()
        .prefix(".ios-runner-signing-")
        .tempdir_in(parent_directory)
        .context("creating a staging directory beside the persistent Xcode project")?;
    super::write_runner_project_to(staged_directory.path(), team_id)?;
    fs::write(
        staged_directory
            .path()
            .join(".device-simulator-mcp-signing-project"),
        marker_contents,
    )?;
    fs::rename(staged_directory.path(), &output_directory).with_context(|| {
        format!(
            "publishing the prepared Xcode project at {}",
            output_directory.display()
        )
    })?;

    println!("Prepared the Xcode-managed signing project:");
    print_next_steps(&output_directory);
    Ok(())
}

fn default_output_directory(team_id: &str) -> anyhow::Result<PathBuf> {
    let home_directory = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("HOME is required; pass --output-dir explicitly"))?;
    Ok(home_directory
        .join("Library/Application Support/device-simulator-mcp/ios-runner/signing")
        .join(env!("CARGO_PKG_VERSION"))
        .join(team_id))
}

fn is_prepared_project(directory: &std::path::Path, expected_marker: &str) -> anyhow::Result<bool> {
    let marker_path = directory.join(".device-simulator-mcp-signing-project");
    let project_path = directory.join("DeviceRunner.xcodeproj/project.pbxproj");
    if !marker_path.is_file() || !project_path.is_file() {
        return Ok(false);
    }
    Ok(fs::read_to_string(marker_path)? == expected_marker)
}

fn print_next_steps(output_directory: &std::path::Path) {
    println!(
        "  Project: {}",
        output_directory.join("DeviceRunner.xcodeproj").display()
    );
    println!("  1. Open the project in Xcode and select the connected iPhone as destination.");
    println!("  2. Choose Product > Build For > Testing to let Xcode create local profiles.");
    println!("  3. Do not choose Product > Test; the runner test intentionally stays active.");
    println!("  4. After the build succeeds, start the iPhone from the MCP again.");
    println!("  This only prepares signing; it does not send device input.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_personal_teams_first_without_duplicates() {
        let preferences = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>IDEProvisioningTeamByIdentifier</key><dict>
<key>account-1</key><array>
<dict><key>isFreeProvisioningTeam</key><false/><key>teamID</key><string>COMPANY001</string><key>teamName</key><string>Company</string></dict>
<dict><key>isFreeProvisioningTeam</key><true/><key>teamID</key><string>PERSONAL01</string><key>teamName</key><string>Person</string></dict>
</array>
<key>account-2</key><array>
<dict><key>isFreeProvisioningTeam</key><false/><key>teamID</key><string>COMPANY001</string><key>teamName</key><string>Company</string></dict>
<dict><key>teamID</key><string>../bad</string></dict>
</array></dict></dict></plist>"#;
        let ids: Vec<_> = parse_teams(preferences)
            .into_iter()
            .map(|team| (team.id, team.personal))
            .collect();
        assert_eq!(
            ids,
            [
                ("PERSONAL01".to_owned(), true),
                ("COMPANY001".to_owned(), false)
            ]
        );
        assert!(parse_teams(b"broken").is_empty());
    }

    #[test]
    fn finds_only_reachable_physical_phones() {
        let phone = |name: &str, udid: &str, reality: &str, tunnel: &str| {
            serde_json::json!({
                "deviceProperties": {"name": name},
                "hardwareProperties": {"udid": udid, "reality": reality},
                "connectionProperties": {"tunnelState": tunnel},
            })
        };
        let inventory = serde_json::json!({"result": {"devices": [
            phone("Desk", "UDID-1", "physical", "connected"),
            phone("Simulator", "UDID-2", "simulated", "connected"),
            phone("Away", "UDID-3", "physical", "unavailable"),
            phone("Desk", "UDID-4", "physical", "disconnected"),
        ]}});
        let phones = parse_phones(&inventory);
        assert_eq!(phones.len(), 2);
        assert!(find_phone(parse_phones(&inventory), "Desk").is_err());
        assert!(find_phone(parse_phones(&inventory), "Away").is_err());
        assert_eq!(find_phone(phones, "udid-1").unwrap().udid, "UDID-1");
    }

    #[test]
    fn resolves_custom_project_directory_without_overwriting_existing_content() {
        let temporary_directory = tempfile::tempdir().unwrap();
        let output_directory = temporary_directory.path().join("runner-project");
        fs::create_dir(&output_directory).unwrap();
        fs::write(output_directory.join("keep.txt"), "user content").unwrap();

        let marker = format!(
            "{GENERATED_MARKER}\n{}\nABCDEFGHIJ\n",
            env!("CARGO_PKG_VERSION")
        );
        assert!(!is_prepared_project(&output_directory, &marker).unwrap());
        assert_eq!(
            fs::read_to_string(output_directory.join("keep.txt")).unwrap(),
            "user content"
        );
    }

    #[test]
    fn recognizes_an_existing_project_only_when_its_marker_matches() {
        let temporary_directory = tempfile::tempdir().unwrap();
        let project_directory = temporary_directory.path();
        let project_file = project_directory.join("DeviceRunner.xcodeproj/project.pbxproj");
        fs::create_dir_all(project_file.parent().unwrap()).unwrap();
        fs::write(&project_file, "generated project").unwrap();
        let marker_path = project_directory.join(".device-simulator-mcp-signing-project");
        let expected_marker = format!(
            "{GENERATED_MARKER}\n{}\nABCDEFGHIJ\n",
            env!("CARGO_PKG_VERSION")
        );
        fs::write(&marker_path, &expected_marker).unwrap();

        assert!(is_prepared_project(project_directory, &expected_marker).unwrap());
        assert!(!is_prepared_project(project_directory, "different marker").unwrap());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn creates_and_reuses_a_team_scoped_persistent_signing_project() {
        let temporary_directory = tempfile::tempdir().unwrap();
        let output_directory = temporary_directory.path().join("prepared-runner");
        write_project("ABCDEFGHIJ", Some(output_directory.clone())).unwrap();

        let project_file = output_directory.join("DeviceRunner.xcodeproj/project.pbxproj");
        let original_project = fs::read_to_string(&project_file).unwrap();
        assert!(original_project.contains("DEVELOPMENT_TEAM = ABCDEFGHIJ;"));
        assert!(original_project.contains("org.devicesimulatormcp.runner.teamabcdefghij"));
        assert!(original_project.contains("org.devicesimulatormcp.tests.teamabcdefghij"));

        write_project("ABCDEFGHIJ", Some(output_directory)).unwrap();
        assert_eq!(fs::read_to_string(project_file).unwrap(), original_project);
    }
}
