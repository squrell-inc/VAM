//! `vam node restore`: hands this terminal over to `vamd --restore`, so that the storage password
//! and the recovery key are only ever in one process (DS-R704).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use clap::Args;

use crate::output::{self, fail, ExitCode};

const ENV_FILE: &str = "/etc/vam/vamd.env";

#[derive(Args, Default)]
pub struct RestoreArgs {
    /// Only rehearse: read and check everything, and change nothing. It works beside a VAM that
    /// runs, and on any computer with `vam` and `vamd`.
    #[arg(long)]
    pub check: bool,
    /// The copies to bring back, when there is more than one and VAM can't choose.
    #[arg(long, value_name = "NAME")]
    pub set: Option<String>,
    /// The storage's address, https://host or https://host:port. What you don't name here is asked.
    #[arg(long)]
    pub endpoint: Option<String>,
    #[arg(long)]
    pub region: Option<String>,
    #[arg(long)]
    pub bucket: Option<String>,
    /// The folder in the bucket, for example vam.
    #[arg(long)]
    pub folder: Option<String>,
    #[arg(long)]
    pub access_key_id: Option<String>,
    /// The `vamd` binary. Default: the one beside `vam`.
    #[arg(long, value_name = "PATH")]
    pub vamd: Option<PathBuf>,
}

impl RestoreArgs {
    fn for_vamd(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["--restore".into()];
        if self.check {
            args.push("--check".into());
        }
        let named = [
            ("--set", &self.set),
            ("--endpoint", &self.endpoint),
            ("--region", &self.region),
            ("--bucket", &self.bucket),
            ("--folder", &self.folder),
            ("--access-key-id", &self.access_key_id),
        ];
        for (name, value) in named {
            if let Some(value) = value {
                // In one piece, so that a value never reads as an option.
                args.push(format!("{name}={value}").into());
            }
        }
        args
    }
}

/// The settings in vamd's environment file, as systemd gives them to it.
fn settings_in(text: &str) -> Vec<(String, String)> {
    let assignments = text.lines().filter_map(|line| {
        let line = line.trim();
        if line.starts_with(['#', ';']) {
            return None;
        }
        let (name, value) = line.split_once('=')?;
        let name = name.trim();
        let name = name.strip_prefix("export ").unwrap_or(name).trim();
        let value = value.trim();
        let quoted = ['"', '\''].iter().find_map(|quote| {
            let inside = value.strip_prefix(*quote)?;
            inside.strip_suffix(*quote)
        });
        Some((name.to_string(), quoted.unwrap_or(value).to_string()))
    });
    assignments.filter(|(name, _)| !name.is_empty()).collect()
}

fn command(args: &RestoreArgs, vamd: &Path, env_file: &Path) -> Result<Command> {
    let mut command = Command::new(vamd);
    command.args(args.for_vamd());
    match std::fs::read_to_string(env_file) {
        Ok(text) => {
            for (name, value) in settings_in(&text) {
                // What this shell says wins, as with every other command.
                if std::env::var_os(&name).is_none() {
                    command.env(name, value);
                }
            }
        }
        // A rehearsal works on a computer without VAM's settings.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) if args.check => {}
        Err(e) => {
            return Err(fail(
                ExitCode::Failure,
                format!(
                    "{} can't be read: {e}. Run this as root.",
                    env_file.display()
                ),
            ))
        }
    }
    Ok(command)
}

pub fn run(args: RestoreArgs) -> Result<()> {
    if output::is_json() {
        return Err(fail(
            ExitCode::Usage,
            "vam node restore asks questions, so it has no --json",
        ));
    }
    if !output::stdin_is_tty() || !output::stdout_is_tty() {
        return Err(fail(
            ExitCode::Usage,
            "vam node restore needs a terminal, because the password and the recovery key are \
             typed",
        ));
    }
    let beside = || {
        let vam = std::env::current_exe().ok()?;
        Some(vam.parent()?.join("vamd")).filter(|path| path.is_file())
    };
    let vamd = args.vamd.clone().or_else(beside).ok_or_else(|| {
        fail(
            ExitCode::Failure,
            "no vamd binary found beside vam; install it there, or pass --vamd PATH",
        )
    })?;
    let mut command = command(&args, &vamd, Path::new(ENV_FILE))?;
    // The terminal, signals and the exit code are vamd's from here on.
    use std::os::unix::process::CommandExt;
    let e = command.exec();
    Err(fail(
        ExitCode::Failure,
        format!("{} can't be started: {e}", vamd.display()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vamd_gets_the_options_and_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let env_file = dir.path().join("vamd.env");
        std::fs::write(
            &env_file,
            "# where\nVAMD_DB_PATH=/data/state.db\nexport VAM_DRIVE9_ROOT=\"/data/drive9\"\n\nno\n",
        )
        .unwrap();
        let args = RestoreArgs {
            check: true,
            folder: Some("--set".into()),
            ..RestoreArgs::default()
        };
        let command = command(&args, Path::new("/bin/vamd"), &env_file).unwrap();
        let given: Vec<_> = command.get_args().collect();
        assert_eq!(given, ["--restore", "--check", "--folder=--set"]);
        let env: Vec<_> = command
            .get_envs()
            .map(|(name, value)| (name.to_str().unwrap(), value.unwrap().to_str().unwrap()))
            .collect();
        assert_eq!(
            env,
            [
                ("VAMD_DB_PATH", "/data/state.db"),
                ("VAM_DRIVE9_ROOT", "/data/drive9")
            ]
        );
    }

    /// DS-R704: no option takes a secret.
    #[test]
    fn no_option_takes_a_secret() {
        use clap::Args as _;
        let command = RestoreArgs::augment_args(clap::Command::new("restore"));
        let names: Vec<_> = command
            .get_arguments()
            .filter_map(|arg| arg.get_long())
            .collect();
        let known = [
            "check",
            "set",
            "endpoint",
            "region",
            "bucket",
            "folder",
            "access-key-id",
            "vamd",
        ];
        assert_eq!(names, known);
    }
}
