---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 2
status: accepted
---

# Built-in reading dictionaries for captions

## Context

Captions of the agent's speech show readings over Chinese, Japanese and Korean text: hiragana over kanji,
pinyin with tone marks over hanzi, Revised Romanization over hangul words
([agent captions design](../design/2026-12-02-agent-captions.md), section 3). The owner decided on 2026-12-02 that
the dictionaries are built into the binary, so readings work offline from the first sentence. The bridge runs on
the Echo, so flash and resident memory count. Phase 0 found that a greedy longest match over compact word tables
gives the golden sentences, and that morphological analysers and their dictionaries are far larger (section 3.1).

## Decision

A new library crate, `echo-ruby`, turns a sentence into a caption line's language and segments
(`echo_screen_contract::caption`). It has no network, hardware or async code, and no dependency but
`echo-screen-contract`; its tests also use `serde_json`, already in the lockfile.

- **Language from the script.** Kana anywhere means Japanese, then hangul means Korean, then Han characters alone
  mean Chinese: Traditional when more of its characters exist only in Traditional than only in Simplified
  (Unihan variants), Simplified otherwise. Anything else is `und` and gets no readings.
- **Japanese.** Greedy longest match over a word table generated from mecab-ipadic 2.7.0-20070801: every word with
  a kanji and its lowest-cost reading, aligned to each kanji run, so only kanji carry readings (食べる: た over 食).
  Person and organisation names and place names that are neither countries nor common (MeCab cost 4000 or more)
  are dropped, and so is a conjugated form when a shorter entry followed only by kana reads the same. A kanji no
  word covers stays bare.
- **Chinese.** Each hanzi takes its first Unihan `kMandarin` reading unless the longest phrase covering it, from
  phrase-pinyin-data's `pinyin.txt`, reads it otherwise (银行 háng; 行走 keeps xíng). Only phrases that differ from
  their characters' readings, and that shorter phrases do not already give, are kept. Phrases are Simplified;
  Traditional text is looked up through each Traditional-only character's Simplified form.
- **Korean.** Revised Romanization per word, rules in code, with liaison, palatalization, aspiration,
  nasalization and the ㄹ rules across syllables. Hanja become hangul through Unihan `kHangul` first.
- **Data format.** Each table is sorted, newline-separated UTF-8 compiled in with `include_bytes!` and searched in
  place by binary search over byte offsets, so a lookup touches a few pages of read-only data and copies nothing.
  Japanese kana are stored one byte each. A language's tables are first read, and their header checked, on its
  first sentence. `crates/echo-ruby/data/generate.py` (Python standard library only) regenerates every table from
  the upstream files and refuses any whose sha256 differs from `data/SHA256SUMS`.
- **Never fails a caption.** On any internal error, and for a sentence over `MAX_LINE_BYTES` (the sender splits
  those first), the sentence comes back as one bare segment. A line never has more than `MAX_LINE_SEGMENTS`; past
  the cap, the rest of the sentence is one bare segment.
- **Licences.** IPADIC's NAIST and ICOT notice, Unicode-3.0 and phrase-pinyin-data's MIT licence are in
  `third_party/echo-ruby-data/` and named in `NOTICE`. The crate's own code is Apache-2.0 like the workspace.

## Consequences

- Readings are sometimes wrong for names, rare words and greedy splits; that is acceptable for captions.
- Measured on 2026-12-03 with the crate's size examples (armv7, release, stripped with the NDK `llvm-strip`):
  every language adds 1,968,088 bytes; Japanese alone 1,418,936, Chinese 479,608, Korean 76,360. The first
  Japanese sentence maps about 0.8 MB of the table and the first Chinese one about 0.4 MB, all clean file-backed
  pages (`RssFile`), with no heap growth; phase 6 links the tables into `echo-bridge`.
- A better reading for a word is a generator change and a regenerated table, never a hand edit.

## Packages covered

- `echo-ruby` (new local workspace package)
