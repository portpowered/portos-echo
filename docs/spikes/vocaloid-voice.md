---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 9
status: evaluation spike (desk research and a host probe); not a product decision
---

# A Vocaloid voice for the VRoid character

Feedback asks for the VRoid character to talk in a Vocaloid voice instead of the account's Realtime voice. This spike
asks how we could best do that, keeping a live conversation: the voice still has to start quickly, take interruptions
and move the mouth.

**Recommendation: first, a Vocaloid-style effect on the Realtime voice, on the Echo.** It snaps the pitch to notes,
raises it and lifts the formants. That is the tuned, synthetic sound people know from Vocaloid, and it adds about one
pacer frame of delay with no licence question. A true character voice would replace the Realtime audio with a licensed
character text-to-speech engine on a PC or Port OS host. That costs delay and the Realtime voice's delivery, so it
belongs behind a setting. Converting the voice into a real Vocaloid voicebank's timbre is not open to us: the licences
forbid the training it needs, and Yamaha's own converter only runs in a DAW.

The spike's probe code stays out of the repository, as earlier spikes' did.

## Why Vocaloid itself cannot be the voice

- **Vocaloid sings; it does not talk.** It needs a melody and lyrics before it sings. VOCALOID7 (released 2026-11-11) is
  a Windows and macOS editor and DAW plugin. We found no current SDK for Linux or Android, so neither the Echo nor the
  Linux bridge can run it.
- **Hatsune Miku has no speaking product.** Crypton sells her for singing only, through Piapro Studio. Some Vocaloid
  and UTAU characters do have licensed speech voices: Kasane Teto in VOICEPEAK (2025) and Gumi in Megpoid Talk (2014).
- **Yamaha's real-time route is a DAW plugin.** VOCALO CHANGER turns a recorded voice into a VOCALOID:AI voicebank's
  voice. Yamaha gives about 200 ms of delay, which cannot be reduced while monitoring, and it runs only inside a DAW
  on a PC.
- **Voice conversion to a voicebank is ruled out.** A third-party review reports that the VOCALOID7 EULA forbids using
  the software or its output to train AI and forbids imitating its voicebanks. Synthesizer V's terms are read the same
  way. This must be checked against the EULA itself before anyone relies on it. A conversion model (RVC, Seed-VC) would
  need exactly that training.

## The routes

| Route | Sounds like | Runs where | Added delay | Licence | Verdict |
| --- | --- | --- | --- | --- | --- |
| A. Effect on the Realtime voice | The account voice, tuned and raised: Vocaloid-style, not a character | Echo bridge | About 20–30 ms | None needed | **Do first** |
| B. Character text-to-speech | A licensed character voice (VOICEVOX characters, Kasane Teto in VOICEPEAK) | PC or Port OS host | 150–500 ms to first sound (estimated) | Each character's terms; credit required | Later, behind a setting |
| C. Voice conversion model | A trained target voice | PC with a GPU | 90–400 ms | Vocaloid voicebanks forbid the training | No |
| D. VOCALO CHANGER | A VOCALOID:AI voicebank | A PC running a DAW | About 200 ms plus a round trip | Yamaha's own product | Only for a streamer's own rig |

### A. A Vocaloid-style effect on the Realtime voice

The probe took a recorded Echo reply: the 7.2 s toaster line from the demo shoot, the Echo's own speaker stream. It
ran it through a causal effect at the pacer's 24 kHz rate and 20 ms frames. YIN reads the pitch from a 40 ms window,
and TD-PSOLA resynthesises the voice at the target pitch. Each grain is squeezed to lift the formants, which makes the
voice sound younger and more synthetic.

| Variant | Median pitch | Median distance from a note | Within 15 cents of a note | Whisper transcript |
| --- | --- | --- | --- | --- |
| Original | 179 Hz | 26 cents | 30% | Exact |
| Snapped to notes | 183 Hz | 8 cents | 64% | Unchanged |
| Snapped, up 4 semitones, formants up 12% | 222 Hz | 9 cents | 63% | Unchanged |
| Snapped, up 7 semitones, formants up 18% | 267 Hz | 8 cents | 60% | Unchanged |

- **Intelligibility holds.** Whisper (`base.en`) transcribed every variant word for word the same as the original.
- **It is cheap.** Pitch analysis took about 0.8 ms per 20 ms frame in NumPy on the PC. A Rust stage on the Echo's
  cores should stay within a few percent of one core, small beside the VRM character's 0.9–1.3 cores. This was not
  measured on the Echo.
- **The delay is one frame.** The effect needs the next frame's pitch before it places grains, so it holds one 20 ms
  frame, plus up to one voice period.
- **The mouth should read the voice before the effect.** The lip analyser (`crates/echo-audio/src/audio_lips.rs`) is
  tuned to adult speech, and a desk check found it names fewer vowels as pitch rises. So the effect should run at
  hand-off, after the analyser has read the frame.
- **Interruptions are unchanged.** A cut throws away queued frames as today. The effect keeps at most one frame of
  state, and a cut drops that too.
- **Not yet judged by ear.** The numbers show the pitch lands on notes and the words survive. Whether it sounds
  Vocaloid enough needs a listen, and the probe's PSOLA is the simplest kind. A product version would want smoother
  grains, a short glide between notes, as Vocaloid's own transitions have, and possibly a vibrato on long vowels.

Settings would follow the `[audio]` pattern from #608, for example `[voice] effect = "tuned"` with
`effect_semitones` and `effect_formant`, all off by default.

### B. A licensed character voice, later

For a voice that is a named character, the bridge would ask the Realtime API for text and speak it with a character
text-to-speech engine:

- **VOICEVOX:** free and open source, with a local HTTP engine and many anime-style characters, some from the UTAU
  scene. Each character's terms require a credit such as `VOICEVOX:<character>`. The engine also reports phoneme timing,
  which would move the mouth exactly.
- **VOICEPEAK and similar commercial voices,** such as Kasane Teto, run as Windows and macOS desktop apps.

What it costs:

- **Delay:** speech can start only after the engine has the first sentence. That is an estimated 150–500 ms more before
  the first sound; we measured nothing.
- **Delivery:** the Realtime voice's emotion and timing are lost.
- **Interruptions:** the cut point moves to the text-to-speech engine.
- **Where it runs:** the engine does not fit on the Echo beside the character, so it needs a PC or Port OS host.
- **Changes:** the bridge needs a text-output Realtime session, a text-to-speech stage, and captions taken from the
  text.

## Rights

The effect (A) changes the user's own account voice and needs no licence. Route B uses each character's own terms, and
the screen should show any credit they require. We ship no voicebanks, voice models or character voices.

## Before this becomes a product

- **Listen to the samples.** Choose the default shift and formant lift, or drop the effect.
- **Measure on the Echo:** the effect's CPU cost beside the VRM character, and the delay it adds in a real call.
- **Owner decisions:**
  - Is a Vocaloid-style effect what the feedback wants, or only a named character's voice (B)?
  - Should the effect be one setting, or part of a character pack, so a VRM pack can bring its own voice settings?

## Sources

- [VOCALOID7 overview: changes from VOCALOID6](https://www.vocaloid.com/en/learn/ln7005/)
- [VOCALO CHANGER plugin](https://www.vocaloid.com/en/vcplugin/) and the
  [Vocaloid support FAQ](https://www.vocaloid.com/en/support/faq/770) (latency)
- [A review of VOCALOID7 that summarises its EULA](https://muzer.ai/company/vocaloid) (AI training clause; secondary)
- [Hatsune Miku and Piapro characters](https://piapro.net/intl/en_character.html),
  [Kasane Teto](https://en.wikipedia.org/wiki/Kasane_Teto) and [Megpoid](https://en.wikipedia.org/wiki/Megpoid)
  (speaking products)
- [VOICEVOX engine](https://github.com/VOICEVOX/voicevox_engine)
- [Seed-VC](https://pypi.org/project/seed-vc/) and
  [MeanVC](https://arxiv.org/pdf/2510.08392) (voice conversion delay)
