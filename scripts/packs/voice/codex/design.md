You are the motion designer for "Dots", a screen character on a small 768 x 448 landscape display
(an Amazon Echo Show 5 class screen, seen from across a room). The attached image is the awake rest
frame: a blue fluffy four-lobed cloud with a black beret, two small black vertical oval eyes (about
20 x 34 px each, centres 70 px apart), no mouth, on a navy background. The body sits left of centre;
the clock is drawn on the right by the page, so keep everything inside x < 520.

Do not write code and do not create image files. Reply with a design only, as plain text.

The renderer is procedural (Python, Pillow, NumPy). Per frame it can:

- body: translate (dx, dy px), rotate (degrees, about the body centre), squash/stretch (sx, sy
  around the bottom centre, 0.9 to 1.1);
- each eye independently: move (dx, dy), scale (w, h), rotate, cut by an upper lid or a lower lid
  (0 = open, 1 = fully closed, drawn as the fur folding over the eye), or be replaced by a shape:
  a thick curved line (an arc: "^" happy, "v" sad, "-" closed), a small heart, a plain circle;
- brows: a short dark stroke above each eye with an angle and a height (default: no brows);
- mouth: a small dark ellipse or arc below the eyes (default: no mouth), optionally with a pink tongue;
- body tint: a slight hue or brightness shift (keep it subtle; the fur must stay blue).

Constraints:

1. Every face is one clip that starts on the rest frame and ends on the rest frame: ease in,
   hold the peak, ease out. The first and last frames must be pixel-identical to rest.
2. Clips run at 12 frames per second. Faces should last 1.2 to 2.5 s.
3. No text, no symbols floating outside the body (no "?" or "Zz" or sparkles), no props.
4. Keep the character's look: simple black eyes, soft and calm. Readable from 3 m away.

Design these, each as a short table of key poses (time in ms, what each part does) and the easing
between them:

A. Ten faces: happy, sad, angry, surprised, laughing, love, confused, sleepy, wink, thinking.
B. An awake idle loop, played while a conversation is open and Dots is not speaking. It must loop
   seamlessly from the rest frame back to the rest frame, last 8 to 12 s, and feel alive but calm:
   one or two blinks at irregular times (one may be a double blink), one or two glances (eyes shift
   left or right and come back), and a very slight breathing squash. Nothing that reads as an emotion.
C. A "thinking" state used automatically while Dots works on a request, in three clips:
   enter (rest to the thinking pose, about 0.5 s), loop (a seamless 2 to 4 s hold with small
   movement that starts and ends on the thinking pose), and exit (thinking pose back to rest,
   about 0.5 s). It may share the thinking face from A.

For each, say what makes it read at a glance, and name the one thing most likely to look wrong.

## Signed-out pose in Dots 1.7.0

Draw two 18 px crosses with rounded 5 px strokes on the master's eyeless fur. Lower the eyes
6 px, compress the body to 92% height, widen it by 2.5%, and tilt it 7 degrees clockwise.
Desaturate only the plush and beret and keep 78% brightness so the fur still catches the light.
Hold the pose without breathing. The navy stage and the master's outline keep Dots recognizable.
