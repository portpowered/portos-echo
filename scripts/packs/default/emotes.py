"""Poses for the default face's show_emotion emotes (owner, 2026-12-04).

make-template-screenpack.sh draws them. Every emote eases in from the rest pose and back out to it, so
the first and last frames equal rest.png.
"""
import math

# Frame count, ease-in and ease-out frames, and the eye colour at full strength (None stays pale).
EMOTES = {
    'sad': (60, 12, 14, (130, 165, 255)), 'angry': (48, 6, 12, (255, 105, 85)),
    'surprised': (42, 5, 12, None), 'laughing': (54, 8, 12, (255, 225, 150)),
    'love': (54, 8, 12, (255, 125, 185)), 'confused': (54, 10, 12, (205, 190, 255)),
    'sleepy': (75, 16, 16, (120, 140, 170)), 'wink': (36, 6, 10, None),
}


def emote_amount(name, number, last):
    """0 at both ends, so every emote starts and ends on the rest pose."""
    _, rise, fall, _ = EMOTES[name]
    if number <= 0 or number >= last:
        return 0.0
    t = min(1.0, number / rise, (last - number) / fall)
    return t * t * (3 - 2 * t)


def emote_pose(name, number, a, half):
    """Each eye's half width, half height, offset, arch and lid; and the mouth."""
    beat = abs(math.sin(number * 0.55))
    mouth = None
    if name == 'sad':
        # A lid slanting down to the outer edge; the eyes sink.
        eyes = [(half, round(half * (1 - 0.3 * a)), 0, round(34 * a), 0, -round(55 * a))] * 2
    elif name == 'angry':
        # A lid slanting down to the nose, with a tremble.
        shake = round(5 * a * math.sin(number * 2.1))
        eyes = [(half, round(half * (1 - 0.2 * a)), shake, round(8 * a), 0, round(62 * a))] * 2
    elif name == 'surprised':
        size = round(half * (1 + 0.16 * a))
        eyes = [(size, size, 0, -round(16 * a), 0, 0)] * 2
        mouth = (round(24 * a), round(24 * a))
    elif name in ('laughing', 'love'):
        pulse = 1 + 0.07 * a * math.sin(number * 0.6) if name == 'love' else 1
        bounce = -round(12 * a * beat) if name == 'laughing' else 0
        eyes = [(round(half * pulse), round(half - 0.8 * half * a), 0, bounce,
                 round(0.45 * half * a), 0)] * 2
        if name == 'laughing':
            mouth = (round(56 * a), round(a * (16 + 8 * beat)))
    elif name == 'confused':
        glance = round(22 * a * math.sin(number * 0.25))
        eyes = [(half, round(half * (1 - 0.4 * a)), glance, round(14 * a), 0, 0),
                (round(half * (1 + 0.1 * a)), round(half * (1 + 0.1 * a)), glance, -round(14 * a), 0, 0)]
    elif name == 'sleepy':
        closed = a * (0.88 + 0.12 * math.cos(number * 0.3))
        eyes = [(half, round(half - (half - 14) * closed), 0, round(28 * a), 0, 0)] * 2
    else:
        # wink: the right eye closes into an arch; the left stays open.
        eyes = [(half, half, 0, 0, 0, 0),
                (half, round(half - 0.8 * half * a), 0, 0, round(0.45 * half * a), 0)]
    return tuple(eyes), mouth


def lid(frame, stage_width, spread, x, y, width, height, depth, inner_right):
    """Erase the glow above a slanted lid. depth > 0 lowers the inner edge (cross),
    depth < 0 the outer edge (sad); the high end clears the glow entirely."""
    left, right = x - width - spread, x + width + spread
    top = y - height - spread
    low_right = inner_right == (depth > 0)
    for column in range(left, right + 1):
        t = (column - left) / (right - left)
        line = top + (abs(depth) + spread) * (t if low_right else 1 - t)
        for row in range(top, math.ceil(line) + 1):
            # The share of this pixel below the lid line keeps its alpha.
            cover = min(1.0, max(0.0, row + 1 - line))
            offset = (row * stage_width + column) * 4 + 3
            frame[offset] = round(frame[offset] * cover)
