//! PC quick actions from the phone: lock, display off/on.

use mira_proto::SystemCmd;
use tracing::warn;

/// The command line for [cmd] on this PC (first that exists wins).
pub fn commands(cmd: SystemCmd) -> Vec<Vec<&'static str>> {
    if cfg!(windows) {
        // SC_MONITORPOWER: 2 = off, -1 = on (any input also turns it on).
        const OFF: &str = r#"(Add-Type -MemberDefinition '[DllImport("user32.dll")]public static extern int SendMessage(int h,int m,int w,int l);' -Name M -PassThru)::SendMessage(-1,0x0112,0xF170,2)"#;
        const ON: &str = r#"(Add-Type -MemberDefinition '[DllImport("user32.dll")]public static extern int SendMessage(int h,int m,int w,int l);' -Name M -PassThru)::SendMessage(-1,0x0112,0xF170,-1)"#;
        return match cmd {
            SystemCmd::Lock => vec![vec!["rundll32.exe", "user32.dll,LockWorkStation"]],
            SystemCmd::DisplayOff => vec![vec!["powershell", "-NoProfile", "-Command", OFF]],
            SystemCmd::DisplayOn => vec![vec!["powershell", "-NoProfile", "-Command", ON]],
        };
    }
    let hypr = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
    match cmd {
        // The session's own locker (hypridle/xss-lock/DE) handles the lock signal.
        SystemCmd::Lock => vec![vec!["loginctl", "lock-session"]],
        SystemCmd::DisplayOff if hypr => vec![vec!["hyprctl", "dispatch", "dpms", "off"]],
        SystemCmd::DisplayOn if hypr => vec![vec!["hyprctl", "dispatch", "dpms", "on"]],
        SystemCmd::DisplayOff => vec![
            vec!["kscreen-doctor", "--dpms", "off"],
            vec!["xset", "dpms", "force", "off"],
        ],
        SystemCmd::DisplayOn => vec![
            vec!["kscreen-doctor", "--dpms", "on"],
            vec!["xset", "dpms", "force", "on"],
        ],
    }
}

pub fn run(cmd: SystemCmd) {
    tokio::spawn(async move {
        for argv in commands(cmd) {
            match tokio::process::Command::new(argv[0])
                .args(&argv[1..])
                .status()
                .await
            {
                Ok(s) if s.success() => return,
                Ok(s) => warn!(?cmd, ?argv, %s, "system action failed"),
                Err(_) => continue, // not installed: try the next
            }
        }
        warn!(?cmd, "no way to do this on this PC");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_a_command() {
        for c in [SystemCmd::Lock, SystemCmd::DisplayOff, SystemCmd::DisplayOn] {
            assert!(!commands(c).is_empty());
        }
    }

    #[test]
    fn wire_format() {
        let m: mira_proto::ClientMsg =
            serde_json::from_str(r#"{"System":{"cmd":"DisplayOff"}}"#).unwrap();
        assert_eq!(
            m,
            mira_proto::ClientMsg::System {
                cmd: SystemCmd::DisplayOff
            }
        );
    }
}
