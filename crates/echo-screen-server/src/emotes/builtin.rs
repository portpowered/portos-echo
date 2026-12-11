//! The ten faces `show_emotion` always had and a set of hand gestures, as
//! definitions compiled into the bridge, so every VRM pack can draw them with
//! nothing to install. A saved emote of the same name overrides one; removing
//! it brings the built-in back. Rotations follow the table in docs/emotes.md: arms at
//! her sides are `leftUpperArm` z −70 and `rightUpperArm` z +70. The camera
//! frames a streamer-style bust that ends at the upper chest, so every hand comes up
//! by her face or shoulder to stay in view; tests/vrm/hands.test.mjs in
//! web/screen checks each keyframe's hands against the frame. The gestures
//! raise the right hand beside her face, palm to the viewer (`rightLowerArm`
//! x −67 turns the forearm, `rightHand` x 88 the palm), so a count of fingers
//! reads at a glance. `middle_finger` turns the forearm the other way (x 111,
//! bend y −154) to show the back of the hand.
use super::format::Emote;
use std::sync::LazyLock;

/// The built-in names, in the order `show_emotion` always listed them.
pub const NAMES: [&str; 29] = [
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
    "wave",
    "nod",
    "shake_head",
    "thumbs_up",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "count_to_ten",
    "rock",
    "paper",
    "scissors",
    "middle_finger",
];

pub(super) const DEFINITIONS: [&str; 29] = [
    r#"{"format":1,"name":"happy","description":"A bright smile, chin up and a small bounce: glad, pleased.","duration_ms":1200,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"head":[-6,0,-6],"spine":[-4,0,0]},"expressions":{"happy":0.9}},
        {"t_ms":700,"bones":{"head":[-2,0,-3],"spine":[-1,0,0]}},
        {"t_ms":1200,"bones":{"head":[-4,0,-5],"spine":[-2,0,0]},"expressions":{"happy":0.8}}]}"#,
    r#"{"format":1,"name":"sad","description":"Head and shoulders drop, eyes down: sorry, disappointed.","duration_ms":1600,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":700,"bones":{"head":[16,0,6],"neck":[6,0,0],"chest":[6,0,0],"leftUpperArm":[0,0,-78],"rightUpperArm":[0,0,78],"leftLowerArm":[0,0,0],"rightLowerArm":[0,0,0]},"expressions":{"sad":0.9},"look":{"yaw":0,"pitch":-10}},
        {"t_ms":1600,"bones":{"head":[18,0,7],"neck":[6,0,0],"chest":[7,0,0],"leftUpperArm":[0,0,-78],"rightUpperArm":[0,0,78],"leftLowerArm":[0,0,0],"rightLowerArm":[0,0,0]},"expressions":{"sad":0.85},"look":{"yaw":0,"pitch":-12}}]}"#,
    r#"{"format":1,"name":"angry","description":"Fists up by her chin, head lowered, a glare: cross, annoyed.","duration_ms":1000,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":300,"ease":"out","bones":{"head":[8,0,0],"chest":[4,0,0],"leftUpperArm":[0,-42,-52],"rightUpperArm":[0,42,52],"leftLowerArm":[-16,-143,0],"rightLowerArm":[-16,143,0],"leftHand":[-12,32,-12],"rightHand":[-12,-32,12]},"expressions":{"angry":0.9},"hands":{"left":"fist","right":"fist"}},
        {"t_ms":1000,"bones":{"head":[6,0,0],"chest":[3,0,0],"leftUpperArm":[0,-42,-52],"rightUpperArm":[0,42,52],"leftLowerArm":[-16,-143,0],"rightLowerArm":[-16,143,0],"leftHand":[-12,32,-12],"rightHand":[-12,-32,12]},"expressions":{"angry":0.85}}]}"#,
    r#"{"format":1,"name":"surprised","description":"A quick lean back, hands up and open, eyes wide: oh!","duration_ms":900,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":200,"ease":"out","bones":{"head":[-10,0,0],"spine":[-6,0,0],"leftUpperArm":[0,-56,-39],"rightUpperArm":[0,56,39],"leftLowerArm":[-67,-152,0],"rightLowerArm":[-67,152,0],"leftHand":[88,-4,-20],"rightHand":[88,4,20]},"expressions":{"surprised":1},"hands":{"left":"open","right":"open"},"look":{"yaw":0,"pitch":4}},
        {"t_ms":900,"bones":{"head":[-6,0,0],"spine":[-3,0,0],"leftUpperArm":[0,-56,-39],"rightUpperArm":[0,56,39],"leftLowerArm":[-67,-152,0],"rightLowerArm":[-67,152,0],"leftHand":[88,-4,-20],"rightHand":[88,4,20]},"expressions":{"surprised":0.8}}]}"#,
    r#"{"format":1,"name":"laughing","description":"Head back and shaking with laughter, a wide smile: that's funny.","duration_ms":800,"loop":true,"keyframes":[
        {"t_ms":0,"bones":{"head":[-8,0,4],"spine":[-6,0,0]},"expressions":{"happy":1,"aa":0.5}},
        {"t_ms":400,"bones":{"head":[-2,0,-2],"spine":[-2,0,0]},"expressions":{"happy":1,"aa":0.2}},
        {"t_ms":800,"bones":{"head":[-8,0,4],"spine":[-6,0,0]},"expressions":{"happy":1,"aa":0.5}}]}"#,
    r#"{"format":1,"name":"love","description":"Hands together under her chin, head tilted, a soft smile: aww, thank you.","duration_ms":2000,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":600,"bones":{"head":[4,0,10],"leftUpperArm":[0,-58,-46],"rightUpperArm":[0,58,46],"leftLowerArm":[-16,-135,0],"rightLowerArm":[-16,135,0],"leftHand":[-11,32,-1],"rightHand":[-11,-32,1]},"expressions":{"happy":0.6,"relaxed":0.5},"hands":{"left":"relaxed","right":"relaxed"}},
        {"t_ms":2000,"bones":{"head":[4,0,8],"leftUpperArm":[0,-58,-46],"rightUpperArm":[0,58,46],"leftLowerArm":[-16,-135,0],"rightLowerArm":[-16,135,0],"leftHand":[-11,32,-1],"rightHand":[-11,-32,1]},"expressions":{"happy":0.5,"relaxed":0.6}}]}"#,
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
    r#"{"format":1,"name":"wave","description":"A friendly wave by her face, hand open: hello, goodbye.","duration_ms":1900,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":300,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20],"head":[-3,0,-6]},"hands":{"right":"open"},"expressions":{"happy":0.8}},
        {"t_ms":400,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-61,152,0],"rightHand":[88,4,38]}},
        {"t_ms":600,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-73,152,0],"rightHand":[88,4,2]}},
        {"t_ms":800,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-61,152,0],"rightHand":[88,4,38]}},
        {"t_ms":1000,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-73,152,0],"rightHand":[88,4,2]}},
        {"t_ms":1200,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-61,152,0],"rightHand":[88,4,38]}},
        {"t_ms":1400,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-73,152,0],"rightHand":[88,4,2]}},
        {"t_ms":1600,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-61,152,0],"rightHand":[88,4,38]}},
        {"t_ms":1900,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20],"head":[-2,0,-4]}}]}"#,
    r#"{"format":1,"name":"nod","description":"Two nods: yes, agreed, got it.","duration_ms":1100,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":220,"bones":{"head":[14,0,0]}},
        {"t_ms":450,"bones":{"head":[0,0,0]}},
        {"t_ms":680,"bones":{"head":[12,0,0]}},
        {"t_ms":1100,"bones":{"head":[2,0,0]}}]}"#,
    r#"{"format":1,"name":"shake_head","description":"A shake of the head side to side: no, not quite.","duration_ms":1300,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":220,"bones":{"head":[2,16,0]}},
        {"t_ms":520,"bones":{"head":[2,-16,0]}},
        {"t_ms":820,"bones":{"head":[2,12,0]}},
        {"t_ms":1300,"bones":{"head":[0,0,0]}}]}"#,
    r#"{"format":1,"name":"thumbs_up","description":"A thumbs up by her shoulder with a smile: nice, well done, sounds good.","duration_ms":1400,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,50,67],"rightLowerArm":[-60,152,0],"rightHand":[4,-20,8],"head":[-4,0,-5]},"hands":{"right":"thumbs_up"},"expressions":{"happy":0.8}},
        {"t_ms":1400,"bones":{"rightUpperArm":[0,50,69],"rightLowerArm":[-60,150,0],"rightHand":[4,-20,8],"head":[-2,0,-4]}}]}"#,
    r#"{"format":1,"name":"one","description":"One finger up by her face: one, the first, or counting.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20],"head":[0,0,-4]},"hands":{"right":"point"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,149,0],"rightHand":[88,4,20],"head":[0,0,-2]}}]}"#,
    r#"{"format":1,"name":"two","description":"Two fingers up by her face: two, or a peace sign.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20],"head":[0,0,-4]},"hands":{"right":"peace"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,149,0],"rightHand":[88,4,20],"head":[0,0,-2]}}]}"#,
    r#"{"format":1,"name":"three","description":"Three fingers up by her face: three.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20],"head":[0,0,-4]},"hands":{"right":"three"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,149,0],"rightHand":[88,4,20],"head":[0,0,-2]}}]}"#,
    r#"{"format":1,"name":"four","description":"Four fingers up by her face, thumb folded: four.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20],"head":[0,0,-4]},"hands":{"right":"four"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,149,0],"rightHand":[88,4,20],"head":[0,0,-2]}}]}"#,
    r#"{"format":1,"name":"five","description":"An open hand up by her face, all five fingers: five, hi, or stop.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20],"head":[0,0,-4]},"hands":{"right":"open"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,149,0],"rightHand":[88,4,20],"head":[0,0,-2]}}]}"#,
    r#"{"format":1,"name":"six","description":"Both hands up by her face, five fingers and one: six.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,144,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-140,0],"leftHand":[88,-4,-20],"head":[-2,0,0]},"hands":{"right":"open","left":"point"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,141,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-137,0],"leftHand":[88,-4,-20],"head":[-1,0,0]}}]}"#,
    r#"{"format":1,"name":"seven","description":"Both hands up by her face, five fingers and two: seven.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,144,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-140,0],"leftHand":[88,-4,-20],"head":[-2,0,0]},"hands":{"right":"open","left":"peace"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,141,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-137,0],"leftHand":[88,-4,-20],"head":[-1,0,0]}}]}"#,
    r#"{"format":1,"name":"eight","description":"Both hands up by her face, five fingers and three: eight.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,144,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-140,0],"leftHand":[88,-4,-20],"head":[-2,0,0]},"hands":{"right":"open","left":"three"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,141,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-137,0],"leftHand":[88,-4,-20],"head":[-1,0,0]}}]}"#,
    r#"{"format":1,"name":"nine","description":"Both hands up by her face, five fingers and four: nine.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,144,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-140,0],"leftHand":[88,-4,-20],"head":[-2,0,0]},"hands":{"right":"open","left":"four"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,141,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-137,0],"leftHand":[88,-4,-20],"head":[-1,0,0]}}]}"#,
    r#"{"format":1,"name":"ten","description":"Both hands up by her face, all ten fingers: ten.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,144,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-140,0],"leftHand":[88,-4,-20],"head":[-2,0,0]},"hands":{"right":"open","left":"open"},"expressions":{"happy":0.4}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,141,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-137,0],"leftHand":[88,-4,-20],"head":[-1,0,0]}}]}"#,
    r#"{"format":1,"name":"count_to_ten","description":"Counts from one to ten on her fingers, a finger every 0.7 s: her right hand shows one to five, then her left adds six to ten.","duration_ms":8000,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":400,"ease":"out","bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,144,0],"rightHand":[88,4,20],"head":[-2,0,-4]},"hands":{"right":"point"},"expressions":{"happy":0.35}},
        {"t_ms":1100,"bones":{"head":[-2,0,4]},"hands":{"right":"peace"}},
        {"t_ms":1800,"bones":{"head":[-2,0,-4]},"hands":{"right":"three"}},
        {"t_ms":2500,"bones":{"head":[-2,0,4]},"hands":{"right":"four"}},
        {"t_ms":3200,"bones":{"head":[-2,0,-4]},"hands":{"right":"open"}},
        {"t_ms":3600,"bones":{"leftUpperArm":[-6,0,-76],"leftLowerArm":[0,-18,0],"leftHand":[0,0,0]}},
        {"t_ms":3900,"ease":"out","bones":{"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-140,0],"leftHand":[88,-4,-20],"head":[-2,0,4]},"hands":{"left":"point"}},
        {"t_ms":4600,"bones":{"head":[-2,0,-4]},"hands":{"left":"peace"}},
        {"t_ms":5300,"bones":{"head":[-2,0,4]},"hands":{"left":"three"}},
        {"t_ms":6000,"bones":{"head":[-2,0,-4]},"hands":{"left":"four"}},
        {"t_ms":6700,"bones":{"head":[-2,0,4]},"hands":{"left":"open"},"expressions":{"happy":0.6}},
        {"t_ms":8000,"bones":{"rightUpperArm":[0,56,42],"rightLowerArm":[-67,141,0],"rightHand":[88,4,20],"leftUpperArm":[0,-56,-45],"leftLowerArm":[-67,-137,0],"leftHand":[88,-4,-20],"head":[-2,0,0]}}]}"#,
    r#"{"format":1,"name":"rock","description":"Rock, paper, scissors: her fist shakes twice, then shows rock, a fist.","duration_ms":1700,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":250,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]},"hands":{"right":"fist"}},
        {"t_ms":430,"bones":{"rightUpperArm":[0,56,51],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]}},
        {"t_ms":610,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]}},
        {"t_ms":790,"bones":{"rightUpperArm":[0,56,51],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]}},
        {"t_ms":1050,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]},"hands":{"right":"fist"},"expressions":{"happy":0.6}},
        {"t_ms":1700,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,149,0],"rightHand":[88,4,20]}}]}"#,
    r#"{"format":1,"name":"paper","description":"Rock, paper, scissors: her fist shakes twice, then shows paper, an open hand.","duration_ms":1700,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":250,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]},"hands":{"right":"fist"}},
        {"t_ms":430,"bones":{"rightUpperArm":[0,56,51],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]}},
        {"t_ms":610,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]}},
        {"t_ms":790,"bones":{"rightUpperArm":[0,56,51],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]}},
        {"t_ms":1050,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]},"hands":{"right":"open"},"expressions":{"happy":0.6}},
        {"t_ms":1700,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,149,0],"rightHand":[88,4,20]}}]}"#,
    r#"{"format":1,"name":"scissors","description":"Rock, paper, scissors: her fist shakes twice, then shows scissors, two fingers.","duration_ms":1700,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":250,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]},"hands":{"right":"fist"}},
        {"t_ms":430,"bones":{"rightUpperArm":[0,56,51],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]}},
        {"t_ms":610,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]}},
        {"t_ms":790,"bones":{"rightUpperArm":[0,56,51],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]}},
        {"t_ms":1050,"ease":"out","bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,152,0],"rightHand":[88,4,20]},"hands":{"right":"peace"},"expressions":{"happy":0.6}},
        {"t_ms":1700,"bones":{"rightUpperArm":[0,56,39],"rightLowerArm":[-67,149,0],"rightHand":[88,4,20]}}]}"#,
    r#"{"format":1,"name":"middle_finger","description":"The middle finger, back of the hand out, with a cheeky grin, as a joke: only when the user asks for it or plays along.","duration_ms":1500,"loop":false,"keyframes":[
        {"t_ms":0},
        {"t_ms":350,"ease":"out","bones":{"rightUpperArm":[0,58,37],"rightLowerArm":[111,-154,0],"rightHand":[88,-8,-55],"head":[-4,0,-8]},"hands":{"right":"middle_finger"},"expressions":{"happy":0.7}},
        {"t_ms":1500,"bones":{"rightUpperArm":[0,58,37],"rightLowerArm":[111,-158,0],"rightHand":[88,-8,-55],"head":[-4,0,-6]}}]}"#,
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
