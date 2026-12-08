//! The ten faces `show_emotion` always had, as definitions compiled into the
//! bridge. A saved emote of the same name overrides one; removing it brings
//! the built-in back. Rotations follow the table in docs/emotes.md: arms at
//! her sides are `leftUpperArm` z −70 and `rightUpperArm` z +70. The poses
//! were checked on a real model in the bust framing, so hands come up to the
//! chest to stay in view.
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

pub(super) const DEFINITIONS: [&str; 10] = [
    r#"{"format":1,"name":"happy","description":"A bright smile, chin up and a small bounce: glad, pleased.","duration_ms":1200,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"head":[-6,0,-6],"spine":[-4,0,0]},"expressions":{"happy":0.9}},
        {"t_ms":700,"bones":{"head":[-2,0,-3],"spine":[-1,0,0]}},
        {"t_ms":1200,"bones":{"head":[-4,0,-5],"spine":[-2,0,0]},"expressions":{"happy":0.8}}]}"#,
    r#"{"format":1,"name":"sad","description":"Head and shoulders drop, eyes down: sorry, disappointed.","duration_ms":1600,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":700,"bones":{"head":[16,0,6],"neck":[6,0,0],"chest":[6,0,0],"leftUpperArm":[0,0,-78],"rightUpperArm":[0,0,78],"leftLowerArm":[0,0,0],"rightLowerArm":[0,0,0]},"expressions":{"sad":0.9},"look":{"yaw":0,"pitch":-10}},
        {"t_ms":1600,"bones":{"head":[18,0,7],"neck":[6,0,0],"chest":[7,0,0],"leftUpperArm":[0,0,-78],"rightUpperArm":[0,0,78],"leftLowerArm":[0,0,0],"rightLowerArm":[0,0,0]},"expressions":{"sad":0.85},"look":{"yaw":0,"pitch":-12}}]}"#,
    r#"{"format":1,"name":"angry","description":"Fists up at the chest, head lowered, a glare: cross, annoyed.","duration_ms":1000,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":300,"ease":"out","bones":{"head":[8,0,0],"chest":[4,0,0],"leftUpperArm":[0,-50,-60],"rightUpperArm":[0,50,60],"leftLowerArm":[0,-110,0],"rightLowerArm":[0,110,0]},"expressions":{"angry":0.9},"hands":{"left":"fist","right":"fist"}},
        {"t_ms":1000,"bones":{"head":[6,0,0],"chest":[3,0,0],"leftUpperArm":[0,-50,-60],"rightUpperArm":[0,50,60],"leftLowerArm":[0,-110,0],"rightLowerArm":[0,110,0]},"expressions":{"angry":0.85}}]}"#,
    r#"{"format":1,"name":"surprised","description":"A quick lean back, hands up and open, eyes wide: oh!","duration_ms":900,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":200,"ease":"out","bones":{"head":[-10,0,0],"spine":[-6,0,0],"leftUpperArm":[0,-50,-60],"rightUpperArm":[0,50,60],"leftLowerArm":[0,-110,0],"rightLowerArm":[0,110,0]},"expressions":{"surprised":1},"hands":{"left":"open","right":"open"},"look":{"yaw":0,"pitch":4}},
        {"t_ms":900,"bones":{"head":[-6,0,0],"spine":[-3,0,0],"leftUpperArm":[0,-50,-60],"rightUpperArm":[0,50,60],"leftLowerArm":[0,-110,0],"rightLowerArm":[0,110,0]},"expressions":{"surprised":0.8}}]}"#,
    r#"{"format":1,"name":"laughing","description":"Head back and shaking with laughter, a wide smile: that's funny.","duration_ms":800,"loop":true,"keyframes":[
        {"t_ms":0,"bones":{"head":[-8,0,4],"spine":[-6,0,0]},"expressions":{"happy":1,"aa":0.5}},
        {"t_ms":400,"bones":{"head":[-2,0,-2],"spine":[-2,0,0]},"expressions":{"happy":1,"aa":0.2}},
        {"t_ms":800,"bones":{"head":[-8,0,4],"spine":[-6,0,0]},"expressions":{"happy":1,"aa":0.5}}]}"#,
    r#"{"format":1,"name":"love","description":"Hands together at the heart, head tilted, a soft smile: aww, thank you.","duration_ms":2000,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":600,"bones":{"head":[4,0,10],"leftUpperArm":[0,-50,-60],"rightUpperArm":[0,50,60],"leftLowerArm":[0,-110,0],"rightLowerArm":[0,110,0]},"expressions":{"happy":0.6,"relaxed":0.5},"hands":{"left":"relaxed","right":"relaxed"}},
        {"t_ms":2000,"bones":{"head":[4,0,8],"leftUpperArm":[0,-50,-60],"rightUpperArm":[0,50,60],"leftLowerArm":[0,-110,0],"rightLowerArm":[0,110,0]},"expressions":{"happy":0.5,"relaxed":0.6}}]}"#,
    r#"{"format":1,"name":"confused","description":"Head tilts one way then the other, eyes off to the side: huh?","duration_ms":1800,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":500,"bones":{"head":[0,-8,-14]},"expressions":{"surprised":0.25,"sad":0.2},"look":{"yaw":15,"pitch":8}},
        {"t_ms":1200,"bones":{"head":[2,8,12]},"look":{"yaw":-12,"pitch":6}},
        {"t_ms":1800,"bones":{"head":[0,4,10]},"expressions":{"surprised":0.2,"sad":0.2},"look":{"yaw":-8,"pitch":4}}]}"#,
    r#"{"format":1,"name":"sleepy","description":"Heavy eyelids, the head nods down and catches itself: tired.","duration_ms":2500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":800,"bones":{"head":[22,0,8],"neck":[6,0,0]},"expressions":{"blink":0.6,"relaxed":0.4},"look":{"yaw":0,"pitch":-8}},
        {"t_ms":1600,"bones":{"head":[28,0,10],"neck":[8,0,0]},"expressions":{"blink":0.85}},
        {"t_ms":1900,"ease":"out","bones":{"head":[10,0,4],"neck":[3,0,0]},"expressions":{"blink":0.45}},
        {"t_ms":2500,"bones":{"head":[22,0,8],"neck":[6,0,0]},"expressions":{"blink":0.75,"relaxed":0.4}}]}"#,
    r#"{"format":1,"name":"wink","description":"A playful wink with a head tilt and a smile: just kidding.","duration_ms":900,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":250,"ease":"out","bones":{"head":[0,0,-8]},"expressions":{"blinkRight":1,"happy":0.4}},
        {"t_ms":600,"expressions":{"blinkRight":1}},
        {"t_ms":900,"bones":{"head":[0,0,-6]},"expressions":{"blinkRight":0,"happy":0.5}}]}"#,
    r#"{"format":1,"name":"thinking","description":"Eyes up and aside, a hand at the collar: let me think.","duration_ms":2400,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":700,"bones":{"head":[-8,-12,-8],"rightUpperArm":[0,35,50],"rightLowerArm":[0,150,0]},"hands":{"right":"relaxed"},"look":{"yaw":-15,"pitch":12}},
        {"t_ms":2400,"bones":{"head":[-6,-14,-10],"rightUpperArm":[0,35,50],"rightLowerArm":[0,150,0]},"look":{"yaw":-12,"pitch":14}}]}"#,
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
