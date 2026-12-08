You designed the motion for "Dots", a blue cloud character with a beret on a 768 x 448 Echo screen.
I implemented your design procedurally. The attached boards show evenly spaced frames of each clip
(frame numbers in the corners; 12 fps), cropped and shrunk to about half size, so features look
about half as large as on the device:

1. faces-1: happy, sad, angry, surprised, laughing.
2. faces-2: love, confused, sleepy, wink, thinking.
3. thinking-state: the automatic thinking state's enter, loop and exit clips.
4. wake: the awake idle loop around its first blink (frames 22 to 25), its glance (40 to 56) and
   its second blink (83 to 86).

The renderer's limits: eyes are the master's own oval scaled and squashed between lids, or
replaced by a stroke (arc), a heart or a line; brows and mouths are flat black shapes. Body moves
are translate, rotate and squash. No text or symbols.

Do not write code and do not create files. Reply in plain text.

For each of the ten faces, the thinking state and the awake idle, give a verdict: KEEP, or REVISE
with at most three concrete changes in the same units as your design (ms, px, scale, degrees).
Judge whether it reads at a glance from 3 m and whether it stays calm and in character. Then name
the single most important change across all of them.

## Dots 1.7.0 review

The [stage-size board](idle-disabled.png) shows the sleeping idle, awake rest and disabled pose at
768 by 448 each. The sleeping lids read as short horizontal strokes. Both diagonals of each disabled
eye stay visible against the grey cheek, and the lowered crown still shows the beret stem. Keep the
pose still for the entire signed-out interval.
