//! The ten faces `show_emotion` always had, as definitions compiled into the
//! bridge. A saved emote of the same name overrides one; removing it brings
//! the built-in back. Rotations follow the table in docs/emotes.md: arms at
//! her sides are `leftUpperArm` z −70 and `rightUpperArm` z +70.
use super::format::Emote;
use std::sync::LazyLock;

/// The built-in names, in the order `show_emotion` always listed them.
pub const NAMES: [&str; 10] = [
    "happy",
    "sad",
    "angry",
    "surprised",
    "laughing",
    "love",
    "confused",
    "sleepy",
    "wink",
    "thinking",
];

const DEFINITIONS: [&str; 10] = [
    r#"{"format":1,"name":"happy","description":"A bright smile with a little bounce of the head: good news, thanks, a pleasant answer.","duration_ms":2000,"keyframes":[
        {"t_ms":0},
        {"t_ms":400,"ease":"out","bones":{"head":[-4,0,-6],"chest":[-4,0,0]},"expressions":{"happy":1}},
        {"t_ms":1000,"bones":{"head":[-2,0,6]}},
        {"t_ms":1600,"bones":{"head":[-4,0,-4]}},
        {"t_ms":2000,"bones":{"head":[-2,0,0],"chest":[-2,0,0]},"expressions":{"happy":0.9}}]}"#,
    r#"{"format":1,"name":"sad","description":"Head and gaze drop, a slow slump: bad news, sympathy, an apology.","duration_ms":2400,"keyframes":[
        {"t_ms":0},
        {"t_ms":800,"ease":"out","bones":{"head":[18,0,6],"neck":[6,0,0],"spine":[6,0,0]},"expressions":{"sad":0.9},"look":{"yaw":0,"pitch":-15}},
        {"t_ms":2400,"bones":{"head":[20,0,8],"neck":[6,0,0],"spine":[8,0,0]},"expressions":{"sad":1},"look":{"yaw":0,"pitch":-18}}]}"#,
    r#"{"format":1,"name":"angry","description":"Fists clenched at her sides and a shake of the head: mock anger when teased.","duration_ms":1800,"keyframes":[
        {"t_ms":0},
        {"t_ms":300,"ease":"out","bones":{"head":[8,0,0],"chest":[6,0,0],"leftUpperArm":[0,0,-65],"rightUpperArm":[0,0,65],"leftLowerArm":[0,-30,0],"rightLowerArm":[0,30,0]},"expressions":{"angry":1},"hands":{"left":"fist","right":"fist"}},
        {"t_ms":600,"bones":{"head":[6,10,0]}},
        {"t_ms":900,"bones":{"head":[6,-10,0]}},
        {"t_ms":1200,"bones":{"head":[6,6,0]}},
        {"t_ms":1800,"bones":{"head":[8,0,0]},"expressions":{"angry":1}}]}"#,
    r#"{"format":1,"name":"surprised","description":"Leans back with open hands raised and wide eyes: a surprise, an unexpected fact.","duration_ms":1500,"keyframes":[
        {"t_ms":0},
        {"t_ms":250,"ease":"out","bones":{"head":[-10,0,0],"spine":[-6,0,0],"leftUpperArm":[0,-30,-45],"rightUpperArm":[0,30,45],"leftLowerArm":[0,-90,0],"rightLowerArm":[0,90,0]},"expressions":{"surprised":1},"hands":{"left":"open","right":"open"}},
        {"t_ms":1500,"bones":{"head":[-6,0,0],"spine":[-4,0,0]},"expressions":{"surprised":0.8}}]}"#,
    r#"{"format":1,"name":"laughing","description":"Head thrown back, shoulders bouncing with laughter: a joke that lands.","duration_ms":1600,"loop":true,"keyframes":[
        {"t_ms":0,"bones":{"head":[-8,0,0],"chest":[-4,0,0]},"expressions":{"happy":1,"aa":0.4}},
        {"t_ms":400,"ease":"out","bones":{"head":[-14,0,4],"chest":[-7,0,0]},"expressions":{"aa":0.7}},
        {"t_ms":800,"bones":{"head":[-4,0,-4],"chest":[-2,0,0]},"expressions":{"aa":0.3}},
        {"t_ms":1200,"ease":"out","bones":{"head":[-14,0,4],"chest":[-7,0,0]},"expressions":{"aa":0.7}},
        {"t_ms":1600,"bones":{"head":[-8,0,0],"chest":[-4,0,0]},"expressions":{"happy":1,"aa":0.4}}]}"#,
    r#"{"format":1,"name":"love","description":"Hands drawn to her chest, head tilted with a soft smile: affection, a kind word.","duration_ms":2200,"keyframes":[
        {"t_ms":0},
        {"t_ms":600,"ease":"out","bones":{"head":[4,0,10],"leftUpperArm":[0,-40,-55],"rightUpperArm":[0,40,55],"leftLowerArm":[0,-110,0],"rightLowerArm":[0,110,0]},"expressions":{"happy":0.8,"relaxed":0.5},"hands":{"left":"open","right":"open"}},
        {"t_ms":1400,"bones":{"head":[4,0,-6]}},
        {"t_ms":2200,"bones":{"head":[4,0,8]},"expressions":{"happy":0.8,"relaxed":0.6}}]}"#,
    r#"{"format":1,"name":"confused","description":"Head tilting one way then the other, eyes searching: a puzzling question.","duration_ms":2400,"keyframes":[
        {"t_ms":0},
        {"t_ms":500,"ease":"out","bones":{"head":[0,6,14]},"expressions":{"surprised":0.25},"look":{"yaw":15,"pitch":10}},
        {"t_ms":1400,"bones":{"head":[0,-6,-10]},"look":{"yaw":-15,"pitch":8}},
        {"t_ms":2400,"bones":{"head":[0,4,12]},"expressions":{"surprised":0.2},"look":{"yaw":10,"pitch":10}}]}"#,
    r#"{"format":1,"name":"sleepy","description":"A yawn, then heavy eyes and a drooping head: goodnight, a late hour.","duration_ms":3000,"keyframes":[
        {"t_ms":0},
        {"t_ms":600,"ease":"out","bones":{"head":[-10,0,0]},"expressions":{"ou":0.8,"relaxed":0.5,"blink":0.4}},
        {"t_ms":1400,"ease":"in","bones":{"head":[22,0,6],"neck":[6,0,0]},"expressions":{"ou":0,"relaxed":0.8,"blink":0.8}},
        {"t_ms":2200,"bones":{"head":[12,0,4]},"expressions":{"blink":0.6}},
        {"t_ms":3000,"bones":{"head":[24,0,6],"neck":[8,0,0]},"expressions":{"relaxed":0.8,"blink":0.9}}]}"#,
    r#"{"format":1,"name":"wink","description":"A quick wink of her right eye with a tilt and a smile: a joke, a secret.","duration_ms":1200,"keyframes":[
        {"t_ms":0},
        {"t_ms":200,"ease":"out","bones":{"head":[0,0,8]},"expressions":{"blinkRight":1,"happy":0.7}},
        {"t_ms":700,"expressions":{"blinkRight":1}},
        {"t_ms":1000,"ease":"in","bones":{"head":[0,0,4]},"expressions":{"blinkRight":0,"happy":0.6}},
        {"t_ms":1200,"bones":{"head":[0,0,4]},"expressions":{"happy":0.5}}]}"#,
    r#"{"format":1,"name":"thinking","description":"Hand to her chin, eyes up and to the side: weighing a question.","duration_ms":2600,"keyframes":[
        {"t_ms":0},
        {"t_ms":600,"ease":"out","bones":{"head":[-4,6,-6],"rightUpperArm":[0,40,60],"rightLowerArm":[0,130,0],"rightHand":[0,0,-20]},"look":{"yaw":20,"pitch":15},"hands":{"right":"relaxed"}},
        {"t_ms":1600,"bones":{"head":[-6,10,-8]},"look":{"yaw":25,"pitch":18}},
        {"t_ms":2600,"bones":{"head":[-4,6,-6]},"look":{"yaw":20,"pitch":15}}]}"#,
];

static BUILTINS: LazyLock<Vec<Emote>> = LazyLock::new(|| {
    DEFINITIONS
        .iter()
        .filter_map(|text| serde_json::from_str(text).ok())
        .filter_map(|value| Emote::parse(&value).ok())
        .collect()
});

/// Every built-in definition, in [`NAMES`] order.
pub(crate) fn all() -> &'static [Emote] {
    &BUILTINS
}

/// The built-in definition of `name`, if it is one.
pub(crate) fn named(name: &str) -> Option<&'static Emote> {
    all().iter().find(|emote| emote.name() == name)
}
