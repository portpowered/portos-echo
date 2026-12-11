//! `[audio]`: the reply lead, the call audio settings and the reply voice effect.
use super::{EXAMPLE, error};
use crate::BridgeConfig;

#[test]
fn audio_lead_defaults_boundaries_and_safe_errors() {
    for suffix in ["", "\n[audio]\n"] {
        assert_eq!(
            BridgeConfig::from_toml_str(&format!("{EXAMPLE}{suffix}"))
                .unwrap()
                .audio
                .reply_lead_ms,
            200
        );
    }
    for value in [20, 200, 65520] {
        let input = format!("{EXAMPLE}\n[audio]\nreply_lead_ms={value}\n");
        assert_eq!(BridgeConfig::from_toml_str(&input).unwrap().audio.reply_lead_ms, value);
    }
    for value in [
        "0",
        "1",
        "201",
        "65535",
        "65536",
        "-20",
        "1.0",
        "true",
        "'SYNTHETIC_VALUE'",
    ] {
        error(
            &format!("{EXAMPLE}\n[audio]\nreply_lead_ms={value}\n"),
            "audio.reply_lead_ms",
        );
    }
    error(&format!("{EXAMPLE}\n[audio]\nSYNTHETIC_VALUE=1\n"), "audio");
    error(
        &format!("{EXAMPLE}\n[audio]\nreply_lead_ms={{secret='SYNTHETIC_VALUE'}}\n"),
        "audio.reply_lead_ms.secret",
    );
}

#[test]
fn call_audio_settings_default_to_none_and_take_their_ranges() {
    let audio = |text: &str| BridgeConfig::from_toml_str(&format!("{EXAMPLE}{text}")).unwrap().audio;
    for text in [
        "",
        "
[audio]
",
    ] {
        assert_eq!(
            (audio(text).call_reply_volume, audio(text).call_asp_volume_index),
            (None, None)
        );
    }
    let set = audio(
        "
[audio]
call_reply_volume=0
call_asp_volume_index=100
",
    );
    assert_eq!((set.call_reply_volume, set.call_asp_volume_index), (Some(0), Some(100)));
    let refused: [(&str, &[&str]); 2] = [
        ("call_reply_volume", &["101", "256", "-1", "1.0", "'40'"]),
        ("call_asp_volume_index", &["0", "101", "-1", "true"]),
    ];
    for (key, values) in refused {
        for value in values {
            error(
                &format!(
                    "{EXAMPLE}
[audio]
{key}={value}
"
                ),
                &format!("audio.{key}"),
            );
        }
    }
}

#[test]
fn voice_effect_is_off_by_default_and_follows_its_semitones() {
    let audio = |text: &str| {
        BridgeConfig::from_toml_str(&format!("{EXAMPLE}\n[audio]\n{text}"))
            .unwrap()
            .audio
    };
    let voice = |text: &str| {
        let audio = audio(text);
        (
            audio.voice_pitch_semitones,
            audio.voice_formant_percent,
            audio.voice_presence_db,
        )
    };
    assert_eq!(voice(""), (0, 0, 17));
    // The formant lift defaults to 1.8% a semitone, rounded.
    assert_eq!(voice("voice_pitch_semitones=10\n"), (10, 18, 17));
    assert_eq!(voice("voice_pitch_semitones=12\n"), (12, 22, 17));
    assert_eq!(voice("voice_pitch_semitones=1\n"), (1, 2, 17));
    assert_eq!(
        voice("voice_pitch_semitones=12\nvoice_formant_percent=0\nvoice_presence_db=20\n"),
        (12, 0, 20)
    );
    assert_eq!(voice("voice_formant_percent=40\nvoice_presence_db=0\n"), (0, 40, 0));
    let refused: [(&str, &[&str]); 3] = [
        ("voice_pitch_semitones", &["13", "256", "-1", "1.5", "'12'"]),
        ("voice_formant_percent", &["41", "-1", "true"]),
        ("voice_presence_db", &["21", "-3", "17.0"]),
    ];
    for (key, values) in refused {
        for value in values {
            error(&format!("{EXAMPLE}\n[audio]\n{key}={value}\n"), &format!("audio.{key}"));
        }
    }
}
