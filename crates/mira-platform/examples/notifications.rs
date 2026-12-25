//! Prints this PC's notifications as Mira sees them, and dismisses those
//! titled "Dismiss me". `cargo run -p mira-platform --example notifications [seconds]`

use mira_platform::notify::{self, Seen};

#[tokio::main]
async fn main() {
    let secs = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(20);
    let mut rx = notify::watch();
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut bye = None;
    while let Ok(Some(s)) = tokio::time::timeout_at(end, rx.recv()).await {
        println!("{s:?}");
        match s {
            Seen::Posted { call, note, .. } if note.title == "Dismiss me" => bye = Some(call),
            Seen::Shown { call, id } if bye == Some(call) => println!("dismissing {id}: {:?}", notify::close(id).await),
            _ => {}
        }
    }
    println!("allowed here: {:?}", notify::reach().await);
}
