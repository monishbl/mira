//! Read-only check of the platform layer on this machine.
//!   cargo run -p mira-platform --example probe

#[tokio::main]
async fn main() {
    let mut s = mira_platform::stats::Sampler::new().expect("stats");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let st = s.sample();
    println!(
        "cpu {:.1}% ({} cores) temp {:?}C  mem {}/{} MiB  net rx {} B/s  disks {:?}",
        st.cpu_pct,
        st.per_core_pct.len(),
        st.cpu_temp_c,
        st.mem_used >> 20,
        st.mem_total >> 20,
        st.net_rx_bps,
        st.disks
            .iter()
            .map(|d| (&d.mount, d.used >> 30, d.total >> 30))
            .collect::<Vec<_>>()
    );

    match mira_platform::audio::Audio::start().await {
        Ok(a) => {
            let st = a.state().borrow().clone();
            for s in st.outputs.iter().chain(&st.inputs).chain(&st.apps) {
                println!(
                    "audio {:<70} vol {:>3.0}% mute {} default {}",
                    s.id,
                    s.volume * 100.0,
                    s.mute,
                    s.is_default
                );
            }
        }
        Err(e) => println!("audio error: {e}"),
    }

    match mira_platform::media::Media::start().await {
        Ok(m) => {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            println!("now playing: {:?}", m.now_playing().borrow().clone());
        }
        Err(e) => println!("media error: {e}"),
    }
}
