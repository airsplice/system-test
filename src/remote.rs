//! Running the rig on another computer of the same kind, from this one:
//! `remote <host> <command>`. The tools and the rig are built here, copied
//! over SSH, run there, and the run's folder is brought back. Nothing is
//! compiled on the other computer, so a Raspberry Pi is tested in the
//! time the test takes and not the time a Pi takes to build.
//!
//! The other computer must run the same system on the same kind of
//! processor, with libraries no older than this one's: the binaries built
//! here are the ones run there.

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};

use crate::rig::{self, TOOLS};

pub const USAGE: &str = "\
usage: system-test remote <host> [--env NAME=value]... <command> [options]

  <host>           where to run, as ssh takes it: pi@raspberrypi.local, or
                   a name from ~/.ssh/config. It must let this computer in
                   without asking (a key), and have rsync
  --env NAME=value set for the rig there, as AIRSPLICE_TEST_DISPLAY=main
                   to use its own screen; may be repeated
  <command>        run, soak, stress, day, festival or level, with their
                   options, other than --out, --binaries and --show; or
                   setup-pi, once, to make a Raspberry Pi with its
                   desktop ready (see the README, On another computer)

What a line of ~/airsplice-system-test/env there sets (NAME=value, no
spaces) is set for every run, before any --env. setup-pi writes it.

The run is kept there in ~/airsplice-system-test/runs and brought back to
runs/<date and time>-<host> here.
";

/// The folder on the other computer, under its user's home.
const THERE: &str = "airsplice-system-test";

/// `text` as one word of a POSIX shell.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The host's name without its user, with only what a folder's name may
/// hold.
fn label(host: &str) -> String {
    host.rsplit('@').next().unwrap_or(host).chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '-' }).collect()
}

/// What is asked of the rig there, and what it is given: none when the
/// arguments are not ones that can be run on another computer.
fn plan(args: &[String]) -> Result<(Vec<String>, Vec<String>)> {
    let mut env = Vec::new();
    let mut rest = args;
    while let [flag, value, more @ ..] = rest
        && flag == "--env"
    {
        let (name, _) = value.split_once('=').with_context(|| format!("--env takes NAME=value, not {value}"))?;
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            bail!("--env takes NAME=value, not {value}");
        }
        env.push(value.clone());
        rest = more;
    }
    match rest.first().map(String::as_str) {
        Some("run" | "soak" | "stress" | "day" | "festival" | "level" | "setup-pi") => {}
        Some(other) => bail!("{other} cannot be run on another computer: only run, soak, stress, day, festival and level can, and setup-pi"),
        None => bail!("nothing to run there\n\n{USAGE}"),
    }
    if let Some(local) = rest.iter().find(|a| matches!(a.as_str(), "--out" | "--binaries" | "--show")) {
        bail!("{local} names a folder on this computer, so it cannot be given to a run on another");
    }
    Ok((env, rest.to_vec()))
}

fn ssh(host: &str) -> Command {
    let mut c = Command::new("ssh");
    c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", host]);
    c
}

/// What `script` prints there.
fn asked(host: &str, script: &str) -> Result<String> {
    let out = ssh(host).arg(script).stdin(Stdio::null()).output().context("running ssh")?;
    if !out.status.success() {
        bail!("could not reach {host}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn copy(what: &str, from: &[&std::ffi::OsStr], to: &str, extra: &[&str]) -> Result<()> {
    let status = Command::new("rsync").args(["-a", "--partial"]).args(extra).args(from).arg(to).stdin(Stdio::null()).status().context("running rsync")?;
    if !status.success() {
        bail!("could not copy {what}");
    }
    Ok(())
}

pub fn main(args: &[String], stamp: &str) -> Result<bool> {
    let Some((host, rest)) = args.split_first() else { bail!("{USAGE}") };
    let (env, command) = plan(rest)?;

    let setup = command[0] == "setup-pi";

    // The same system and processor, or the binaries built here are no
    // use there.
    let ours = Command::new("uname").arg("-sm").output().context("running uname")?;
    let ours = String::from_utf8_lossy(&ours.stdout).trim().to_string();
    let found = asked(host, "uname -sm; for p in rsync Xvfb ffmpeg pulseaudio; do command -v $p >/dev/null || echo missing $p; done")?;
    let mut lines = found.lines();
    let theirs = lines.next().unwrap_or_default().trim();
    if theirs != ours {
        bail!("{host} is {theirs} and this computer is {ours}: what is built here would not run there");
    }
    // Not missing when the run is told where another is, or to do without.
    let given = |name: &str| env.iter().any(|e| e.starts_with(name));
    let missing: Vec<&str> = lines
        .filter_map(|l| l.strip_prefix("missing "))
        .filter(|p| !(*p == "Xvfb" && given("AIRSPLICE_TEST_XVFB=") || *p == "pulseaudio" && (given("AIRSPLICE_TEST_PULSEAUDIO=") || given("AIRSPLICE_TEST_SOUND="))))
        .collect();
    if missing.contains(&"rsync") {
        bail!("{host} has no rsync");
    }
    // After `setup-pi` the folder there says what the rig uses instead.
    if !missing.is_empty() && !setup && asked(host, &format!("test -f {THERE}/env && echo yes; true"))?.trim() != "yes" {
        eprintln!("{host} has no {}: see the README for what the rig does without", missing.join(", "));
    }

    if setup {
        asked(host, &format!("mkdir -p {THERE}"))?;
        let helpers = rig::home().join("helpers");
        copy("the helpers", &[helpers.as_os_str()], &format!("{host}:{THERE}/"), &["-z", "--delete"])?;
        return Ok(ssh(host).arg(format!("sh {THERE}/helpers/pi-setup.sh")).stdin(Stdio::null()).status().context("running ssh")?.success());
    }

    rig::build()?;
    let binaries = rig::default_binaries();
    let me = std::env::current_exe().context("finding this program")?;

    eprintln!("copying the tools to {host}");
    asked(host, &format!("mkdir -p {THERE}/target/apps/release {THERE}/runs"))?;
    let tools: Vec<std::path::PathBuf> = TOOLS.iter().map(|(_, binary)| binaries.join(binary)).collect();
    let mut from: Vec<&std::ffi::OsStr> = tools.iter().map(|p| p.as_os_str()).collect();
    copy("the tools", &from, &format!("{host}:{THERE}/target/apps/release/"), &["-z"])?;
    from = vec![me.as_os_str()];
    copy("the rig", &from, &format!("{host}:{THERE}/system-test"), &["-z"])?;
    let show = rig::home().join("show");
    from = vec![show.as_os_str()];
    copy("the show", &from, &format!("{host}:{THERE}/"), &["-z", "--delete"])?;
    let helpers = rig::home().join("helpers");
    from = vec![helpers.as_os_str()];
    copy("the helpers", &from, &format!("{host}:{THERE}/"), &["-z", "--delete"])?;

    let name = format!("{stamp}-{}", label(host));
    // Through `env`: a quoted word is not an assignment to the shell.
    let mut line = format!("cd {THERE} && exec env AIRSPLICE_TEST_HOME=\"$PWD\" $(cat env 2>/dev/null)");
    for e in &env {
        line.push(' ');
        line.push_str(&quoted(e));
    }
    line.push_str(" ./system-test");
    for a in &command {
        line.push(' ');
        line.push_str(&quoted(a));
    }
    line.push_str(&format!(" --out runs/{name}"));
    eprintln!("running on {host}: {}", command.join(" "));
    // With a terminal of its own there, so that stopping this, or losing
    // the connection, stops the rig and its tools too.
    let status = ssh(host).arg("-tt").arg(&line).stdin(Stdio::null()).status().context("running ssh")?;

    let here = rig::home().join("runs").join(&name);
    std::fs::create_dir_all(&here)?;
    let back = here.clone().into_os_string();
    copy("the run back", &[std::ffi::OsStr::new(&format!("{host}:{THERE}/runs/{name}/"))], &Path::new(&back).display().to_string(), &["-z"])?;
    eprintln!("the run from {host} is in {}", here.display());
    match status.code() {
        Some(0) => Ok(true),
        Some(255) => bail!("the connection to {host} was lost; the run so far is in {}", here.display()),
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn only_what_runs_the_tools_is_taken_and_no_folders_of_this_computer() {
        let (env, command) = plan(&words("--env AIRSPLICE_TEST_DISPLAY=main --env A=b level short --light")).unwrap();
        assert_eq!(env, ["AIRSPLICE_TEST_DISPLAY=main", "A=b"]);
        assert_eq!(command, ["level", "short", "--light"]);
        assert_eq!(plan(&words("setup-pi")).unwrap().1, ["setup-pi"]);
        assert!(plan(&words("check")).is_err());
        assert!(plan(&words("build")).is_err());
        assert!(plan(&[]).is_err());
        assert!(plan(&words("run --out runs/x")).is_err());
        assert!(plan(&words("--env NOTHING level smoke")).is_err());
        assert!(plan(&words("--env A;B=c level smoke")).is_err());
    }

    #[test]
    fn words_are_quoted_for_the_shell_there_and_a_host_names_a_folder() {
        assert_eq!(quoted("short"), "'short'");
        assert_eq!(quoted("it's; rm"), "'it'\\''s; rm'");
        assert_eq!(label("pi@raspberrypi.local"), "raspberrypi.local");
        assert_eq!(label("a/b c"), "a-b-c");
    }
}
