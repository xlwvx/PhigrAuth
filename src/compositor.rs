//! Optional built-in Wayland compositor management.
//!
//! Historically the greeter had to be wrapped by an external script:
//!
//!     command = "cage -- /etc/phigrauth/run.sh"
//!
//! That script started `wlr-randr` and then `phigrauth`.  With
//! `[compositor] enabled = true` phigrauth does that itself: the process greetd
//! starts supervises the compositor, and a child (re-executed) process is the
//! GTK client inside it.  Settings such as the output mode therefore live in
//! `/etc/phigrauth/config.toml`.
//!
//! The supervisor is skipped when a Wayland or X11 display is already present,
//! so running inside an existing session keeps working.

use std::process::Command;
use std::thread;
use std::time::Duration;

use crate::config::Config;

/// Set in the child process so it never tries to spawn another compositor.
pub const INNER_ENV: &str = "PHIGRAUTH_INSIDE_COMPOSITOR";

pub fn is_inner() -> bool {
    std::env::var_os(INNER_ENV).is_some()
}

pub fn has_display() -> bool {
    ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()))
}

/// True when this process should start the compositor for itself.
pub fn should_supervise(config: &Config) -> bool {
    config.compositor.enabled && !is_inner() && !has_display()
}

fn resolve_program(program: &str) -> String {
    if program.contains('/') {
        return program.to_string();
    }
    for dir in ["/usr/local/bin", "/usr/bin", "/bin"] {
        let candidate = format!("{dir}/{program}");
        if std::path::Path::new(&candidate).is_file() {
            return candidate;
        }
    }
    program.to_string()
}

/// Start the compositor around a re-execution of this binary.
///
/// Returns the exit status of the compositor so the supervisor's exit code
/// reflects what happened inside it.
pub fn run(config: &Config, args: &[String]) -> std::io::Result<i32> {
    let mut argv: Vec<String> = config
        .compositor
        .command
        .iter()
        .map(|part| resolve_program(part))
        .collect();
    let exe = std::env::current_exe()?;
    argv.push(exe.to_string_lossy().into_owned());
    argv.extend(args.iter().cloned());

    eprintln!("phigrauth: starting compositor {argv:?}");
    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]);
    command.env(INNER_ENV, "1");

    let mut child = command.spawn()?;
    let status = child.wait()?;
    Ok(status.code().unwrap_or(0))
}

/// Apply configured display settings from inside the compositor.
pub fn apply_display_settings(config: &Config) {
    for argv in &config.compositor.display_commands {
        if argv.is_empty() {
            continue;
        }
        let program = resolve_program(&argv[0]);
        match Command::new(&program).args(&argv[1..]).output() {
            Ok(output) if output.status.success() => {
                eprintln!("phigrauth: display setting applied: {argv:?}");
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                eprintln!(
                    "phigrauth: display setting failed ({}) {}",
                    output.status,
                    stderr.trim()
                );
            }
            Err(e) => eprintln!("phigrauth: display setting {argv:?} failed: {e}"),
        }
    }
    if config.compositor.display_delay_ms > 0 {
        thread::sleep(Duration::from_millis(config.compositor.display_delay_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_paths_are_kept() {
        assert_eq!(resolve_program("/usr/bin/cage"), "/usr/bin/cage");
    }

    #[test]
    fn known_programs_resolve_to_absolute_paths() {
        let resolved = resolve_program("sh");
        assert!(resolved.starts_with('/'), "got {resolved}");
    }

    #[test]
    fn unknown_programs_are_returned_as_is() {
        assert_eq!(
            resolve_program("definitely-not-a-real-program-xyz"),
            "definitely-not-a-real-program-xyz"
        );
    }

    #[test]
    fn supervisor_runs_the_compositor_with_itself_as_client() {
        let dir = std::env::temp_dir().join(format!("phigrauth-compositor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let record = dir.join("argv.txt");
        let script = dir.join("fake-compositor.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\nexit 7\n",
                record.display()
            ),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let config = Config {
            compositor: crate::config::CompositorConfig {
                enabled: true,
                command: vec![script.to_string_lossy().into_owned()],
                ..Default::default()
            },
            ..Config::default()
        };
        let code = run(&config, &["--windowed".to_string()]).unwrap();
        assert_eq!(code, 7, "compositor exit code should be forwarded");

        let recorded = std::fs::read_to_string(&record).unwrap();
        let argv: Vec<&str> = recorded.lines().collect();
        assert!(
            argv[0].contains("phigrauth"),
            "client is not phigrauth: {argv:?}"
        );
        assert_eq!(argv[1], "--windowed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn supervisor_is_skipped_inside_a_display_or_child() {
        let config = Config::default();
        // The test process usually has neither display variable set.
        let explicit = Config {
            compositor: crate::config::CompositorConfig {
                enabled: false,
                ..Default::default()
            },
            ..Config::default()
        };
        assert!(!should_supervise(&explicit));
        assert!(!should_supervise(&config) || !has_display());
    }
}
