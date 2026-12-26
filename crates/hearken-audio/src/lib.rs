//! Sound for audio games: a pool of positioned sounds, buses and live voices over any audio library.
//!
//! Hearken manages audio as a handle-and-pool model. The engine positions sounds in 3D space using
//! the listener's heading (degrees clockwise from north, NVGT convention) and provides per-sound
//! and per-bus controls (gain, pan, pitch, low-pass filter cutoff). A backend — Kira, FMOD, or
//! your own — plays them over speakers or a headset.

mod acoustic;
mod backend;
mod clips;
#[cfg(feature = "kira")]
mod decode;
mod feed;
mod headphones;
#[cfg(feature = "kira")]
mod kira;
mod open;
mod pool;
mod recording;
mod silent;
mod slots;
mod spatial;
pub mod take;
mod types;
mod voicing;

#[cfg(feature = "kira")]
pub use self::kira::{
    output_wakes, set_output_suspended, wake_output, DeviceBackend, DeviceError, GainCurve,
    KiraBackend, PanLaw,
};
pub use acoustic::{
    AcousticDsp, AcousticGain, AcousticSettings, AcousticVoice, ObstacleSense, ReverbSend,
    RoomReverbDsp,
};
#[cfg(feature = "hrtf")]
pub use acoustic::{HrtfSet, HrtfSource, BUILTIN_SOFA};
pub use backend::{Backend, BackendError, Channel, Source};
pub use clips::{
    discover_clips, discover_clips_from, game_dirs, ClipSource, Discovered, LayeredClips,
    LooseClips, MadeClips, MemoryClips, PackedClips, DAMAGED_PACK_NOTICE,
};
#[cfg(feature = "kira")]
pub use decode::{probe_clip, ClipInfo};
pub use feed::{Feed, FeedRead};
pub use headphones::{HeadphoneDsp, HeadphoneSource};
/// The acoustic model the acoustic path renders: scenes, materials and
/// queries.
pub use hearken_acoustics as acoustics;
pub use open::{NO_SOUND_NOTICE, SHUTDOWN_WAIT};
pub use pool::{Audio, Fades, Heard, LiveSound, PlayError, Sound};
pub use recording::{Call, Recorder, RecordingBackend};
pub use silent::SilentBackend;
pub use spatial::{place, Placement, SpatialConfig};
pub use take::{Take, TakeEvent, TakeState};
pub use types::{Bus, Listener, LoopRegion, Mix, Ramps, Start, Vec3};
pub use voicing::{CabSpeakers, CabSpeakersDsp, CabSpeakersParams, CabTone, Insert, Reflection};
