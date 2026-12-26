//! All Opus pointers are uniquely owned and accessed only by &mut self.
use super::{Frame, RATE, SAMPLES};
use opusic_sys::*;
use std::ptr::NonNull;

const MAX_BYTES: usize = 1275;

macro_rules! state {
    ($name:ident, $ty:ty, $create:ident, $destroy:ident, $($arg:expr),*) => {
        pub(super) struct $name(NonNull<$ty>);
        // SAFETY: Opus state has no thread affinity and is never shared.
        unsafe impl Send for $name {}
        impl $name {
            fn allocate() -> Result<Self, String> {
                let mut error = 0;
                // SAFETY: supported rate, one channel, writable error code.
                let ptr = unsafe { $create(RATE as i32, 1, $($arg,)* &mut error) };
                NonNull::new(ptr).map(Self).ok_or_else(|| format!("Opus initialization failed ({error})"))
            }
        }
        impl Drop for $name {
            fn drop(&mut self) {
                // SAFETY: pointer came from the matching create and is destroyed once.
                unsafe { $destroy(self.0.as_ptr()) }
            }
        }
    };
}

state!(
    Encoder,
    OpusEncoder,
    opus_encoder_create,
    opus_encoder_destroy,
    OPUS_APPLICATION_VOIP
);
state!(
    Decoder,
    OpusDecoder,
    opus_decoder_create,
    opus_decoder_destroy,
);

impl Encoder {
    pub(super) fn new() -> Result<Self, String> {
        let state = Self::allocate()?;
        // SAFETY: SET_BITRATE takes one opus_int32. Keep Opus VBR enabled.
        let result =
            unsafe { opus_encoder_ctl(state.0.as_ptr(), OPUS_SET_BITRATE_REQUEST, 24_000i32) };
        if result != OPUS_OK {
            return Err(format!("Opus bitrate configuration failed ({result})"));
        }
        Ok(state)
    }

    pub(super) fn encode(&mut self, frame: &Frame) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0; MAX_BYTES];
        // SAFETY: lengths match the mono input and writable output buffers.
        let n = unsafe {
            opus_encode_float(
                self.0.as_ptr(),
                frame.as_ptr(),
                SAMPLES as i32,
                bytes.as_mut_ptr(),
                MAX_BYTES as i32,
            )
        };
        if n <= 0 {
            return Err(format!("Opus encode failed ({n})"));
        }
        bytes.truncate(n as usize);
        Ok(bytes)
    }
}

pub(super) fn validate(packet: &[u8]) -> Result<(), String> {
    if packet.is_empty() || packet.len() > MAX_BYTES {
        return Err("Invalid Opus packet size".into());
    }
    // Duration alone does not detect truncated multi-frame length fields.
    let mut sizes = [0i16; 48];
    // SAFETY: packet is bounded above, sizes has room for all 48 Opus
    // frames. The TOC, frame pointers and payload offset are optional.
    let count = unsafe {
        opus_packet_parse(
            packet.as_ptr(),
            packet.len() as i32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            sizes.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    if count < 1 {
        return Err("Malformed Opus packet".into());
    }
    // SAFETY: non-empty packet bounded to MAX_BYTES above.
    let n =
        unsafe { opus_packet_get_nb_samples(packet.as_ptr(), packet.len() as i32, RATE as i32) };
    if n != SAMPLES as i32 || packet[0] & 4 != 0 {
        return Err("Expected 20 ms of mono Opus".into());
    }
    Ok(())
}

impl Decoder {
    pub(super) fn new() -> Result<Self, String> {
        Self::allocate()
    }
    pub(super) fn decode(&mut self, packet: Option<&[u8]>) -> Result<Frame, String> {
        let mut frame = [0.; SAMPLES];
        let (data, len) = packet.map_or((std::ptr::null(), 0), |p| (p.as_ptr(), p.len() as i32));
        // SAFETY: data is a validated slice or null/0 for loss concealment.
        // The mono decoder writes at most SAMPLES values into frame.
        let n = unsafe {
            opus_decode_float(
                self.0.as_ptr(),
                data,
                len,
                frame.as_mut_ptr(),
                SAMPLES as i32,
                0,
            )
        };
        if n != SAMPLES as i32 {
            return Err(format!("Opus decode failed ({n})"));
        }
        Ok(frame)
    }
}

#[test]
fn configured_voip_bitrate() {
    let encoder = Encoder::new().unwrap();
    let mut bitrate = 0i32;
    // SAFETY: GET_BITRATE takes one writable opus_int32 pointer.
    let result = unsafe {
        opus_encoder_ctl(
            encoder.0.as_ptr(),
            OPUS_GET_BITRATE_REQUEST,
            &mut bitrate as *mut i32,
        )
    };
    assert_eq!(result, OPUS_OK);
    assert_eq!(bitrate, 24_000);
}
