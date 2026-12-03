# Voice Orb and Dots

The release gallery ships the checked-in 1.1.0 archives. Each tag gets its own
download URLs and previews from those exact bytes. Keeping each edition frozen
lets an Echo use the same pack identity across releases and encoder upgrades.
The runtime installer uses its existing checksum list. The gallery installer
verifies the archive digest in the release index.

Both characters rest as a PNG, move at 8 fps while active, and use three frames
over ten seconds for a held pose. Setup, approval and error shift the artwork to
the left of the native prompt. Each pack has a speaking loop and eight
audio-driven stills. The bridge selects closed, half or open from reply amplitude
and can select A, I, U, E or O when it recognizes a vowel. Listening animates
while the microphone is open. Its motion follows session state.

To author a new edition, update the version in build.py and run the following
on Linux with Pillow, NumPy and ffmpeg with VP9 and H.264 encoders.

```sh
python3 scripts/packs/voice/build.py /tmp/voice-pack-edition
```

Review and copy the new archives here, then update the shipped filenames in
scripts/screenpacks-index.py and the expected versions in tests/test_screenpacks_index.py.

The built-in image generator produced the original Dots master from this prompt.

> A single original friendly desktop AI mascot, isolated straight-on full body with transparent background. A squat rounded slightly pear-shaped mound of vibrant seafoam teal fuzzy chenille plush, no limbs. Small asymmetrical double tuft near top left, tiny coral-orange felt leaf accessory to one side, soft studio side lighting with tactile tiny fibers. Two small vertically oval shiny black bead eyes on the same horizontal line centered on the front. Leave the space immediately beneath eyes blank teal for a mouth to be animated later. No mouth, nose, eyebrows, clothing, words, logos, backdrop, shadow on floor, or extra characters. Cute restrained 3D practical puppet, rounded simple silhouette, entire body fits with ample transparent margin.
