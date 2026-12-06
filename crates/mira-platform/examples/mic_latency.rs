//! Prints when a click arrives on a microphone: `mic_latency CABLE Output`.
//! With `mira-sim`'s `mic clicks`, the difference between "click sent" and
//! "click heard" is the phone mic's delay through mirad to that mic.

fn main() {
    let want = std::env::args().skip(1).collect::<Vec<_>>().join(" ").to_lowercase();
    let (id, name) = mira_platform::pcm::inputs()
        .into_iter()
        .find(|(_, n)| n.to_lowercase().contains(&want))
        .expect("no such microphone");
    println!("listening on {name}");
    let mut quiet = 0usize;
    let (mut loudest, mut chunks) = (0u16, 0usize);
    let _c = mira_platform::pcm::capture_input(Some(&id), 48000, 1, move |b| {
        let peak = b.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).max().unwrap_or(0);
        loudest = loudest.max(peak);
        chunks += 1;
        if chunks % 50 == 0 {
            println!("level {loudest} ({} bytes/chunk)", b.len());
            loudest = 0;
        }
        if peak > 4000 {
            if quiet > 10 {
                let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
                println!("click heard {ms}");
            }
            quiet = 0;
        } else {
            quiet += 1;
        }
    })
    .expect("capture");
    std::thread::sleep(std::time::Duration::from_secs(u64::from(std::env::var("SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(30u32))));
}
