---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 9
status: evaluation spike (desk research and host probes); not a product decision
---

# A Vocaloid voice for the VRoid character

Feedback asks for the VRoid character to talk in a Vocaloid voice, such as Hatsune Miku's, instead of the account's
Realtime voice. This spike asks how we could best do that while keeping a live conversation: the voice still has to
start quickly, take interruptions and move the mouth.

**Recommendation:**

- **Now: a Vocaloid-style effect on the Realtime voice, on the Echo.** It snaps the pitch to notes, raises it and
  lifts the formants. It adds about one pacer frame of delay and needs no licence.
- **For a voice that is a character:** pick a voice we have the right to use. That is a licensed character voice, or
  an original voice recorded or designed for us. Then run it one of two ways:
  - convert the Realtime audio with a small streaming conversion model in the bridge on the PC. LLVC ran at a
    third of real time on one PC core, with about 25–40 ms of delay;
  - or speak the Realtime text with a reference-conditioned text-to-speech model.
- **Not Miku's own voice.** It is a real person's voice under Crypton's licence. Cloning it, or a voicebank's output,
  is not open to us.

The spike's probe code stays out of the repository, as earlier spikes' did.

## How the Miku voice works

- **It is recorded singing, re-synthesised to a score.** Crypton recorded the voice actress Saki Fujita singing
  phonemes and transitions, and released Hatsune Miku in 2007 on Yamaha's VOCALOID2. That engine splices the recorded
  pieces in the frequency domain and reshapes them to each note's pitch and length.
- **Crypton's own engine since 2020.** Miku left Yamaha's engine for Crypton's Hatsune Miku NT in Piapro Studio
  (2020). The community describes NT as resampling very short samples, which sounds more "robotic" and "crunchy" than
  VOCALOID. NT Ver.2 (Piapro Studio NT2) overhauls the engine with what Crypton calls re-synthesis technology. It ships
  Original, Dark and Whisper libraries, with controls such as Voice Drive and Voice Voltage.
- **It only sings.** The software needs a melody and lyrics; Crypton sells no speaking Miku. Where Miku speaks in a
  game, the voice actress speaks the lines.
- **What makes it sound like Miku:**
  - the actress's timbre: young, bright and forward;
  - pitch held flat on each note, with quick, clean steps between notes, because the producer draws the pitch;
  - the engine's artefacts: a slight buzz, crisp consonants and little breath.

  A sound-alike needs the timbre; a "Vocaloid-style" voice needs only the last two.

## The routes

The bridge today gets the reply as 24 kHz audio from the Realtime API, through Codex realtime v2 on the ChatGPT
account. It paces that audio to the speaker in 20 ms frames, moves the mouth from it and captions it from the
transcript. Each route below either changes that audio on the way, or replaces it.

| Route | Sounds like | Runs where | Added delay | Fits today's call | Verdict |
| --- | --- | --- | --- | --- | --- |
| 1. Post-processing | The account voice, tuned, raised and brighter | Echo | About 20–30 ms | Yes: a stage at hand-off | **Do first** |
| 2. Audio-to-audio conversion model | A target voice we have rights to | The bridge on the PC; not the Echo | LLVC 25–40 ms; MeanVC 2 about 200 ms | Yes: a stage in the bridge | **Next: LLVC**, once we have a voice |
| 3. Reference-conditioned text-to-speech | Any voice from a 10–30 s reference we have rights to | PC with a GPU, or a cloud service | 150–750 ms to first sound | Partly: Realtime gives text, the delivery is lost | Later, behind a setting |
| 4. Another speech-to-speech provider | A custom voice made from a clip | The provider's cloud | Like today | No: a new provider and account | Owner decision |

### 1. Is post-processing sufficient?

**Yes, for a "Vocaloid-style" voice. No, for a character's voice.** Pitch and formant changes cannot change who is
speaking: the breathiness, accent and texture stay the account voice's.

The probe took a recorded Echo reply: the 7.2 s toaster line from the demo shoot, the Echo's own speaker stream. It
ran it through a causal effect at the pacer's 24 kHz rate and 20 ms frames. YIN reads the pitch from a 40 ms window,
and TD-PSOLA resynthesises the voice at the target pitch. Each grain is squeezed to lift the formants.

| Variant | Median pitch | Median distance from a note | Within 15 cents of a note | Whisper transcript |
| --- | --- | --- | --- | --- |
| Original | 179 Hz | 26 cents | 30% | Exact |
| Snapped to notes | 183 Hz | 8 cents | 64% | Unchanged |
| Snapped, up 4 semitones, formants up 12% | 222 Hz | 9 cents | 63% | Unchanged |
| Snapped, up 7 semitones, formants up 18% | 267 Hz | 8 cents | 60% | Unchanged |

- **Intelligibility holds.** Whisper (`base.en`) transcribed every variant word for word the same as the original.
- **It is cheap.** Pitch analysis took about 0.8 ms per 20 ms frame in NumPy on the PC. A Rust stage on the Echo
  should cost a few percent of one core, against the VRM character's 0.9–1.3 cores. This was not measured on the Echo.
- **The delay is one frame.** The effect needs the next frame's pitch, so it holds one 20 ms frame, plus up to one
  voice period.
- **The mouth reads the voice before the effect.** The lip analyser (`crates/echo-audio/src/audio_lips.rs`) is tuned
  to adult speech and names fewer vowels as pitch rises, so the effect runs at hand-off, after the analyser.
- **Interruptions are unchanged.** A cut drops the effect's one frame of state along with the queue.
- **A product version would need more.** The probe's PSOLA is the simplest kind. A product version wants smoother
  grains and a short glide between notes, like Vocaloid's own transitions. It may also add a vibrato on long vowels, a
  little added buzz, and less breath. A vocoder resynthesis such as WORLD would come closer to the engine's sound, at
  more CPU.

### 2. A basic audio-to-audio conversion model

A small streaming voice conversion model takes the Realtime voice in and gives the target voice out, keeping the
words, timing and delivery. That makes it the only route that changes who is speaking and keeps the Realtime voice's
delivery.

| Model | Kind | Reported delay | Reported cost | Notes |
| --- | --- | --- | --- | --- |
| LLVC (Koe AI, 2023) | Any voice to one trained voice | Under 20 ms at 16 kHz | 2.8× faster than real time on a consumer CPU | Open; trained per target voice |
| MeanVC 2 (2026) | Zero-shot from a reference clip | 110 ms end to end, 40 ms chunks | 18 M parameters; RTF under 0.633 on one core | Open on GitHub and Hugging Face |
| StreamVC (Google, 2024) | Zero-shot | 70.8 ms on a phone | Mobile | Weights not confirmed public |
| RVC | Any voice to one trained voice | 90–190 ms | Needs a GPU to be comfortable | The community standard for character voices |

The probe timed LLVC and MeanVC 2 on the PC's CPU (Intel i7-13700K), streaming the same 7.2 s Echo reply, resampled
to 16 kHz. It used their published weights and their own streaming loops in PyTorch 2.15. LLVC converts to its demo
voice, a LibriSpeech reader. MeanVC 2 had a random speaker embedding in place of a reference clip; that changes the
voice, not the cost. The first three chunks were left out as warm-up.

| Model and chunk | Threads | Compute per chunk, median (p95) | Real-time factor | Delay: chunk, look-ahead and compute | Whisper transcript |
| --- | --- | --- | --- | --- | --- |
| LLVC, 13 ms | 1 | 8.6 ms (14.6) | 0.66 | About 24 ms | One word changed |
| LLVC, 26 ms | 1 | 9.4 ms (12.0) | 0.36 | About 37 ms | |
| LLVC, 52 ms | 1 | 11.9 ms (21.5) | 0.23 | About 66 ms | |
| LLVC, 13 ms | 4 | 5.8 ms (9.3) | 0.45 | About 21 ms | |
| MeanVC 2, 120 ms model, 160 ms feed | 1 | 42 ms (67) | 0.26 | About 200 ms or more | Two words wrong |
| MeanVC 2, 40 ms model, 160 ms feed | 1 | 106 ms (158) | 0.67 | About 270 ms or more | Two words wrong |

- **LLVC is fast enough.** One PC core converts the voice at a third to two thirds of real time, adding 25–40 ms. More
  threads barely help: the work per chunk is small.
- **MeanVC 2 as shipped is slower to start.** Its runtime feeds 160 ms at a time and turns each feed into 160 ms of
  features, whatever the model's chunk. Its 110 ms would need that loop reworked. It is the zero-shot option: a clip,
  not training.
- **Intelligibility mostly holds.** Whisper (`base.en`) heard LLVC's output with one word changed. It heard both
  MeanVC 2 outputs with two words wrong, perhaps because of the random speaker.
- **ONNX works, roughly.** LLVC's streaming step exports to a 13 MB ONNX graph. ONNX Runtime ran it in 3.9–7.6 ms per
  13 ms chunk on one core, but its output drifts from PyTorch's (up to 0.08 at 13 ms chunks, and 1.0 at 52 ms), so
  the export needs fixing before the bridge can use it. ONNX Runtime in the bridge would be a new dependency.
- **Where it runs:** in the bridge on the PC. The bridge already runs there, beside the Realtime session, so the
  conversion adds no trip. The Echo's cores are about an order of magnitude slower than one PC core and already give
  0.9–1.3 of one core to the character. That would put even LLVC well past real time there: an estimate, not
  measured on the Echo.
- **The mouth and interruptions** work as in route 1: the lip analyser reads the voice before conversion, and a cut
  drops the model's state with the queue. A model at 16 kHz also needs resampling from and back to 24 kHz.
- **The target voice is the hard part.** Every model needs recordings of the target voice:
  - a trained model like LLVC needs about an hour;
  - a zero-shot model like MeanVC 2 needs a clip.

  Neither may be Miku's. The VOCALOID7 EULA, as a third-party review summarises it, forbids using the software or its
  output to train AI and forbids imitating its voicebanks; Synthesizer V's terms are read the same way. A real
  person's voice needs that person's consent. Usable targets are:
  - corpora licensed for voice conversion, such as Tsukuyomi-chan's, whose terms allow conversion models;
  - a voice actor recorded for us;
  - a voice designed from a description.

### 3. Text-to-speech conditioned on a reference

The Realtime session would return text, and a text-to-speech model would speak it in a voice cloned from a short
reference:

- **Open models:** CosyVoice 3 (Apache 2.0, streams), Chatterbox (MIT) and Kyutai TTS. Kyutai TTS takes a 10 s
  sample and matches its intonation and recording quality; Kyutai gives 450–750 ms on an L40S GPU in its own stack.
  GPT-SoVITS is popular for anime character voices. Coqui XTTS-v2's weights are non-commercial.
- **Cloud services:** ElevenLabs, Cartesia, Inworld and Gradium clone from 3–30 s of audio; some design a voice from a
  description.
- **What it costs:**
  - **delay:** the first sentence must arrive first, then the model must start speaking: 150–750 ms more;
  - **delivery:** the Realtime voice's emotion and timing are lost;
  - **interruptions:** the cut point moves to the text-to-speech stage;
  - **the mouth:** gains exact timing, since many engines report phonemes.
- **Rights:** the same as route 2. The reference must be a voice we may clone.

### 4. Another speech-to-speech provider

- **xAI's Grok Voice Agent API** follows the OpenAI Realtime protocol (`wss://api.x.ai/v1/realtime`). It takes a
  custom voice cloned from a reference clip of up to 120 s, passed as `voice` in `session.update`. Its compatibility
  would make it the cheapest provider to try. We have not checked what it does with images or our tools.
- **Inworld's** realtime speech-to-speech takes a cloned voice ID in `session.update`.
- **Hume EVI 3** speaks in designed or cloned voices, but its docs announce the TTS and EVI APIs' end on 2026-11-13.
- **OpenAI** reportedly offers cloned custom voices only to eligible customers, with a consent recording; we could not
  confirm this from OpenAI.
- **Gemini Live** offers fixed voices.

Any of these leaves the ChatGPT account that runs every call today, and with it the owner's decisions:

- the call speaks with the ChatGPT account's voice (`decisions.md`, 2026-12-04);
- the Live session alone judges a barge-in (`decisions.md`, 2026-11-19).

It would need an API key, a new protocol client and new device tests.

## Rights

- **Routes 1 and 4** change or replace the voice with one the user's own account or provider supplies. Route 4's
  cloning puts the right to the reference clip on the user.
- **Routes 2 and 3** need a target voice we may use. Miku's voice is not one: it is Crypton's product and Saki Fujita's
  voice.
- **Shipping:** we ship no voicebanks, voice models or cloned voices.
- **Credits:** the screen shows any credit a voice's terms require.

## Before this becomes a product

- **Listen to the probe's samples.** Choose a default shift and formant lift for route 1, or drop it.
- **Measure route 1 on the Echo:** its CPU beside the VRM character, and its delay in a real call.
- **Route 2 with a real voice:** train LLVC on a voice we may use, such as a licensed corpus, and listen to it.
  Fix the ONNX export, or decide how the bridge runs the model.
- **Owner decisions:**
  - Is a Vocaloid-style sound enough, or do people want a named character's voice? Which voice may we use?
  - Is a second provider (route 4) open for discussion, given the ChatGPT-account decision?

## Sources

- [VOCALOID7 overview: changes from VOCALOID6](https://www.vocaloid.com/en/learn/ln7005/)
- [A review of VOCALOID7 that summarises its EULA](https://muzer.ai/company/vocaloid) (AI training clause; secondary)
- [Hatsune Miku](https://en.wikipedia.org/wiki/Hatsune_Miku), [Saki Fujita](https://en.wikipedia.org/wiki/Saki_Fujita),
  [Vocaloid 2](https://en.wikipedia.org/wiki/Vocaloid_2) and
  [Hatsune Miku NT](https://sonicwire.com/product/virtualsinger/special/mikunt)
- [Hatsune Miku and Piapro characters](https://piapro.net/intl/en_character.html)
- [LLVC](https://arxiv.org/pdf/2311.00873), [MeanVC 2](https://github.com/ASLP-lab/MeanVC2) and
  [StreamVC](https://arxiv.org/pdf/2401.03078)
- [Kyutai TTS](https://kyutai.org/2025/07/03/tts-unmute-open-source.html) and
  [CosyVoice 2](https://arxiv.org/pdf/2412.10117)
- [Grok Voice Agent API](https://docs.x.ai/developers/model-capabilities/audio/voice-agent),
  [Hume EVI 3](https://hume.ai/blog/announcing-evi-3-api) and
  [Inworld voice cloning](https://inworld.ai/voice-cloning)
