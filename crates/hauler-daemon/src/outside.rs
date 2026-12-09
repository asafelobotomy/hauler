//! Programs haulerd starts that must not live in its sandbox.
//!
//! `hauler.service` holds haulerd in a sandbox (no new privileges, the system read-only, key
//! stores hidden). Two helpers need what the sandbox takes away: the app that opens a finished
//! file is the person's own app, and oysterAV's scan asks for the administrator password
//! (pkexec) when it uses its privileged scanners. Under systemd these are handed to a transient
//! user unit (`systemd-run --user`), which the user manager starts outside the sandbox.
//! Anywhere else (a terminal, tests) they are plain child processes.

use std::ffi::{OsStr, OsString};
use std::path::Path;

const SYSTEMD_RUN: &str = "/usr/bin/systemd-run";

/// True when systemd started this process as a unit and `systemd-run` is there.
fn in_unit() -> bool {
    std::env::var_os("INVOCATION_ID").is_some() && Path::new(SYSTEMD_RUN).exists()
}

/// The program and leading arguments that run `program` outside the sandbox. `wait` keeps the
/// caller attached: the helper's output and exit code come back as if it were a child.
pub fn argv(program: &OsStr, wait: bool) -> Vec<OsString> {
    argv_for(program, wait, in_unit())
}

fn argv_for(program: &OsStr, wait: bool, unit: bool) -> Vec<OsString> {
    if !unit {
        return vec![program.to_owned()];
    }
    let mut v: Vec<OsString> = [SYSTEMD_RUN, "--user", "--quiet", "--collect"].iter().map(Into::into).collect();
    if wait {
        v.extend(["--wait", "--pipe"].iter().map(OsString::from));
    }
    v.push("--".into());
    v.push(program.to_owned());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_child_outside_systemd() {
        assert_eq!(argv_for(OsStr::new("xdg-open"), false, false), vec![OsString::from("xdg-open")]);
    }

    #[test]
    fn a_transient_unit_under_systemd() {
        let v = argv_for(OsStr::new("/usr/bin/oyst-cli"), true, true);
        let v: Vec<_> = v.iter().map(|s| s.to_str().unwrap()).collect();
        assert_eq!(v, [SYSTEMD_RUN, "--user", "--quiet", "--collect", "--wait", "--pipe", "--", "/usr/bin/oyst-cli"]);
        let v = argv_for(OsStr::new("xdg-open"), false, true);
        assert!(!v.iter().any(|s| s == "--wait"), "opening a file does not wait for the app");
        assert_eq!(v.last().unwrap(), "xdg-open");
    }
}
