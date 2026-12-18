//! A single touchscreen per active serial, shared by all clones of this MCP.
use std::{collections::HashMap, process::Stdio, time::Duration};

use anyhow::{Context, ensure};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::ChildStdout,
    sync::Mutex,
    time::timeout,
};

use crate::{
    platform::{adb_arguments, run_adb},
    process::{CommandRunner, ManagedProcess},
};

struct Helper {
    process: ManagedProcess,
    output: BufReader<ChildStdout>,
}

impl Helper {
    async fn start(
        serial: &str,
        binary: &[u8],
        runner: &dyn CommandRunner,
    ) -> anyhow::Result<Self> {
        let file = tempfile::NamedTempFile::new()?;
        tokio::fs::write(file.path(), binary).await?;
        // Only the generated ASCII basename enters the remote shell.
        let name = file
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid helper name")?;
        ensure!(
            name.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c)),
            "unsafe helper name"
        );
        let remote = format!("/data/local/tmp/uitouch-{name}");
        run_adb(
            runner,
            serial,
            &[
                "push",
                file.path().to_str().context("invalid helper path")?,
                &remote,
            ],
        )
        .await?;
        let script = format!("trap 'rm -f {remote}' EXIT; chmod 755 {remote} && {remote} 2>&1");
        let args = adb_arguments(serial, &["shell", "-T", &script]);
        let mut process = ManagedProcess::spawn_with_streams(
            "adb",
            &args,
            Stdio::piped(),
            Stdio::piped(),
            Stdio::null(),
        )?;
        let output = BufReader::new(
            process
                .child
                .stdout
                .take()
                .context("missing helper stdout")?,
        );
        let mut helper = Self { process, output };
        helper.expect("ready").await?;
        Ok(helper)
    }

    async fn expect(&mut self, expected: &str) -> anyhow::Result<()> {
        let mut line = String::new();
        (&mut self.output).take(256).read_line(&mut line).await?;
        ensure!(
            !line.is_empty(),
            "uinput helper disconnected; check adb and helper execution permissions"
        );
        ensure!(
            line.trim() == expected,
            "uinput helper failed: {}",
            line.trim()
        );
        Ok(())
    }

    async fn close(mut self) {
        drop(self.process.child.stdin.take());
        if timeout(Duration::from_secs(2), self.process.child.wait())
            .await
            .is_err()
        {
            self.process.stop().await;
        }
    }
}

#[derive(Default)]
pub(crate) struct Touchscreens(Mutex<HashMap<String, Helper>>);

impl Touchscreens {
    pub async fn send(
        &self,
        serial: &str,
        binary: &[u8],
        runner: &dyn CommandRunner,
        command: &str,
    ) -> anyhow::Result<String> {
        let mut helpers = self.0.lock().await;
        // Taking ownership ensures cancellation or an ambiguous write drops
        // the stream rather than consuming an old acknowledgement next time.
        let mut helper = match helpers.remove(serial) {
            Some(helper) => helper,
            None => Helper::start(serial, binary, runner).await?,
        };
        let stdin = helper
            .process
            .child
            .stdin
            .as_mut()
            .context("missing helper stdin")?;
        stdin.write_all(command.as_bytes()).await?;
        helper.expect("ok").await?;
        helpers.insert(serial.to_owned(), helper);
        Ok("Android touch completed".to_owned())
    }

    pub async fn stop(&self, serial: &str) {
        if let Some(helper) = self.0.lock().await.remove(serial) {
            helper.close().await;
        }
    }

    pub async fn shutdown(&self) {
        for (_, helper) in self.0.lock().await.drain() {
            helper.close().await;
        }
    }
}
