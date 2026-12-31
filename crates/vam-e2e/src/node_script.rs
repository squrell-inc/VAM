//! The `node-script` step: runs a Node script of the repo (an SDK scenario script) against the
//! runner's vamd, holding an App key (and, when asked, the owner's key for approvals).
//!
//! The script gets an empty environment except `PATH`, `VAM_URL`, `VAM_APP_KEY`, `VAM_APP_ID`,
//! `VAM_OWNER_TOKEN` (only with `ownerAs`), `NODE_EXTRA_CA_CERTS` (the runner's CA), `VAM_OUT`
//! (the run's folder), `VAM_LOG` (vamd's log) and the host's `VAM_SPEED_*` settings. Keys are
//! scrubbed from the output the report shows. A missing `node` is `env`; a script that does not
//! exist, a wrong exit, a missing or forbidden text, or a hang is `product`. This module is a
//! child of `engine`; the format is in `scenario.rs`.

use super::{Engine, Fail};
use crate::scenario::{Class, CliExit, NodeScript, Scenario};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

impl Engine {
    /// `node-script: { script, as, ownerAs, args, exit, contains, absent, timeout }`
    pub(super) fn node_script_step(&mut self, x: &NodeScript, s: &Scenario) -> Result<(), Fail> {
        let what = format!("`{}` runs and ends as the scenario names", x.script);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let script = root.join(&x.script);
        if !script.is_file() {
            return Err(Fail::new(
                Class::Product,
                what,
                format!("{} does not exist", x.script),
            ));
        }
        let app_key = self.key_of(Some(&x.as_))?.ok_or_else(|| {
            Fail::new(Class::Scenario, "an App key for the app piece", "none yet")
        })?;
        let owner = match &x.owner_as {
            // The `org-admin` piece has no key of its own: it is the node's first key.
            Some(a) => Some(
                self.key_of(Some(a))?
                    .unwrap_or_else(|| self.api.key().to_string()),
            ),
            None => None,
        };
        let app_id = self.expand_draft_urns(&format!("{{{{app:{}}}}}", x.as_), false)?;
        // The mock model reads `e2e-step:<label>` and `mock-script:<scenario>` in the prompt; a
        // script appends this text to every prompt it sends (empty for a real model).
        let mock_script = if self.model == super::MOCK_MODEL {
            format!("mock-script:{}", s.id)
        } else {
            String::new()
        };
        let mut cmd = Command::new("node");
        cmd.arg(&script);
        for a in &x.args {
            cmd.arg(self.expand_draft_urns(&self.expand(a, false)?, false)?);
        }
        cmd.current_dir(&root)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("VAM_URL", self.api.base())
            .env("VAM_APP_KEY", &app_key)
            .env("VAM_APP_ID", &app_id)
            .env("VAM_MODEL", &self.model)
            .env("VAM_MOCK_SCRIPT", mock_script)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own process group, so a timeout can kill the script and every child it started.
            .process_group(0);
        if let Some(o) = &owner {
            cmd.env("VAM_OWNER_TOKEN", o);
        }
        if let Some(ca) = self.api.ca_path() {
            cmd.env("NODE_EXTRA_CA_CERTS", ca);
        }
        if let Some(dir) = &self.run_dir {
            cmd.env("VAM_OUT", dir)
                .env("VAM_LOG", dir.join("vamd").join("vamd.log"));
        }
        // The settings of a measuring script (`VAM_SPEED_ROUNDS`), which a scenario can't name.
        cmd.envs(std::env::vars().filter(|(k, _)| k.starts_with("VAM_SPEED_")));
        let mut child = cmd.spawn().map_err(|e| {
            Fail::new(
                Class::Env,
                "`node` is installed",
                format!("cannot start node: {e}"),
            )
        })?;
        let mut out = child.stdout.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");
        let t_out = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = out.read_to_string(&mut s);
            s
        });
        let t_err = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            s
        });
        let limit = Duration::from_secs(x.timeout.unwrap_or(60));
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if start.elapsed() > limit => {
                    let _ = Command::new("kill")
                        .args(["-KILL", &format!("-{}", child.id())])
                        .status();
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(Fail::new(Class::Harness, "wait for node", e.to_string())),
            }
        };
        let text = format!(
            "{}{}",
            t_out.join().unwrap_or_default(),
            t_err.join().unwrap_or_default()
        );
        let mut secrets = vec![app_key.as_str()];
        if let Some(o) = &owner {
            secrets.push(o);
        }
        let mut shown = self.scrub(&text);
        for s in secrets {
            shown = shown.replace(s, "[key]");
        }
        let shown: String = shown.chars().take(1500).collect();
        let Some(status) = status else {
            return Err(Fail::new(
                Class::Product,
                what,
                format!("no exit within {} s: {shown}", limit.as_secs()),
            ));
        };
        let want_ok = !matches!(x.exit, Some(CliExit::Fail));
        if status.success() != want_ok {
            return Err(Fail::new(
                Class::Product,
                format!("{what} (exit {})", if want_ok { "ok" } else { "fail" }),
                format!("exit {:?}: {shown}", status.code()),
            ));
        }
        for c in &x.contains {
            let c = self.expand_draft_urns(&self.expand(c, false)?, false)?;
            if !text.contains(&c) {
                return Err(Fail::new(
                    Class::Product,
                    format!("{what} and prints `{c}`"),
                    shown,
                ));
            }
        }
        for a in &x.absent {
            let a = self.expand_draft_urns(&self.expand(a, false)?, false)?;
            if text.contains(&a) {
                return Err(Fail::new(
                    Class::Product,
                    format!("{what} and never prints `{a}`"),
                    shown,
                ));
            }
        }
        Ok(())
    }
}
