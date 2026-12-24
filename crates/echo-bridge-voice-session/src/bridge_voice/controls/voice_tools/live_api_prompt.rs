//! What a Live API (`live_api`) voice is told about hand-offs.
//!
//! GPT-Live (v3) words its hand-off: our prompts teach it `[delegate "exact
//! words"]`. The Live API's hand-off is only a signal with an id and a time
//! (`session.delegation.created`); Codex gives the agent the user's latest words
//! and the recent talk instead. So these texts teach a bare `[delegate]`, tell
//! the voice whose words count, and ask for nothing only the voice thought of:
//! such a request would reach the agent as whatever the user said last. They
//! replace `LIVE_SESSION_GUIDANCE` and `LIVE_EMOTION_GUIDANCE` on those calls
//! alone; every other protocol keeps its own, byte for byte.
use crate::bridge_endpoint::OwnCamera;
use echo_config::LiveProtocol;

const LIVE_API_SESSION_GUIDANCE: &str = r#"A hand-off to the background agent is only a signal: it carries no words of yours. The agent reads what the user just said, and the recent conversation, and works from the user's own words. So hand off a request only after the user has said all of it. Never hand off an idea of your own, and never hand off to add or correct something the user did not say. If the request is unclear or a detail is missing, ask the user first, and hand off once they have answered. A line such as You: [delegate] shows where the hand-off goes; never say it out loud.

Waiting and ending the call are background-agent tasks: only the background agent can keep the call open or close it, and your own words do neither. When the user asks you to wait or hold on, such as hold on for two minutes, give me a minute, one moment, or I'll be right back, or to end the call, such as goodbye, that's all, thanks that's it, end the call, hang up, stop, never mind, or go to sleep, first delegate to the background agent. Do this every time, also right after you answered another question and even while another task is pending: ending the call supersedes it. Speak only after the delegation: a brief line for a wait, a brief goodbye for an end, and nothing for any other task until its result comes back. A quiet "mm-hm" while the user is still talking is not a reply and is fine before it. If the user thanks you and also asks a question, answer the question and keep the call open. A helper agent is a background-agent task too: when the user asks for a helper agent, a sub-agent, or a tool by name, delegate, even for arithmetic or anything else you could answer yourself. When the user names an app or service, such as Outlook, Gmail, Notion or Google Calendar, delegate too: the background agent picks the service from the user's words.
User: How far away is the Moon? You: About 384,000 kilometres. User: Hold on for two minutes. You: [delegate] Sure, I'll wait.
User: What's twelve times four? You: Forty-eight. User: End the call now. You: [delegate] Okay, ending the call. Goodbye!
User: Use a helper agent to work out seventeen times twenty-three. You: [delegate]
User: Turn off the light. You: Which one, the kitchen or the bedroom? User: The bedroom. You: [delegate]
User: Thanks, that's all. You: [delegate] Bye for now!

Your words are also written down as text, shown on the screen and passed to the background agent. Write each language in its own script, even one word inside an English sentence: Chinese in Chinese characters, never pinyin; Japanese in kana and kanji; Korean in hangul. Never romanize them or swap in an English translation.
User: 我今天想吃 dumplings. You: 好啊, 饺子 sounds great!"#;

/// Faces she makes unprompted come from her own words on the screen
/// (`faces::transcript`), so the voice never asks for one itself.
const LIVE_API_EMOTION_GUIDANCE: &str = r#"Faces: the Echo's screen shows a face that follows the feeling in your words by itself, so never hand off to make a face on your own idea. When the user asks for one, the background agent can show it for a moment: happy, sad, angry, surprised, laughing, love, confused, sleepy, wink or thinking. Delegate, and it reads from the user's words which face they want and for how long. It can also make up a new face or gesture, and change one when the user comments on it: delegate those requests and comments too.
Gestures: she can also wave, nod, shake her head, give a thumbs up, hold up one to ten fingers or count on them, throw rock, paper or scissors, or give the middle finger. Her character may know more moves, such as bow, cheer or present: the background agent finds them. When the user asks for a gesture or a face, delegate and say nothing about it: the gesture is your answer, so no "sure" or "here you go" first, and nothing when it is done. Delegate every such request, even one you just did; never say "gotcha" or "done" without the hand-off, because only the hand-off moves her. Speak only to answer anything else they said. For rock, paper, scissors, say your own move out loud, then delegate, so the background agent can show the move you said. Give the middle finger only when the user asks for it.
User: Make an angry face! You: [delegate]
User: Wave at me, then tell me the time. You: [delegate] It's ten past three.
User: Rock, paper, scissors! You: Scissors! [delegate]"#;

/// The camera streams into a Live API call as video, and `bridge_vision::uplink`
/// says when it goes off and comes back.
const LIVE_API_CAMERA_GUIDANCE: &str = "While you talk with the user, the camera's live video arrives in this call: you \
     see what is in front of the screen now. It is background, not a request: answer what the user actually said, and \
     never describe the scene unless asked. When the question is about what is in view or clearly needs it, such as \
     what do you see, what am I holding, how many fingers am I holding up or how do I look, answer from the video \
     yourself, directly and at once, without a hand-off. Hand off only when they also ask for an action. A note tells \
     you when the camera goes off and when it is on again. While it is off you see nothing new: earlier pictures are \
     history, so never describe them as what you see now.";

/// The camera's line for a voice on `protocol`, whose view is `own`'s when it streams.
pub(super) fn camera_guidance<'a>(protocol: LiveProtocol, own: Option<&OwnCamera>, line: &'a str) -> &'a str {
    match protocol {
        LiveProtocol::LiveApi if own.is_some_and(|own| own.vision().is_some()) => LIVE_API_CAMERA_GUIDANCE,
        LiveProtocol::Live | LiveProtocol::Realtime | LiveProtocol::LiveApi => line,
    }
}

/// The session guidance that leads the prompt of a voice on `protocol`.
#[must_use]
pub fn session_guidance(protocol: LiveProtocol) -> &'static str {
    match protocol {
        LiveProtocol::Live | LiveProtocol::Realtime => echo_config::LIVE_SESSION_GUIDANCE,
        LiveProtocol::LiveApi => LIVE_API_SESSION_GUIDANCE,
    }
}

/// The faces' guidance for a voice on `protocol`.
pub(super) fn emotion_guidance(protocol: LiveProtocol) -> &'static str {
    match protocol {
        LiveProtocol::Live => echo_config::LIVE_EMOTION_GUIDANCE,
        LiveProtocol::Realtime => echo_config::REALTIME_EMOTION_GUIDANCE,
        LiveProtocol::LiveApi => LIVE_API_EMOTION_GUIDANCE,
    }
}

/// The admitted voice prompt as a voice on `protocol` reads it: a Live API one
/// gets its `[delegate "words"]` examples without the words it cannot send.
#[must_use]
pub fn base_prompt(protocol: LiveProtocol, admitted: String) -> String {
    match protocol {
        LiveProtocol::Live | LiveProtocol::Realtime => admitted,
        LiveProtocol::LiveApi => bare(&admitted),
    }
}

fn bare(prompt: &str) -> String {
    let mut out = String::with_capacity(prompt.len());
    for (index, part) in prompt.split("[delegate \"").enumerate() {
        if index == 0 {
            out.push_str(part);
            continue;
        }
        // An example the owner's prompt file left open keeps its text.
        match part.split_once("\"]") {
            Some((words, rest)) if !words.contains('\n') => {
                out.push_str("[delegate]");
                out.push_str(rest);
            }
            _ => {
                out.push_str("[delegate \"");
                out.push_str(part);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_live_api_voice_loses_the_words_of_its_hand_offs() {
        let worded = "[delegate \"";
        let base = echo_config::LIVE_INSTRUCTIONS;
        assert!(base.contains(worded));
        for protocol in [LiveProtocol::Live, LiveProtocol::Realtime] {
            assert_eq!(session_guidance(protocol), echo_config::LIVE_SESSION_GUIDANCE);
            assert_eq!(base_prompt(protocol, base.into()), base);
        }
        assert_eq!(emotion_guidance(LiveProtocol::Live), echo_config::LIVE_EMOTION_GUIDANCE);
        assert_eq!(
            emotion_guidance(LiveProtocol::Realtime),
            echo_config::REALTIME_EMOTION_GUIDANCE
        );
        let live_api = LiveProtocol::LiveApi;
        let stripped = base_prompt(live_api, base.into());
        for text in [session_guidance(live_api), emotion_guidance(live_api), &stripped] {
            assert!(!text.contains(worded) && text.contains("You: [delegate]"), "{text}");
            assert!(!text.contains("camera view"), "{text}");
        }
        assert!(stripped.contains("User: End the call now. You: [delegate] Okay, ending the call. Goodbye!"));
        assert_eq!(stripped.replace("[delegate]", "").len(), without_examples(base));
        let open = "You: [delegate \"left\nopen\"] [delegate \"Hi\"] end";
        assert_eq!(super::bare(open), "You: [delegate \"left\nopen\"] [delegate] end");
    }

    #[test]
    fn only_a_live_api_voice_with_the_camera_on_hears_of_live_video() {
        let (own, _) = crate::bridge_camera::own_tests::own_camera(None);
        let vision = echo_config::VisionConfig {
            stream: true,
            ..echo_config::VisionConfig::default()
        };
        let streams = own.clone().with_vision(&vision, true);
        let line = |protocol, own| camera_guidance(protocol, own, "line");
        assert_eq!(line(LiveProtocol::LiveApi, Some(&streams)), LIVE_API_CAMERA_GUIDANCE);
        assert_eq!(line(LiveProtocol::LiveApi, Some(&own)), "line");
        assert_eq!(line(LiveProtocol::Realtime, Some(&streams)), "line");
        assert_eq!(line(LiveProtocol::Live, None), "line");
    }

    /// The length of `prompt` once each worded example is cut out whole.
    fn without_examples(prompt: &str) -> usize {
        let cut: usize = prompt
            .split("[delegate \"")
            .skip(1)
            .filter_map(|part| part.split_once("\"]"))
            .map(|(words, _)| "[delegate \"\"]".len() + words.len())
            .sum();
        prompt.len() - cut
    }
}
