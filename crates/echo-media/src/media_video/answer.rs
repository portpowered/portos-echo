//! What the remote's answer says about the offered video section.
use crate::Error;
use rtc::sdp::description::{common::Attribute, media::MediaDescription};
use webrtc::peer_connection::RTCSessionDescription;

/// The payload type the answer takes H.264 with, `None` when it rejects the
/// video, and the answer to apply. webrtc-rs refuses a whole answer over a
/// rejected section that names codecs it does not describe or no `mid`, so
/// a rejected section is cut down to what it does accept.
pub(crate) fn read(answer: RTCSessionDescription) -> Result<(Option<u8>, RTCSessionDescription), Error> {
    let mut parsed = answer.unmarshal().map_err(|_| Error::InvalidSdp)?;
    let sections = &mut parsed.media_descriptions;
    let Some(index) = sections.iter().position(|section| section.media_name.media == "video") else {
        return Ok((None, answer));
    };
    let video = &mut sections[index];
    if video.media_name.port.value != 0 {
        return Ok((payload_type(video), answer));
    }
    let mid = video.attributes.iter().find(|a| a.key == "mid").cloned();
    video.media_name.formats = vec!["0".into()];
    // The offer numbers its sections in order.
    video.attributes = vec![
        mid.unwrap_or_else(|| Attribute::new("mid".into(), Some(index.to_string()))),
        Attribute::new("inactive".into(), None),
    ];
    let answer = RTCSessionDescription::answer(parsed.marshal()).map_err(|_| Error::InvalidSdp)?;
    Ok((None, answer))
}

fn payload_type(video: &MediaDescription) -> Option<u8> {
    // The remote must receive; without a direction it does both.
    if video
        .attributes
        .iter()
        .any(|a| a.key == "inactive" || a.key == "sendonly")
    {
        return None;
    }
    video.media_name.formats.iter().find_map(|format| {
        let described = video.attributes.iter().filter(|a| a.key == "rtpmap");
        let mut maps = described.filter_map(|a| a.value.as_deref()?.split_once(' '));
        let h264 = maps.any(|(payload, codec)| payload == format && codec.eq_ignore_ascii_case("H264/90000"));
        h264.then(|| format.parse().ok()).flatten()
    })
}
