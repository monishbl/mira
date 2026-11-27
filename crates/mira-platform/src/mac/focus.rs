use super::osascript;
use mira_proto::FocusInfo;
use std::time::Duration;
use tokio::sync::watch;

/// Polls the frontmost app once a second.
pub async fn run(tx: watch::Sender<Option<FocusInfo>>) {
    const SCRIPT: &str = r#"tell application "System Events" to get name of first application process whose frontmost is true"#;
    while !tx.is_closed() {
        let info = osascript(SCRIPT)
            .await
            .ok()
            .filter(|s| !s.is_empty())
            .map(|app| FocusInfo {
                app: app.to_lowercase(),
                title: String::new(),
            });
        tx.send_if_modified(|c| {
            let changed = *c != info;
            *c = info;
            changed
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
