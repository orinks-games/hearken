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
            pub(super) fn new() -> Result<Self, String> {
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
    // SAFETY: non-empty packet bounded to MAX_BYTES above.
    let n =
        unsafe { opus_packet_get_nb_samples(packet.as_ptr(), packet.len() as i32, RATE as i32) };
    if n != SAMPLES as i32 || packet[0] & 4 != 0 {
        return Err("Expected 20 ms of mono Opus".into());
    }
    Ok(())
}

impl Decoder {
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
