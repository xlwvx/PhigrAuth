use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthBackend {
    Auto,
    Pam,
    Greetd,
}

/// Optional built-in compositor management.  When enabled and no
/// WAYLAND_DISPLAY is present, phigrauth starts the compositor itself and
/// re-executes as its client, so greetd only has to run phigrauth.
#[derive(Debug, Clone)]
pub struct CompositorConfig {
    pub enabled: bool,
    /// Command prefix that starts the compositor.  phigrauth appends its own
    /// executable path and arguments.
    pub command: Vec<String>,
    /// Commands run inside the compositor before the UI starts (for example
    /// `wlr-randr` mode setting).  Each entry is an argv array.
    pub display_commands: Vec<Vec<String>>,
    /// Milliseconds to wait after `display_commands` before showing the UI.
    pub display_delay_ms: u64,
}

impl Default for CompositorConfig {
    fn default() -> Self {
        CompositorConfig {
            enabled: true,
            command: vec!["cage".into(), "-s".into(), "--".into()],
            display_commands: Vec::new(),
            display_delay_ms: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub auth_backend: AuthBackend,
    pub pam_service: String,
    pub default_user: Option<String>,
    pub default_session: Option<String>,
    pub sessions_dirs: Vec<PathBuf>,
    pub poweroff: Vec<String>,
    pub reboot: Vec<String>,
    pub launch_session: bool,
    pub tty_shell_command: Option<Vec<String>>,
    pub compositor: CompositorConfig,
    /// Wait for the per-user systemd manager / D-Bus before starting a
    /// graphical session (default on).
    pub wait_for_systemd: bool,
    /// Optional file that receives the launched session's stdout/stderr.
    pub session_log: Option<PathBuf>,
    /// Explicit commands for sessions whose `.desktop` Exec is not usable
    /// directly, keyed by desktop id or session name (case-insensitive).
    pub session_commands: HashMap<String, Vec<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            auth_backend: AuthBackend::Auto,
            pam_service: "login".into(),
            default_user: None,
            default_session: None,
            sessions_dirs: default_sessions_dirs(),
            poweroff: vec!["systemctl".into(), "poweroff".into()],
            reboot: vec!["systemctl".into(), "reboot".into()],
            launch_session: true,
            tty_shell_command: None,
            compositor: CompositorConfig::default(),
            wait_for_systemd: true,
            session_log: None,
            session_commands: HashMap::new(),
        }
    }
}

impl Config {
    /// Look up a configured command override for a session.  Keys are matched
    /// against the desktop id, the display name and the .desktop Name.
    pub fn session_command(&self, session: &crate::sessions::Session) -> Option<Vec<String>> {
        if self.session_commands.is_empty() {
            return None;
        }
        let find = |key: &str| {
            self.session_commands
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
                .map(|(_, argv)| argv.clone())
                .filter(|argv| !argv.is_empty())
        };
        session
            .desktop_id
            .as_deref()
            .and_then(find)
            .or_else(|| find(session.display()))
            .or_else(|| find(&session.name))
    }
}

#[derive(Debug, Default, Deserialize)]
struct FileConfig {
    auth_backend: Option<String>,
    pam_service: Option<String>,
    default_user: Option<String>,
    default_session: Option<String>,
    sessions_dirs: Option<Vec<String>>,
    poweroff_command: Option<Vec<String>>,
    reboot_command: Option<Vec<String>>,
    launch_session: Option<bool>,
    tty_shell_command: Option<Vec<String>>,
    compositor: Option<FileCompositor>,
    wait_for_systemd: Option<bool>,
    session_log: Option<String>,
    session_commands: Option<HashMap<String, Vec<String>>>,
}

#[derive(Debug, Default, Deserialize)]
struct FileCompositor {
    enabled: Option<bool>,
    command: Option<Vec<String>>,
    display_commands: Option<Vec<Vec<String>>>,
    display_delay_ms: Option<u64>,
}

impl Config {
    /// Load the single system configuration file.  Missing file means the
    /// built-in defaults; a present but unreadable/invalid file is fatal.
    pub fn load() -> Result<Config, String> {
        Self::load_from(Path::new("/etc/phigrauth/config.toml"))
    }

    fn load_from(path: &Path) -> Result<Config, String> {
        let mut cfg = Config::default();
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(cfg),
            Err(e) => {
                return Err(format!("无法读取配置 {}: {e}", path.display()));
            }
        };
        match toml::from_str::<FileConfig>(&text) {
            Ok(fc) => {
                if let Some(v) = fc.auth_backend {
                    cfg.auth_backend = match v.to_ascii_lowercase().as_str() {
                        "auto" => AuthBackend::Auto,
                        "pam" => AuthBackend::Pam,
                        "greetd" => AuthBackend::Greetd,
                        other => {
                            eprintln!("phigrauth: unknown auth_backend {other:?}, using auto");
                            AuthBackend::Auto
                        }
                    };
                }
                if let Some(v) = fc.pam_service {
                    cfg.pam_service = v;
                }
                cfg.default_user = fc.default_user.filter(|s| !s.is_empty());
                cfg.default_session = fc.default_session.filter(|s| !s.is_empty());
                if let Some(dirs) = fc.sessions_dirs {
                    cfg.sessions_dirs = dirs.into_iter().map(PathBuf::from).collect();
                }
                if let Some(cmd) = fc.poweroff_command {
                    if !cmd.is_empty() {
                        cfg.poweroff = cmd;
                    }
                }
                if let Some(cmd) = fc.reboot_command {
                    if !cmd.is_empty() {
                        cfg.reboot = cmd;
                    }
                }
                if let Some(v) = fc.launch_session {
                    cfg.launch_session = v;
                }
                cfg.tty_shell_command = fc.tty_shell_command.filter(|v| !v.is_empty());
                if let Some(c) = fc.compositor {
                    if let Some(v) = c.enabled {
                        cfg.compositor.enabled = v;
                    }
                    if let Some(cmd) = c.command.filter(|cmd| !cmd.is_empty()) {
                        cfg.compositor.command = cmd;
                    }
                    if let Some(cmds) = c.display_commands {
                        cfg.compositor.display_commands =
                            cmds.into_iter().filter(|cmd| !cmd.is_empty()).collect();
                    }
                    if let Some(ms) = c.display_delay_ms {
                        cfg.compositor.display_delay_ms = ms;
                    }
                }
                if let Some(v) = fc.wait_for_systemd {
                    cfg.wait_for_systemd = v;
                }
                cfg.session_log = fc.session_log.filter(|s| !s.is_empty()).map(PathBuf::from);
                if let Some(map) = fc.session_commands {
                    cfg.session_commands = map
                        .into_iter()
                        .filter(|(key, argv)| !key.is_empty() && !argv.is_empty())
                        .collect();
                }
            }
            Err(e) => {
                return Err(format!("无法解析配置 {}: {e}", path.display()));
            }
        }
        Ok(cfg)
    }
}

fn default_sessions_dirs() -> Vec<PathBuf> {
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    let mut out = Vec::new();
    for base in data_dirs.split(':').filter(|s| !s.is_empty()) {
        let base = PathBuf::from(base);
        out.push(base.join("wayland-sessions"));
        out.push(base.join("xsessions"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config(contents: Option<&str>) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "phigrauth-config-test-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        if let Some(contents) = contents {
            std::fs::write(&path, contents).unwrap();
        }
        path
    }

    #[test]
    fn missing_file_uses_builtin_defaults() {
        let path = temp_config(None);
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.pam_service, "login");
        assert!(cfg.launch_session);
        assert!(!path.exists());
    }

    #[test]
    fn compositor_section_is_parsed() {
        let path = temp_config(Some(
            "[compositor]\nenabled = true\ncommand = [\"cage\", \"-s\", \"--\"]\n\
             display_delay_ms = 2000\n\
             display_commands = [[\"wlr-randr\", \"--output\", \"DP-1\", \"--mode\", \"2560x1440@320Hz\"]]\n",
        ));
        let cfg = Config::load_from(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(cfg.compositor.enabled);
        assert_eq!(cfg.compositor.command, vec!["cage", "-s", "--"]);
        assert_eq!(cfg.compositor.display_delay_ms, 2000);
        assert_eq!(cfg.compositor.display_commands.len(), 1);
        assert_eq!(cfg.compositor.display_commands[0][0], "wlr-randr");
    }

    #[test]
    fn compositor_can_be_disabled() {
        let path = temp_config(Some("[compositor]\nenabled = false\n"));
        let cfg = Config::load_from(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(!cfg.compositor.enabled);
    }

    #[test]
    fn session_commands_are_matched_by_desktop_id() {
        let path = temp_config(Some(
            "[session_commands]\nniri = [\"/usr/bin/niri\", \"--session\"]\n",
        ));
        let cfg = Config::load_from(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let session = crate::sessions::Session {
            name: "Niri".into(),
            exec: "niri-session".into(),
            kind: crate::sessions::SessionKind::Wayland,
            desktop_names: Some("niri".into()),
            desktop_id: Some("niri".into()),
        };
        assert_eq!(
            cfg.session_command(&session),
            Some(vec!["/usr/bin/niri".to_string(), "--session".to_string()])
        );
    }

    #[test]
    fn wait_for_systemd_can_be_disabled() {
        let path = temp_config(Some("wait_for_systemd = false\n"));
        let cfg = Config::load_from(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(!cfg.wait_for_systemd);
    }

    #[test]
    fn wait_for_systemd_defaults_to_enabled() {
        let path = temp_config(None);
        let cfg = Config::load_from(&path).unwrap();
        assert!(cfg.wait_for_systemd);
    }

    #[test]
    fn session_log_is_parsed() {
        let path = temp_config(Some("session_log = \"/tmp/pg.log\"\n"));
        let cfg = Config::load_from(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(cfg.session_log, Some(PathBuf::from("/tmp/pg.log")));
    }

    #[test]
    fn sessions_without_override_get_none() {
        let cfg = Config::default();
        let session = crate::sessions::Session {
            name: "niri".into(),
            exec: "niri-session".into(),
            kind: crate::sessions::SessionKind::Wayland,
            desktop_names: Some("niri".into()),
            desktop_id: Some("niri".into()),
        };
        assert_eq!(cfg.session_command(&session), None);
    }

    #[test]
    fn present_but_invalid_file_is_fatal() {
        let path = temp_config(Some("pam_service = ["));
        let result = Config::load_from(&path);
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
    }
}
