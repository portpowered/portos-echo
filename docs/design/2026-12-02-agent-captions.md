---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 8
status: implementation plan; owner questions answered 2026-12-02 (section 8); end-to-end acceptance added 2026-12-03 (section 7); CJK font probe done 2026-12-03 (section 5); subtitle pacing, no omission and staying up redesigned 2026-12-08 (section 1.2)
---

# Captions of the agent's speech on the Echo screen

While the agent talks, the screen shows what it is saying in a strip at the bottom, in time with the
audio. Chinese, Japanese and Korean captions carry their readings above the text in standard ruby
layout: pinyin with tone marks over hanzi, hiragana over kanji, romanization over hangul.

No new speech recognition is needed. The Live session already sends the assistant's own transcript
(`thread/realtime/transcript/delta` and `.../done`, role `assistant`) and the bridge already parses it
into `Notice::Transcript` ([`bridge_voice.rs`](../../crates/echo-bridge-voice-session/src/bridge_voice/bridge_voice.rs)).
Today [`voice_view.rs`](../../crates/echo-bridge-voice-session/src/bridge_voice/voice_view.rs) drops it, by design:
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
  counts it; audio is never delayed for a caption. The caption task, not the voice loop, waits for
  the screen server's lock when it sends, so a clear is never lost to a frame published that
  instant (mute publishes its own frame as its clear is sent).
- **No text in the trace.** The caption task records structure only (section 6).

### 1.1 Anchoring text to audio

The transcript carries no timing, so each piece is anchored to the audio stream itself:

1. When an assistant `transcript/delta` arrives, the voice loop reads the pacer's count of reply audio
   received so far (in 20 ms frames) and sends `(anchor, text)` to the caption task.
2. The pacer publishes the position of the last frame handed to the Echo, and its hand-off time, on a
   `watch` channel each time it hands a frame.
3. The caption task takes a piece into its events once the handed position passes its anchor (or
   the reply settles), and shows each event by the estimate of when its words are heard (section
   1.2), on the sender clock that lip batches use.

The pacer may hand audio well ahead of its sound, so the strip times events by what is heard:
the handed position less the audio still to play, `heard_ms - now`. A barge-in cut clears the
pacer's ring: anchors past the cut are discarded, so **the screen never shows words the Echo did not
say**. The 2026-11-18 stream-order rule still applies: assistant text after a cut and before the
replacement's first item belongs to the cut utterance and is ignored.

The lead between a piece's arrival and its release is recorded (`lead_ms`, section 6) so the first
device run shows whether the anchor is early or late, and by how much.

### 1.2 Events, pacing and clearing (redesigned 2026-12-08)

The owner reported on 2026-12-08 that "the subtitles come in faster than the agent is talking":
the strip grew each sentence word by word as pieces were released and showed its whole text seconds
before its last word was said (a three-sentence reply measured 2.7 s and 5.4 s early on its first
words, and its sentences whole 5.5 s and 8.0 s before their last words). The owner added that
showing a caption a little before it is said is fine, but each section must be readable. So the
strip now follows subtitling practice: pop-on events, each a whole linguistic unit, held for the time
it takes to read.

- **Pop-on events, never word by word.** The caption task cuts the transcript into events at
  sentence ends (`。！？.!?`, a newline, or `transcript/done`), and a sentence too long for one event
  at clause marks (`,;:` and their CJK forms, dashes), then between words, then between characters
  (BBC Subtitle Guidelines; Ofcom's guidance on subtitling quality: break at linguistic units). An
  event is at most two lines of the script's line length: 42 characters a line for Latin, 16 for
  Chinese and Korean, 13 for Japanese, so 84, 32, 32 and 26 characters an event (Netflix Timed Text
  Style Guide). The strip shows one event at a time; the next replaces it whole (a `Clear` and the
  `Line` at the same `at_ms`).
- **Nothing is ever left out.** Every character of the transcript shows, in order, in some event:
  a long sentence becomes several events, never a clipped or skipped one. When the voice runs
  ahead of reading, the next events whose audio has started join the current one while they fit
  its two lines; past that, each event still shows for its reading time. Only a queue of more than
  64 events waiting (the transcript minutes ahead of its audio) skips the newest and counts it
  (`skipped`).
- **Shown with its audio, held for its reading time.** An event shows when its first word is
  estimated to be heard, up to 300 ms early: the estimate is where its anchor falls in the audio
  plus the share of that audio its earlier words take, at a learned speaking rate (defaults 67, 200,
  133 and 143 ms a character for Latin, Chinese, Japanese and Korean, learned per reply from what
  was said and heard). It stays at least its reading time, `chars / cps` between 833 ms and 7 s
  (17 characters a second for Latin, 9 for Chinese, 8 for Japanese, 12 for Korean; Netflix's 5/6 s
  minimum and 7 s maximum), and gives way after 7 s even while the audio stalls.
- **The last event stays until the agent talks again** (owner, 2026-12-08: "the subtitles should
  stay in frame until the agent talks again"). The user speaking, a barge-in cut and the reply's
  end clear nothing: the last event stays until the next reply's first event replaces it. A cut
  stops the cut reply's later events from showing; what is on screen stays.
- **Only three things clear the strip.** Mute, at once; a state that covers the face (link code,
  sign-in, error, approval), at once; and the call's end, `caption_linger_ms` (default 2500) after
  it. Turning captions off in Settings applies when the bridge restarts at the next idle boundary,
  so the call's end clears the strip then.
- Words said, or whose audio is handed, while the face is muted or hidden never show, and never
  join the words after them. Mute is ordered on the voice path: the voice loop stamps each piece
  and each hand-off with the face the screen showed, and the handed-position `watch` keeps the
  highest position handed off-face in its generation. The piece stamp matters because the pacer may
  hold words said while muted until after the unmute. The caption task reads the face before it
  applies any piece or hand-off, so its face is never older than a stamp it applies, however late
  it runs.
- A reply with no audio shows nothing. Delegated fillers ("let me check") are spoken, so they caption
  like any other speech.

## 2. Contract: `echo-screen-contract::caption`

Its own change, before any implementation (rules, "Contracts before implementations"). As merged
(`crates/echo-screen-contract/src/screen_caption.rs`; a segment is a tagged `text` or `ruby` rather
than an optional reading, because the page's generated validator has no optional fields):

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
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptionSegment {
    Text { text: String },
    Ruby { text: String, reading: String },
}

#[serde(rename_all = "kebab-case")]
pub enum CaptionLang { Und, Ja, ZhHans, ZhHant, Ko }
```

- Segments, never HTML. The page builds `<ruby>`/`<rt>` nodes itself; caption text is always inert.
- `lang` is required because Han characters are unified in Unicode: the page sets the `lang`
  attribute so the font picks Japanese, Simplified, Traditional or Korean glyph forms.
- A line is capped at 512 bytes of text and 128 segments (`MAX_LINE_BYTES`, `MAX_LINE_SEGMENTS`,
  `CaptionBody::fits`); the sender splits longer ones.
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

| Language | Text | Reading | Granularity | Data (phase 0, section 3.1) |
| --- | --- | --- | --- | --- |
| Japanese | kanji runs only; kana and okurigana stay bare (in 食べる only 食 gets た) | hiragana | per word, then trimmed to the kanji | IPADIC word table, longest match |
| Chinese | each hanzi | pinyin with tone marks (nǐ hǎo) | per character, chosen per word so 银行 gives háng and 行走 gives xíng | Unihan readings plus a phrase table, longest match |
| Korean | each hangul word (eojeol) | Revised Romanization (annyeonghaseyo over 안녕하세요) | per word, so sound changes across syllables come out right (같이 gives gachi) | rule-based romanizer; any hanja first become their hangul reading through Unihan `kHangul` |

Readings will sometimes be wrong for names and rare words; that is acceptable for captions. The
annotator never fails a caption: on any internal error it returns the sentence as one bare segment.

**The dictionaries are built in** (owner, 2026-12-02). They are compiled into `echo-bridge`, so
readings work offline from the first sentence with nothing to download or verify at run time. The
bridge runs on the Echo, so size counts in flash and RAM: the phase 5 pull request reports the
binary growth and resident memory per language, and prefers the smallest dictionary that passes the
golden sentences. Each language's data loads lazily on the first sentence in that language, straight
from the binary's read-only data without a copy where the format allows.

Annotation runs on the caption task, one sentence at a time, well off the audio path.

### 3.1 Data and licences (phase 0)

Phase 0 checked the candidates offline on 2026-12-02. A morphological analyser or a word segmenter
is not needed: a greedy longest match over a word table gives the golden sentences, and the analysers'
own dictionaries are far larger than the tables below (lindera's IPADIC is tens of megabytes resident).
So `echo-ruby` adds no crate dependency; it reads compact tables generated from these sources:

| Language | Source | Licence | What is kept | Size in the binary (measured) |
| --- | --- | --- | --- | --- |
| Japanese | mecab-ipadic 2.7.0-20070801 | NAIST/ICOT notice licence: use, copy and distribution allowed with the notice and the no-warranty paragraphs | every entry with a kanji, its lowest-cost reading, aligned to each kanji run; person and organisation names and rare place names dropped; conjugated forms that add nothing to a shorter entry dropped | about 114,000 entries, about 1.7 MB (kana stored one byte each) |
| Chinese | Unihan `kMandarin` (Unicode 18) | Unicode-3.0 | the customary reading of each hanzi | about 27,000 characters, about 0.25 MB |
| Chinese | `phrase-pinyin-data` `pinyin.txt` (from `hotoo/pinyin` and `python-pinyin`) | MIT | only phrases in which a character's reading differs from its customary one (银行 háng); its CC-CEDICT and zdic files are not used | about 9,800 phrases, about 0.25 MB |
| Chinese | Unihan `kSimplifiedVariant`, `kTraditionalVariant` | Unicode-3.0 | which characters exist only in Traditional or only in Simplified | small |
| Korean | Unihan `kHangul` | Unicode-3.0 | the hangul reading of each hanja | about 8,500 characters, under 0.1 MB |
| Korean | none | none | Revised Romanization is rules in code | none |
| Fonts | none: the Echo's own `NotoSansCJK-Regular.ttc` (probed 2026-12-03, `baselines.md`) | not bundled | nothing | none |

The generator and the upstream checksums live with the data in `crates/echo-ruby/data/`; the
licence texts go to `NOTICE` and `third_party/`. Sizes are before the armv7 build; the phase 5 pull
request reports the stripped armv7 growth. The tables are sorted, newline-separated UTF-8 searched
in place, so a lookup touches a few pages of read-only data and nothing is copied to the heap.

## 4. Bridge

- **`bridge_runtime::bridge_captions`** (new): the caption task. Inputs: a bounded `(anchor, text,
  done)` channel from the voice loop and the pacer's handed-position `watch`. Owns the sentence
  buffer, the pending anchors, the annotator and a `CaptionSender`. Its sink waits for the server's
  lock, never for a stream, and reports how many screens took the event and whether any asked for
  it; a screen that asked and did not take it counts as dropped.
- **Voice loop** ([`bridge_voice.rs`](../../crates/echo-bridge-voice-session/src/bridge_voice/bridge_voice.rs)): in
  the `Event::Transcript` arm, for role `assistant`, read the pacer's received position and
  `try_send`. The `Notice::Transcript` arm in `voice_view.rs` stays a no-op.
- **Pacer** (`echo-sub-pacer`): expose the received-frame count and the last handed position and
  time. The cut and `RemoteEnd` paths already clear the ring; they also bump a generation so the
  caption task drops anchors from before the cut. The generation carries why it moved (`Reset`:
  `Cut` for a barge-in, `End` for the remote end, a new run or the port closing); only `End` clears
  the strip. Any new pacer input variant goes through the same
  review as the A2 pacer variants (ADR 0036).
- **Screen** ([`bridge_screen.rs`](../../crates/echo-bridge-voice-session/src/bridge_screen.rs)):
  `captions(config)` next to `lips(config)`, returning `None` with no screen or with captions off.
  Mute, the call's end and face-hiding states send `Clear`.
- **Config** (`[screen]`, documented in `docs/configuration.md` and `examples/bridge.example.toml`):

  | Key | Default | Meaning |
  | --- | --- | --- |
  | `captions` | `true` | Show the agent's speech at the bottom of the screen. |
  | `caption_readings` | `"auto"` | `"auto"` adds ruby readings to Chinese, Japanese and Korean lines; `"off"` never does. |
  | `caption_linger_ms` | `2500` | How long the last caption stays after the call ends. Within a call it stays until the next reply's first caption replaces it. |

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

**Settings.** A Captions section (Settings V2) edits `screen.captions` and `screen.caption_readings`
through an optional `settings.screen` object; a save writes only the changed leaves to
`settings.toml`, and the bridge applies them when it restarts at the next idle boundary. A Clock section
beside it (owner 2026-12-04) edits `screen.clock` the same way; that one applies at once.

**Layout** (960x600 CSS px):

- Fixed strip at the bottom, between the corners, clear of the bottom-right corner clock in pack mode
  and above the centred home clock (`.home-clock`, `bottom: 24px`).
- At most two lines, newest at the bottom; the strip grows upward to fit the ruby line. The
  bridge sends events that fit two lines at the line lengths of section 1.2. A caption that still
  needs more lines at the page's width is set smaller, down to 20 px, and past that the strip grows;
  it is never clipped (owner, 2026-12-08: a long line was omitted, because the strip's two-line
  `max-height` and `overflow: hidden` kept only its newest words).
- `ruby-position: over`; `rt` at 0.5em; line height leaves room for the `rt` line so readings never
  overlap the line above. The ruby line height (2) is set on each line, since the page's own `p` rule
  (28 px, 1.4) would otherwise win, and a ruby strip pads its top 4 px: the line box holds only a
  reading's em box, and the rest of its font's ascent must not be clipped (phase 7, measured in the
  CJK render rubric).
- Legible over any pack art: a translucent backing or text shadow from the page's own palette (packs
  keep their own colours; the strip is page chrome).
- Fade in and out; respect `prefers-reduced-motion`.
- Hidden while Settings is open.

**Fonts.** The probe is done (2026-12-03, `baselines.md`, "CJK fonts on the Echo"): the Echo has
`/system/fonts/NotoSansCJK-Regular.ttc`, and `/system/etc/fonts.xml` maps `ja`, `ko`, `zh-Hans` and
`zh-Hant` to its four faces, with Noto Serif CJK as the serif fallback. So no font is built into the
binary: the page sets `lang` on each line and the WebView's system fallback picks the Japanese,
Korean, Simplified or Traditional glyph forms. If that font is ever missing, the page fails visibly
rather than drawing tofu boxes (phase 7): before it shows a `ja`, `zh-Hans`, `zh-Hant` or `ko` line,
the strip draws each CJK character, readings included, on a small canvas in the strip's font and
compares it with U+10FFFD, a code point no font covers. A character that draws the same is missing,
and the line becomes a short Latin notice, "Japanese caption: this screen has no font for it",
marked `data-font-missing`. The notice, not the readings, because Japanese readings are kana and
need the same font, and with `caption_readings = "off"` a line has no readings at all.

## 6. Trace and privacy

- One structure-only event per reply, `caption.reply`: `lines` (events shown), `pieces`,
  `dropped`, `skipped` (events past the 64-event queue cap), `joined` (events joined to the one
  before because the voice ran ahead of reading), `annotated` (lines with readings), `lang` (set of
  languages seen), `lead_ms` (p50/max from arrival to release), `shown_ms` (min/p50/max time each
  event stayed), `cps` (p50/max characters a second), `behind_ms` and `ahead_ms` (p50/max an event
  showed after or before its words' estimated start), `taken` (whether any screen took them),
  `cleared` (what cleared the strip while the reply's row was open: `mute`, `end` or `hidden`).
  A row closes once the reply has settled and its last event has stayed its reading time; that event
  stays on screen. Never text, readings or lengths of individual pieces.
- A unit test writes a reply with a distinctive sentence through the bridge and asserts the trace
  bytes never contain it.
- Caption text exists only in memory, on the loopback screen stream and on the page. No logging.

## 7. Implementation plan

Each phase is one pull request with its own acceptance. The owner moved the work to one direct
subagent on 2026-12-02 (not factory lanes); the contract phase is still its own pull request, as the
rules require.

The owner added on 2026-12-03 that every phase must prove the feature works end to end, not only in
unit tests: each product phase extends the full-stack test in section 7.1, which stays green from
phase 3 on, and the T5 recipe in section 7.2 is the device check.

| Phase | Change | Depends on | Acceptance |
| --- | --- | --- | --- |
| 0 | Probes: CJK fonts on the Echo (read-only, coordinator, commands in section 7.2), dictionary and font licences and sizes (section 3.1). Owner answers are already recorded (section 8). | none | Font probe result in `baselines.md`; licences acceptable for a binary in a public repository (section 3.1). |
| 1 | Contract: `caption` module in `echo-screen-contract`, schemas, regenerated `model.ts`. | 0 | Wire tests pass; `tools/screen-schema.mjs` check is clean. |
| 2 | Screen server: `CaptionSender`, `?captions=1`, queue reserve and supersede. | 1 | Server tests: only asking clients receive captions; a full queue drops captions, never frames. |
| 3 | Bridge captions without readings: pacer positions, caption task, anchors, sentence buffer, clearing, config keys, `caption.reply`. Adds `make e2e-captions` (section 7.1) with the stream observer. | 1, 2 | Voice tests with scripted transcript and audio: text released at hand-off + delay; nothing shown past a cut; clear on mute/end/linger; trace has no text. `make e2e-captions` passes its stream assertions (section 7.1, items 1 to 7). |
| 4 | Page caption strip, shared sender clock, ruby-capable renderer (works with bare segments), Settings toggles. Extends `make e2e-captions` with headless Chromium. | 1, 3 | Chromium fixture tests; render snapshots at 960x600 for one and two lines, with and without a pack, clock unobstructed. `make e2e-captions` passes items 1 to 7 on the page's DOM and writes the rubric screenshots (section 7.3). |
| **C1** | **Plain captions ship.** Device check through the Ring camera (coordinator, section 7.2, English prompts). | 2, 3, 4 | The T5 checker prints PASS for every English item; the owner's snapshots meet the rubric (section 7.3). |
| 5 | `echo-ruby`: script detection, Japanese, Chinese and Korean annotators, built-in dictionaries (section 3.1). | 0 | Golden sentences per language, including 今日 → きょう, 食べる okurigana, 银行/行走 with tone marks, 안녕하세요 → annyeonghaseyo, 같이 → gachi; malformed input returns one bare segment; armv7 binary growth and resident memory reported. |
| 6 | Readings wired in: caption task calls `echo-ruby`, `caption_readings`. No built-in font: the Echo has one (section 5, Fonts). | 3, 5 | Voice test with a Japanese, a Chinese and a Korean reply shows ruby segments; with `caption_readings = "off"`, bare segments. `make e2e-captions` passes item 8. |
| 7 | Page ruby styling and CJK fonts. | 4, 6 | Render snapshots for ja, zh-Hans, zh-Hant and ko with readings, at 960x600. `make e2e-captions` passes item 8 on the DOM and writes the CJK rubric screenshots. |
| **C2** | **Ruby captions ship.** Device check: a Japanese, a Chinese and a Korean answer (section 7.2). | 6, 7 | The T5 checker prints PASS for every item; the owner's snapshots meet the CJK rubric (section 7.3). |

Phase 5 can start right after phase 0 and run alongside 2 to 4. Each phase's pull request pastes the
output of `make e2e-captions` and, from phase 3 on, the armv7 size and memory figures (section 7.4).

### 7.1 Full-stack test: `make e2e-captions`

One command runs the production voice path, the real screen server and the real page, with local
fakes only. It is a T3 test by the tier definitions in `rules.md`: the Live session is scripted and
nothing reaches Port OS, OpenAI or the Echo. CI runs it in the `test-sim-bridge` part of the
required `test-sim-suites` check, which provisions the screen page's npm cache and Chromium for it.

- **Bridge.** `#[ignore]` T3 tests in `echo-bridge` (`tests/caption_e2e/`, part of the `bridge_t3`
  target) run the production voice loop, `bridge_voice::run`, inside `VoiceScreen`: the runtime's
  screen server with the lip sync and captions it binds for a voice run. A scripted Live model
  sends user and assistant transcript deltas and `done`, reply audio and barge-in. The real
  Wyoming client paces the audio to a loopback Echo (hassmic under `-D`), which records when each
  chunk arrives. The runtime's own wiring of the same screen scope is covered by its unit tests.
- **Page.** The test starts `web/screen/tests/e2e/caption-page.mjs`, which loads the paired page in
  headless Chromium at 960x600. The page asks for captions itself (`?captions=1` on its events URL).
  The script reports every change of the caption strip's DOM text, with `Date.now()` at the
  mutation, as one JSON line, and takes screenshots when the test asks.
- **Before phase 4** the same test reads the paired SSE stream directly instead of the DOM, so it
  is green from phase 3. From phase 4 it checks both: the stream's events and the strip's DOM.

Assertions (values, not presence):

1. The strip's text equals the scripted assistant sentences, in order, one event at a time.
2. No sentence appears more than 300 ms before its audio is heard (a 30 ms allowance for the two
   processes' clocks), nor later than that frame's play-out (up to the reply lead) plus the delay,
   plus 250 ms.
3. A barge-in cut clears nothing: the sentence on screen stays through the flush until the answer's
   first event replaces it, and no word whose audio the cut threw away ever appears. The voice loop
   takes an assistant transcript after a cut as the next reply and plays its audio, so captions
   show it: they follow what is heard.
4. Mute and the call's end each clear it, and nothing else does: the last sentence stays through
   the reply's end, and the call's end, sent after the reply's audio, clears it `caption_linger_ms`
   later.
5. The user's scripted words never appear in the DOM, the stream or the trace.
6. With `screen.captions = false` the stream carries no `caption` event and the strip stays empty.
7. With the client's queue held full, captions are dropped and counted, every frame still arrives
   in order, and the trace holds one `caption.reply` per reply with the expected counts
   (`lines`, `pieces`, `dropped`, `taken`, `lang`) and no scripted text, reading or length.
8. From phase 6: a Japanese, a Chinese and a Korean reply render `<ruby>` segments whose readings
   equal the golden readings of section 7 phase 5; with `caption_readings = "off"` they render bare.
   Checked on the stream (phase 6) and on the page's DOM (phase 7, screenshots `readings-ja`,
   `readings-zh`, `readings-ko` mid-answer and `readings-off`).

The script writes the rubric screenshots (section 7.3) to `web/screen/test-results/e2e-captions/`,
which CI uploads. Only render snapshots of synthetic content are committed, never a device or Ring
image.

### 7.2 T5 device recipe (coordinator)

Run after each of C1 and C2, once the build is installed on the Echo. Commands and paths assume the
installed layout at the time of the run; the checker takes the trace path as an argument.

#### Preconditions

- The build under test is installed and its sha256 on the device matches the build's.
- `screen.captions = true` and `caption_readings = "auto"` (the defaults), `mouth_delay_ms` and
  `caption_linger_ms` at their defaults. Note the current trace length (`wc -l`) so the checker reads
  only this run's rows.
- The screen app was restarted after the install (the page is the new build's).
- The Ring camera faces the Echo screen and its shutter is open.
- For C2: the CJK font probe is done (2026-12-03, below): `NotoSansCJK-Regular.ttc` is present, so
  the page draws CJK through the system fallback. If a firmware update removes it, the page fails
  visibly (phase 7) and C2 does not start.

**Prompts.** Each is a VibeVoice clip played through the Ring: "Computer." then 4 s of silence, then
the question. Wait for the answer to finish and 5 s more before the next prompt. The wake take must
be one utterance: any speech after the wake reaches the Live model as a turn of its own and is
answered, which adds a `caption.reply` row and fails the count (seen on 2026-12-03 with a take that
held a second, stray utterance 1 s after "Computer.").

| # | Question | Expected answer | Phase |
| --- | --- | --- | --- |
| P1 | "Tell me two short facts about the Moon." | English, at least two sentences | C1 |
| P2 | "Tell me a long story about a lighthouse keeper." Then, 4 s into the answer, "Stop." | English, cut by the barge-in | C1 |
| P3 | "Say this in Japanese only: today I will eat sushi at home." | Japanese, with 今日 and 食べ | C2 |
| P4 | "Say this in Mandarin Chinese only: I am going to the bank, then I will walk home." | Chinese, with 银行 and 走 | C2 |
| P5 | "Say this in Korean only: hello, shall we go together?" | Korean, with 안녕하세요 and 같이 | C2 |

**Checker.** `python3 scripts/e2e/captions_t5_check.py --trace <copy of the trace> --from-line <n>
--phase c1|c2` reads only `caption.reply` rows (and the run rows they belong to) and prints one
`PASS` or `FAIL` line per item, never text:

| Item | Expected |
| --- | --- |
| one `caption.reply` per answered prompt | count equals the prompts played; a reply after the cut in P2's run answers "Stop." and is counted apart (`after_cut`) |
| `taken` | `true` for every reply |
| `lines` | P1 at least 2; P2 at least 1; P3 to P5 at least 1 |
| `dropped` | 0 for every reply |
| `lead_ms` p50 / max | p50 between 0 and 2,000, max at most 5,000 |
| reading speed | `cps` p50 at most the script's reading speed plus one (17, 9, 8 or 12) |
| `skipped` | 0 for every reply (`joined` is printed alongside) |
| P2 cut | the reply has a barge-in cut in the same run (the bridge writes `barge.cut` just after the cut reply's row) and its `cleared` is empty: the cut kept what showed |
| `lang` | P1 and P2 `und`; P3 `ja`; P4 `zh-hans`; P5 `ko` |
| `annotated` | P1 and P2 0; P3 to P5 equal to `lines` |
| no text | every `caption.reply` holds only the documented keys, all numbers, booleans or language tags |

**Snapshots.** The coordinator takes Ring snapshots of the screen at the moments in section 7.3 and
the owner judges them against the rubric. Snapshots are viewed, never saved or committed.

**CJK font probe (phase 0, read-only).** Done on 2026-12-03; the result is in `baselines.md` ("CJK
fonts on the Echo"). The Echo has Noto Sans CJK, so phase 6 relies on the system fallback through
each line's `lang` attribute and builds no font. Rerun the probe only after a firmware update.

```sh
adb shell 'ls -la /system/fonts /product/fonts 2>/dev/null | grep -i -E "cjk|noto|fallback|nanum|mtl|han|kr|jp|sc|tc"'
adb shell 'grep -i -E "lang=\"(ja|ko|zh)|cjk|fallback" /system/etc/fonts.xml | head -40'
adb shell 'ls /system/etc/font_fallback.xml 2>/dev/null; getprop ro.build.version.release'
adb shell 'du -k /system/fonts | tail -1'
```

The result goes into `baselines.md`. Had no CJK font been listed, phase 6 would have built a subset
Noto Sans CJK into the binary; one is listed (section 5, Fonts).

**Memory on the device.** Before P1 and after P5, read the bridge's `VmRSS` from
`/proc/<bridge pid>/status`; the difference after the first CJK answers is the readings' resident
cost on the device (section 7.4 gives the bench figure).

**Rollback.** Set `screen.captions = false` in Settings, which applies it when the bridge restarts
at the next idle boundary (or set `[screen] captions = false` in `bridge.toml` and restart the
bridge); from that restart no caption is sent and nothing else changes. For a bad
build, reinstall the previous release (`bin/echo-bridge.prev`) with the installer, then restart the
screen app.

### 7.3 Visual rubric

The owner judges Ring snapshots of the Echo screen; `make e2e-captions` takes headless 960x600
screenshots of the same states from synthetic replies, checked against the same rubric by the
render-snapshot tests.

**When.** Mid-answer (about 3 s after the answer starts) and 5 s after the answer ends, for each
prompt; for P2 also right after "Stop.".

#### During an answer

- Legible at arm's length: at least 28 CSS px text on the 960x600 page.
- One event of at most two lines; nothing clipped at either edge or at the top of a ruby line, and
  no words missing from a long answer.
- Each event readable before the next replaces it.
- Clear of the clock in the bottom right and of the face's mouth area, so lip sync stays visible.
- Readable contrast over any pack art (the page's own backing, not the pack's colours).
- The text plausibly matches the spoken answer (the owner compares it with the Ring audio or the
  reply's length).

#### CJK readings (C2)

- Each reading sits above the characters it reads (hiragana over the kanji only, pinyin over each
  hanzi, romanization over each hangul word) and is readable.
- Korean romanization is spaced by word, as the hangul is.
- No tofu boxes: every CJK glyph draws in a real font.

**After the answer.** The last event stays on screen through the user's next turn, until the next
answer's first event replaces it; after the P2 cut what showed stays until the reply to "Stop."
replaces it. The strip is empty `caption_linger_ms` (2.5 s) after the call ends.

### 7.4 Size and memory

From phase 3 on, each pull request reports the stripped armv7 `echo-bridge` size against `main`
(the `build-echo` job's binary, both stripped with the NDK `llvm-strip`), and from phase 5 the
resident memory the dictionaries add: an `echo-ruby` example annotates the golden sentences and
prints `VmRSS` before and after each language's first sentence, run on the armv7 build under
`qemu-arm` and on the host.

Measured: phases 1 to 3 add 70,128 bytes to the stripped armv7 `echo-bridge` (#414); the reading
tables of phases 5 and 6 add 1,988,480 bytes (#419: 17,410,980 to 19,399,460), with about 0.8 MB
(Japanese) and 0.4 MB (Chinese) of clean file-backed pages resident after the first sentence in each
language. The owner's coordinator accepted the 2.0 MB on 2026-12-03 (`baselines.md`).

**Open item (not built):** shrink what the tables cost the binary. Two easy routes, either one a
change inside `echo-ruby` only: compress each table at build time and inflate it on the language's
first sentence (a heap copy of about 1.4 MB for Japanese instead of mapped read-only pages), or ship
the tables as a data file next to the binary and map it lazily (no heap copy, but the install carries
and verifies one more file). Measure both against the golden sentences before choosing.

## 8. Owner decisions (2026-12-02)

1. **Korean:** Revised Romanization over hangul.
2. **Chinese:** pinyin with tone marks.
3. **Dictionaries:** built into the binary.
4. **Default:** captions are a config setting (`screen.captions`), on by default.
5. **The user's own words:** never shown, for now.
6. **Length:** the last two sentences. Superseded on 2026-12-08: one event of at most two lines,
   paced for reading, staying until the agent talks again (section 1.2).
