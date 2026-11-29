//! VoxelPort relay — India only. The region struct and the relay URL helpers are kept so existing
//! callers (web control, legacy import, custom addresses) do not break; the measuring and choice
//! logic was removed when the CLI became India-only.


#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub id: &'static str,
    pub label: &'static str,
    pub relay_urls: &'static [&'static str],
    pub status_urls: &'static [&'static str],
    pub host: &'static str,
}

pub const REGION: Region = Region {
    id: "in",
    label: "India",
    relay_urls: &["wss://direct.voxelport.in:26499", "wss://relay.voxelport.in"],
    status_urls: &["https://direct.voxelport.in:26499/api/status", "https://relay.voxelport.in/api/status"],
    host: "play.voxelport.in",
};

pub fn the_region() -> &'static Region { &REGION }
