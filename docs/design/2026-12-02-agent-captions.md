---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 2
status: proposed implementation plan; owner questions answered 2026-12-02 (section 8)
---

# Captions of the agent's speech on the Echo screen

While the agent talks, the screen shows what it is saying in a strip at the bottom, in time with the
audio. Chinese, Japanese and Korean captions carry their readings above the text in standard ruby
layout: pinyin with tone marks over hanzi, hiragana over kanji, romanization over hangul.

No new speech recognition is needed. The Live session already sends the assistant's own transcript
(`thread/realtime/transcript/delta` and `.../done`, role `assistant`) and the bridge already parses it
into `Notice::Transcript` ([`bridge_voice.rs`](../../crates/echo-bridge/src/bridge_voice/bridge_voice.rs)).
Today [`voice_view.rs`](../../crates/echo-bridge/src/bridge_voice/voice_view.rs) drops it, by design:
transcript bodies never go to the trace. That rule stays. Captions take a separate path that reaches
only the loopback screen.

## 1. Architecture

```mermaid
flowchart LR
  L[Live session] -- "transcript/delta role=assistant" --> V[voice loop]
  L -- reply PCM --> V
  V -- "piece + audio anchor (try_send)" --> C[caption task]
  P[reply pacer] -- "handed position (watch)" --> C
  C -- "sentence text" --> R[echo-ruby annotator]
  R -- segments --> C
  C -- "caption event" --> S[echo-screen-server]
  S -- "SSE event: caption" --> G[screen page caption strip]
  V --> P
```

Captions follow the lip-sync pattern that already exists, not the frame pattern:

- **Side channel, not a state.** Lip sync is a named `mouth` SSE event that consumes no frame sequence
  number and is ignored by pages that do not ask for it
  ([`screen_mouth.rs`](../../crates/echo-screen-contract/src/screen_mouth.rs)). Captions are a named
  `caption` event on the same stream. A new `UiState` variant would replace the face; a side channel
  draws over whatever is showing.
- **Timed to the speaker, not to the network.** Text arrives ahead of the sound: the jitter cushion,
  the device lead and `screen.mouth_delay_ms` all sit between them. Lip samples are stamped on the
  pacer's hand-off clock plus `mouth_delay_ms` (ADR 0036, A2 reply pacing). Captions use the same
  clock, so text and mouth move together.
- **Never waits on the voice path.** The voice loop only records an anchor and `try_send`s the piece.
  Annotation, buffering and publication happen on a caption task. A full queue drops the piece and
  counts it; audio is never delayed for a caption.
- **No text in the trace.** The caption task records structure only (section 6).

### 1.1 Anchoring text to audio

The transcript carries no timing, so each piece is anchored to the audio stream itself:

1. When an assistant `transcript/delta` arrives, the voice loop reads the pacer's count of reply audio
   received so far (in 20 ms frames) and sends `(anchor, text)` to the caption task.
2. The pacer publishes the position of the last frame handed to the Echo, and its hand-off time, on a
   `watch` channel each time it hands a frame.
3. The caption task releases a piece once the handed position reaches its anchor, stamped
   `at_ms = hand-off + mouth_delay_ms` on the sender clock that lip batches use.

So a piece appears as the audio received alongside it starts to play. A barge-in cut clears the
pacer's ring: anchors past the cut are discarded, so **the screen never shows words the Echo did not
say**. The 2026-11-18 stream-order rule still applies: assistant text after a cut and before the
replacement's first item belongs to the cut utterance and is ignored.

The lead between a piece's arrival and its release is recorded (`lead_ms`, section 6) so the first
device run shows whether the anchor is early or late, and by how much.

### 1.2 Sentences, lines and clearing

- The caption task keeps the current sentence and re-sends it whole on each released piece
  (replace, not append). This lets the annotator see whole words even when a delta splits one.
- A sentence ends at `。！？.!?` or a newline, or at `transcript/done`. The strip shows the current
  sentence and the one before it, at most two lines; older text scrolls off.
- The strip clears `caption_linger_ms` after the reply's last audio plays (default 2500), on a
  barge-in cut immediately, on mute, on run end and on any state that hides the face (link code,
  sign-in, error, approval).
- A reply with no audio shows nothing. Delegated fillers ("let me check") are spoken, so they caption
  like any other speech.

## 2. Contract: `echo-screen-contract::caption`

Its own change, made by the coordinator, before any implementation (rules, "Contracts before
implementations"). Shape, for review:

```rust
/// One caption update. Sent on the sender's clock, like mouth batches.
pub struct CaptionEvent {
    pub sent_ms: u64,
    /// When the text should appear: when its audio is heard.
    pub at_ms: u64,
    pub body: CaptionBody,
}

#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptionBody {
    /// The whole current sentence, replacing any earlier copy of sentence `line`.
    Line { line: u64, lang: CaptionLang, segments: Vec<CaptionSegment>, done: bool },
    /// Remove every line.
    Clear,
}

/// Plain text, or text with its reading drawn above it.
pub struct CaptionSegment {
    pub text: String,
    pub reading: Option<String>,
}

#[serde(rename_all = "kebab-case")]
pub enum CaptionLang { Und, Ja, ZhHans, ZhHant, Ko }
```

- Segments, never HTML. The page builds `<ruby>`/`<rt>` nodes itself; caption text is always inert.
- `lang` is required because Han characters are unified in Unicode: the page sets the `lang`
  attribute so the font picks Japanese, Simplified, Traditional or Korean glyph forms.
- A line is capped (for example 512 bytes of text, 128 segments); the sender splits longer ones.
- Wire tests as in `screen_mouth.rs`: stable JSON, unknown fields ignored, unknown tags rejected.
- `schemas/screen/*.json` and `web/screen/src/model.ts` are regenerated by `tools/screen-schema.mjs`.

## 3. Readings: `echo-ruby`

A new library crate with no network, hardware or async: text in, segments out.

```rust
pub trait Annotator { fn annotate(&self, sentence: &str) -> (CaptionLang, Vec<Segment>); }
```

**Language from the script.** Kana anywhere in the sentence means Japanese. Hangul means Korean. Han
characters alone mean Chinese (Simplified or Traditional from the characters, Simplified when
ambiguous). Anything else is `und` and gets no readings. A future voice-language setting can force
the choice.

| Language | Text | Reading | Granularity | Candidate data (checked in phase 0, section 7) |
| --- | --- | --- | --- | --- |
| Japanese | kanji runs only; kana and okurigana stay bare (in 食べる only 食 gets た) | hiragana | per word, then trimmed to the kanji | morphological analyser with a reading dictionary, e.g. `lindera` + IPADIC or UniDic |
| Chinese | each hanzi | pinyin with tone marks (nǐ hǎo) | per character, chosen per word so 银行 gives háng and 行走 gives xíng | word segmenter + phrase pinyin data, e.g. `jieba-rs` + `pinyin-data`/`phrase-pinyin-data`, or CC-CEDICT |
| Korean | each hangul word (eojeol) | Revised Romanization (annyeonghaseyo over 안녕하세요) | per word, so sound changes across syllables come out right (같이 gives gachi) | rule-based romanizer; any hanja first become their hangul reading through a hanja-to-hangul table, e.g. libhangul's `hanja.txt` |

Readings will sometimes be wrong for names and rare words; that is acceptable for captions. The
annotator never fails a caption: on any internal error it returns the sentence as one bare segment.

**The dictionaries are built in** (owner, 2026-12-02). They are compiled into `echo-bridge`, so
readings work offline from the first sentence with nothing to download or verify at run time. The
bridge runs on the Echo, so size counts in flash and RAM: the phase 5 pull request reports the
binary growth and resident memory per language, and prefers the smallest dictionary that passes the
golden sentences. Each language's data loads lazily on the first sentence in that language, straight
from the binary's read-only data without a copy where the format allows.

Annotation runs on the caption task, one sentence at a time, well off the audio path.

## 4. Bridge

- **`bridge_runtime::bridge_captions`** (new): the caption task. Inputs: a bounded `(anchor, text,
  done)` channel from the voice loop and the pacer's handed-position `watch`. Owns the sentence
  buffer, the pending anchors, the annotator and a `CaptionSender`. Mirrors `Lips`: its sink never
  waits and reports whether any screen took the event.
- **Voice loop** ([`bridge_voice.rs`](../../crates/echo-bridge/src/bridge_voice/bridge_voice.rs)): in
  the `Event::Transcript` arm, for role `assistant`, read the pacer's received position and
  `try_send`. The `Notice::Transcript` arm in `voice_view.rs` stays a no-op.
- **Pacer** (`echo-sub-pacer`): expose the received-frame count and the last handed position and
  time. The cut and `RemoteEnd` paths already clear the ring; they also bump a generation so the
  caption task drops anchors from before the cut. Any new pacer input variant goes through the same
  review as the A2 pacer variants (ADR 0036).
- **Screen** ([`bridge_screen.rs`](../../crates/echo-bridge/src/bridge_runtime/bridge_screen.rs)):
  `captions(config)` next to `lips(config)`, returning `None` with no screen or with captions off.
  Mute, run end and face-hiding states send `Clear`.
- **Config** (`[screen]`, documented in `docs/configuration.md` and `examples/bridge.example.toml`):

  | Key | Default | Meaning |
  | --- | --- | --- |
  | `captions` | `true` | Show the agent's speech at the bottom of the screen. |
  | `caption_readings` | `"auto"` | `"auto"` adds ruby readings to Chinese, Japanese and Korean lines; `"off"` never does. |
  | `caption_linger_ms` | `2500` | How long the last line stays after the reply's audio ends. |

  Pinyin with tone marks and Korean romanization are fixed choices, not settings.

  `captions` and `caption_readings` also appear in Settings (settings v2), so they can be switched
  on the device without editing the file.

## 5. Screen server and page

**Server** (`echo-screen-server`): a `CaptionSender` next to `MouthSender`. Clients ask for captions
with `?captions=1` on the events URL, as `mouthEvents()` adds `?mouth=1`. Captions share the
client's bounded frame queue with a reserve like `MOUTH_RESERVE`; a full queue drops the caption, not
a frame. A newer `Line` for the same `line` supersedes a queued one.

**Page** (`web/screen/src/captions.ts`, new):

- Decode with the generated validator (`decodeCaption` next to `decodeMouth` in `decoder.ts`).
- Learn the sender-clock offset as `Lips` does in `packs/mouth.ts`; move that logic into a shared
  `sender-clock.ts` that both use. Show each event at its `at_ms`.
- Render each segment as a text node, or as
  `<ruby>text<rp>(</rp><rt>reading</rt><rp>)</rp></ruby>`, built with `createElement` and
  `textContent`. Set `lang` on the line.
- Ask for captions on every page, with or without a screen pack; the strip is independent of the
  pack's mouth support.

**Layout** (960x600 CSS px):

- Fixed strip at the bottom, between the corners, clear of the bottom-right corner clock in pack mode
  and above the centred home clock (`.home-clock`, `bottom: 24px`).
- At most two lines, newest at the bottom; the strip grows upward to fit the ruby line.
- `ruby-position: over`; `rt` at 0.5em; line height leaves room for the `rt` line so readings never
  overlap the line above.
- Legible over any pack art: a translucent backing or text shadow from the page's own palette (packs
  keep their own colours; the strip is page chrome).
- Fade in and out; respect `prefers-reduced-motion`.
- Hidden while Settings is open.

**Fonts.** The Echo's WebView may not have CJK fonts. Probe `/system/fonts` on the device first
(section 7, phase 0). If they are missing, build subset Noto Sans CJK (SIL OFL 1.1) into the binary
like the dictionaries, serve it from the screen origin as Manrope is, and list it in `@font-face`
with `unicode-range` so Latin pages never load it.

## 6. Trace and privacy

- One structure-only event per reply, `caption.reply`: `lines`, `pieces`, `dropped`, `annotated`
  (lines with readings), `lang` (set of languages seen), `lead_ms` (p50/max from arrival to
  release), `taken` (whether any screen took them). Never text, readings or lengths of individual
  pieces.
- A unit test writes a reply with a distinctive sentence through the bridge and asserts the trace
  bytes never contain it.
- Caption text exists only in memory, on the loopback screen stream and on the page. No logging.

## 7. Implementation plan

Each phase is one pull request with its own acceptance. Product phases run as factory lanes; the
contract phase is the coordinator's.

| Phase | Change | Depends on | Acceptance |
| --- | --- | --- | --- |
| 0 | Probes: CJK fonts on the Echo (read-only, coordinator), dictionary and font licences and sizes. Owner answers are already recorded (section 8). | none | Font probe result in `baselines.md`; licences acceptable for a binary in a public repository. |
| 1 | Contract: `caption` module in `echo-screen-contract`, schemas, regenerated `model.ts`. | 0 | Wire tests pass; `tools/screen-schema.mjs` check is clean. |
| 2 | Screen server: `CaptionSender`, `?captions=1`, queue reserve and supersede. | 1 | Server tests: only asking clients receive captions; a full queue drops captions, never frames. |
| 3 | Bridge captions without readings: pacer positions, caption task, anchors, sentence buffer, clearing, config keys, `caption.reply`. | 1 | Voice tests with scripted transcript and audio: text released at hand-off + delay; nothing shown past a cut; clear on mute/end/linger; trace has no text. |
| 4 | Page caption strip, shared sender clock, ruby-capable renderer (works with bare segments), Settings toggles. | 1 | Chromium fixture tests; render snapshots at 960x600 for one and two lines, with and without a pack, clock unobstructed. |
| **C1** | **Plain captions ship.** Device check through the Ring camera (coordinator): ask a question, snapshot shows the caption during the answer and clears after. | 2, 3, 4 | Snapshot plus `caption.reply` in the trace. |
| 5 | `echo-ruby`: script detection, Japanese, Chinese and Korean annotators, built-in dictionaries. | 0 | Golden sentences per language, including 今日 → きょう, 食べる okurigana, 银行/行走 with tone marks, 안녕하세요 → annyeonghaseyo, 같이 → gachi; malformed input returns one bare segment; binary growth and resident memory reported. |
| 6 | Readings wired in: caption task calls `echo-ruby`, `caption_readings`, built-in font if phase 0 found none. | 3, 5 | Voice test with a Japanese, a Chinese and a Korean reply shows ruby segments; with `caption_readings = "off"`, bare segments. |
| 7 | Page ruby styling and CJK fonts. | 4, 6 | Render snapshots for ja, zh-Hans, zh-Hant and ko with readings, at 960x600. |
| **C2** | **Ruby captions ship.** Device check: a Japanese, a Chinese and a Korean answer, snapshot shows readings. | 6, 7 | Snapshots plus trace. |

Phases 2, 3 and 4 can run in parallel after phase 1. Phase 5 can start right after phase 0 and run
alongside 2 to 4.

## 8. Owner decisions (2026-12-02)

1. **Korean:** Revised Romanization over hangul.
2. **Chinese:** pinyin with tone marks.
3. **Dictionaries:** built into the binary.
4. **Default:** captions are a config setting (`screen.captions`), on by default.
5. **The user's own words:** never shown, for now.
6. **Length:** the last two sentences.
