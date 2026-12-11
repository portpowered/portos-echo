//! The Wyoming PCM shape the voice owner exchanges with the Echo.
use echo_link::PcmFormat;

#[must_use]
pub fn format(rate: u32) -> PcmFormat {
    PcmFormat {
        rate,
        width: 2,
        channels: 1,
    }
}
