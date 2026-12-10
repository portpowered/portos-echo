---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 9
status: evaluation spike (desk research and a host probe); not a product decision
---

# Driving the VRoid character from Vocaloid

Feedback asks to run the VRoid character's stream against Vocaloid: the character on the Echo performs a Vocaloid
song, with its mouth following the singing, and some people also want it to sound like a Vocaloid voice. This spike
asks how we could best do that.

**Recommendation: import what Vocaloid exports; do not integrate Vocaloid itself.** The user renders the song in
their own editor. The bridge takes the rendered audio and the score (MIDI with lyrics). It plays the song through the
reply path and drives the mouth from the score's notes and lyrics, not from the audio. The screen and its mouth
contract stay as they are. Generated singing, where the agent makes up a song, can come later from an open engine
that reports its own phoneme timing.

The spike's probe code stays out of the repository, as earlier spikes' did.

## What Vocaloid can and cannot give us

- **The engine is a desktop editor.** VOCALOID7 (released 2026-11-11) is a Windows and macOS editor and DAW plugin.
  We found no current public SDK for Linux or Android. The old VOCALOID API runtime and its Unity plugin are
  Windows-era redistributables, not something the Echo or the Linux bridge can run.
- **Its exports are usable.** VOCALOID7 writes its own `.vprx` project and standard MIDI (SMF), and reads the `.vpr`
  projects of VOCALOID5 and 6. Any singing editor exports the mixdown and the vocal track as WAV. MIDI with lyric
  events is the common format: VOCALOID, Synthesizer V, UTAU and OpenUtau all read or write it.
- **It cannot voice live replies.** A Vocaloid voice needs a melody and lyrics before it sings. The real-time route,
  the VOCALO CHANGER plugin (a recorded voice in, a voicebank's voice out), adds about 200 ms by Yamaha's own figure
  and runs only inside a DAW on a PC.

## Probe: can today's lip sync follow a sung vocal?

The bridge moves the mouth from the reply audio: `crates/echo-audio/src/audio_lips.rs` takes loudness for openness
and the two lowest formants for the vowel, tuned to adult speech. The probe fed that analyser, copied unchanged,
synthetic sung vowels (a harmonic source shaped by Japanese adult female formants, with a 5.5 Hz vibrato on the sung
notes). It used the pacer's 24 kHz rate and 40 ms windows, at speech pitch and at the pitches Vocaloid songs use. It
also tried a plain backing track (a pad, a bass and a hi-hat) mixed under the voice.

| Voice | Pitch | Vowel right, dry | Right, backing 6 dB under | Right, backing level with the voice |
| --- | --- | --- | --- | --- |
| Speech, low | 120 Hz | 80% | 82% | 56% |
| Speech, female | 210 Hz | 60% | 32% | 29% |
| Sung E4 | 330 Hz | 51% | 53% | 56% |
| Sung A4 | 440 Hz | 60% | 60% | 60% |
| Sung E5 | 660 Hz | 20% | 20% | 22% |
| Sung A5 | 880 Hz | 4% | 11% | 26% |

- **High notes defeat the formant search.** Above about 600 Hz a voice's harmonics are wider apart than its formants
  are wide, so the probes find harmonics, not formants. The analyser then names no vowel, or calls `o` and `u` an
  `a`. Vocaloid melodies sit much of the time between 400 and 900 Hz.
- **A mix opens the mouth with no one singing.** The backing track alone held the mouth 74% open on average and
  named a vowel in 39% of windows. Lip sync from a full song mix is not usable; it needs the vocal alone.
- **The vowels were synthetic, not a Vocaloid render.** We bought no voicebank. Real renders add consonants and
  breath, which make the audio route worse, not better.

The score has none of these problems. A Japanese lyric names its vowel outright (each kana's vowel, such as `ka` to
`a`), the note gives the timing, and the five shapes the screen draws (`a`, `i`, `u`, `e`, `o`) are the Japanese
vowels. English lyrics carry phonemes in the score; their vowels map onto the same five shapes.

## Options

| Option | What it does | Runs where | Verdict |
| --- | --- | --- | --- |
| A. Song import | WAV plus MIDI lyrics in; the bridge plays it, the score moves the mouth, the lyrics become captions | Echo bridge | **Do first** |
| B. Audio-only songs | Lip sync from the WAV with no score | Echo bridge | Only with a vocal stem and a singing-aware analyser; below A |
| C. Generated singing | The agent writes lyrics and a melody; an open engine sings them and reports phoneme timing | A PC or Port OS host | Later; VOICEVOX's song API or DiffSinger |
| D. Vocaloid voice for speech | Live replies converted to a voicebank's timbre | A PC with a DAW, or RVC | No: 90–200 ms more delay, and voicebank licences rarely allow training |

### A. Song import

- **Input:** a rendered mixdown and either a MIDI file with lyric events or a vocal-only WAV as a fallback. The
  importer reads SMF lyric meta events first. A later step can read `.vpr` (zipped JSON), OpenUtau's `.ustx` and
  Synthesizer V's `.svp`, which keep per-note phonemes.
- **Mouth:** a pure function turns notes into the existing 50 Hz `MouthSample` stream (`open`, `vowel`). The rules:
  - the vowel comes from the lyric;
  - openness comes from note velocity and length: sustained notes wide open, short notes part open;
  - the mouth closes for `m`, `b` and `p` and between phrases;
  - consonants start 30–60 ms before the note, since Vocaloid moves consonant onsets ahead so the vowel lands on the
    beat.

  Every sample is known before playback, so the batches can lead the audio by the usual delay.
- **Playback:** the song goes through the reply pacer like reply audio, so mouth, captions and audio share one clock.
  The mouth contract (`crates/echo-screen-contract/src/screen_mouth.rs`) needs no change. The A2UI `AudioPlayer`
  plays in the WebView instead, off the bridge's clock, so it is the wrong path for a synced performance.
- **Captions:** lyric phrases become caption events on the score's timing, under the existing two-line rules.
- **Stopping:** an explicit stop ends the song at once, as for any reply.
- **Commands:** load, play and stop are Port OS endpoint commands, so the feature can be tested over the websocket
  without the agent.

### C. Generated singing, later

For "sing me something" with no file, the agent writes lyrics and a melody, and an open engine sings them:

- **VOICEVOX** has had a song mode since 0.16. Its engine is local HTTP and returns frame-level phoneme timing, which
  gives the mouth exact timing. Each character has its own terms, which require a credit such as
  `VOICEVOX:<character>`.
- **DiffSinger** (through OpenUtau) is an open-source alternative. Each voicebank sets its own licence.

Neither engine fits on the Echo beside the character: the VRM already costs 0.9–1.3 cores (`vrm-character.md`). Either
would run on the operator's PC or a Port OS host and hand the bridge the same WAV and timing as option A, so C reuses
everything A builds.

## Rights

We ship no voicebanks, songs or characters; users bring their own:

- **Rendered singing:** Vocaloid voicebank EULAs let the person who rendered a song use the audio.
- **Characters:** a Vocaloid character's name and image are separate. For example, Crypton's Piapro characters come
  under their character guidelines, and the illustrations are CC BY-NC.
- **The VRM model:** its own licence is the VRM meta's, which the pack's licence check already reads.

Public streaming of a performance is the user's matter. The screen should still show any credit an engine's terms
require.

## Before this becomes a product

- **Heat:** a four-minute song is the long run the VRM spike did not measure. Measure heat and CPU while the character
  sings for five minutes.
- **Owner decisions:**
  - Is the ask "perform songs" (A) or "speak in a Vocaloid voice" (D)? This spike assumes A, and advises against D.
  - Where do songs come from: a file sent through a Port OS endpoint command, an A2UI upload, or a folder on the
    operator's PC?
  - Should the agent make up songs (C)? Which engine is the default?

## Sources

- [VOCALOID7 overview: changes from VOCALOID6](https://www.vocaloid.com/en/learn/ln7005/) and the
  [VOCALOID7 reference manual](https://rsc-net.vocaloid.com/assets/pdf_files/cc/VOCALOID_Reference_Manual_ENG.pdf)
  (file formats)
- [VOCALO CHANGER plugin](https://www.vocaloid.com/en/vcplugin/) and the
  [Vocaloid support FAQ](https://www.vocaloid.com/en/support/faq/770) (latency)
- [VOICEVOX engine](https://github.com/VOICEVOX/voicevox_engine) and the
  [0.16 song-mode announcement](https://forest.watch.impress.co.jp/docs/news/1567478.html)
- [OpenUtau](https://www.github.com/fishaudio/OpenUtau), with DiffSinger support
- [Piapro: for creators](https://piapro.net/intl/en_for_creators.html)
- [Low-latency real-time voice conversion on CPU](https://arxiv.org/pdf/2311.00873) (RVC streaming latency)
