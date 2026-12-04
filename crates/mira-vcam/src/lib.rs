//! "Mira Phone Camera" for Windows 11: a Media Foundation media source that
//! the Windows Camera Frame Server loads when an app opens the virtual
//! camera mirad created with `MFCreateVirtualCamera`.
//!
//! mirad decodes the phone's H.264 and writes NV12 frames into a shared
//! memory section ([`MAPPING`]); this source hands the newest one out on
//! every sample request. The section is created here, not by mirad: the
//! Frame Server runs as LocalService, which may create `Global\` objects
//! (a normal user can't), and grants the signed-in user write access.
//!
//! The layout below is duplicated in
//! `crates/mira-platform/src/windows/vcam.rs` (mirad doesn't link this
//! crate): change both together, and bump [`MAGIC`].

/// The COM class the Frame Server creates (an `IMFActivate` for the source).
pub const CLSID: u128 = 0x5ef0cf6c_c484_469e_a12d_9c286d8797e6;
/// [`CLSID`] as `MFCreateVirtualCamera` and the registry spell it.
pub const CLSID_STR: &str = "{5EF0CF6C-C484-469E-A12D-9C286D8797E6}";
/// The frame section's name.
pub const MAPPING: &str = "Global\\MiraPhoneCamera";
/// The one format offered: NV12, 1280x720, 30 fps. mirad letterboxes the
/// phone's picture into it.
pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;
pub const FPS: u32 = 30;
/// "MVC1": header written, frames are [`WIDTH`]x[`HEIGHT`] NV12.
pub const MAGIC: u32 = u32::from_le_bytes(*b"MVC1");
/// Header: magic u32 @0, width u32 @4, height u32 @8, seq u64 @16 (odd
/// while a frame is being written), frame time u64 @24 (Unix ms).
pub const HEADER: usize = 64;
pub const OFF_MAGIC: usize = 0;
pub const OFF_WIDTH: usize = 4;
pub const OFF_HEIGHT: usize = 8;
pub const OFF_SEQ: usize = 16;
pub const OFF_TIME: usize = 24;
pub const FRAME: usize = (WIDTH * HEIGHT * 3 / 2) as usize;
pub const SIZE: usize = HEADER + FRAME;
/// A frame older than this is stale (the phone stopped): show the idle picture.
pub const STALE_MS: u64 = 2000;

#[cfg(windows)]
mod win;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        assert_eq!(FRAME, 1280 * 720 + 1280 * 360);
        assert!(OFF_TIME + 8 <= HEADER);
        assert_eq!(OFF_SEQ % 8, 0);
        assert_eq!(format!("{{{:08X}-{:04X}-{:04X}-{:04X}-{:012X}}}", CLSID >> 96, (CLSID >> 80) & 0xffff, (CLSID >> 64) & 0xffff, (CLSID >> 48) & 0xffff, CLSID & 0xffff_ffff_ffff), CLSID_STR);
    }
}
