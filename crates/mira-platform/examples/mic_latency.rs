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
    let (mut loudest, mut chunks, mut gaps) = (0u16, 0usize, 0usize);
    let _c = mira_platform::pcm::capture_input(Some(&id), 48000, 1, move |b| {
        let peak = b.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).max().unwrap_or(0);
        loudest = loudest.max(peak);
        chunks += 1;
        // With a steady tone (`mic on`): quiet chunks are dropouts.
        if peak < 2000 {
            gaps += 1;
        }
        if chunks % 50 == 0 {
            println!("level {loudest} gaps {gaps}/50 ({} bytes/chunk)", b.len());
            loudest = 0;
            gaps = 0;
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
    // SELF=1: play the clicks here too, straight into CABLE Input (the
    // same player mirad uses), to time the PC side alone.
    if std::env::var("SELF").is_ok() {
        let play = mira_platform::pcm::play_to("CABLE Input", 48000, 1).expect("play");
        println!("playing into {}", play.device);
        let start = std::time::Instant::now();
        for n in 1u64.. {
            if start.elapsed().as_secs() > 20 {
                break;
            }
            let loud = n % 50 == 0;
            if loud {
                let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
                println!("click sent {ms}");
            }
            let mut pkt = Vec::with_capacity(1920);
            for i in 0..960 {
                let v = if loud { ((i as f32 * 0.0577).sin() * 16000.0) as i16 } else { 0 };
                pkt.extend_from_slice(&v.to_le_bytes());
            }
            play.push(pkt);
            std::thread::sleep(std::time::Duration::from_millis(20).saturating_sub(std::time::Duration::from_micros(0)));
        }
        return;
    }
    std::thread::sleep(std::time::Duration::from_secs(u64::from(std::env::var("SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(30u32))));
}
