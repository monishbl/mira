//! Prints this PC's Wi-Fi, Bluetooth, busiest apps and listening programs.
//! Changes nothing. `cargo run -p mira-platform --example radios`

use mira_platform::{procs, radios};

#[tokio::main]
async fn main() {
    let t = std::time::Instant::now();
    match radios::wifi(false).await {
        Some(w) => println!("wifi: on {} · wired {} · {} networks, {} saved, {} in use ({:?})", w.on, w.wired, w.networks.len(), w.networks.iter().filter(|n| n.saved).count(), w.networks.iter().filter(|n| n.active).count(), t.elapsed()),
        None => println!("wifi: none"),
    }
    match radios::bluetooth().await {
        Some(b) => println!("bluetooth: on {} · {} paired, {} connected", b.on, b.devices.len(), b.devices.iter().filter(|d| d.connected).count()),
        None => println!("bluetooth: none"),
    }
    let mut a = procs::Apps::default();
    a.sample();
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let t = std::time::Instant::now();
    let l = a.sample();
    println!("apps ({:?}):", t.elapsed());
    l.iter().take(5).for_each(|a| println!("  {} ×{} {:.1} % {} MB", a.name, a.count, a.cpu, a.memory >> 20));
    let t = std::time::Instant::now();
    let (all, ports) = (procs::all(), procs::listening());
    println!("{} processes, {} listening ({:?})", all.len(), ports.len(), t.elapsed());
}
