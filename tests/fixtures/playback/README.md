---
author: Port OS Team
owner: Port OS Team
last modified: 2027, january, 2
status: active
---

# Silent playback checks

These files contain synthetic digital silence. They let a developer test a physical player over public
HTTPS without playing a song, recording anyone, or depending on an external radio station.

Use the raw HTTPS address of `silence.mp3` or `silence.m3u8` in a `media-player/play-uri` command.
Use `FILE` for these finite samples. The HLS playlist contains five MPEG-TS segments with one AAC
track. The `master.m3u8` variant exercises a second playlist fetch. A test for a continuously
updating source also needs a live origin. `unsupported.m3u8` is a refusal case with a dummy key
declaration. A player must stop before attempting to fetch a key.

Read `playback-state` and `now-playing` on the device. Expect `PLAYING` and an advancing
`positionMs`. Pause and verify that the clock stops, resume and verify it advances again, then stop
and verify that `active` is false. These checks exercise decoding and the media clock. They cannot
test speaker loudness or sound quality.

Regenerate the clear audio here with FFmpeg 5.1.9 on Linux.

```sh
ffmpeg -f lavfi -i anullsrc=r=22050:cl=mono -t 42 -map_metadata -1 \
  -c:a libmp3lame -b:a 16k -write_xing 1 -y silence.mp3
ffmpeg -f lavfi -i anullsrc=r=44100:cl=mono -t 39.8 -map_metadata -1 \
  -c:a aac -b:a 32k -f hls -hls_time 8 -hls_list_size 0 -hls_playlist_type vod \
  -hls_segment_filename 'audio-%d.ts' -y silence.m3u8
```
