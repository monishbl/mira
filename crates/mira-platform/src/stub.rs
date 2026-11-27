//! Placeholders for platforms without a backend yet.

use crate::{PlatformError, Result};
use mira_proto::{MediaCmd, NowPlaying};
use tokio::sync::watch;

pub struct NoMedia;

impl NoMedia {
    pub async fn start() -> Result<Self> {
        Err(PlatformError::Unsupported("now playing on this OS"))
    }
    pub fn now_playing(&self) -> watch::Receiver<Option<NowPlaying>> {
        watch::channel(None).1
    }
    pub async fn control(&self, _cmd: MediaCmd) -> Result<()> {
        Err(PlatformError::Unsupported("media control on this OS"))
    }
}
