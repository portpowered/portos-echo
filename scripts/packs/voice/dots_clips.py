"""Dots' faces, awake idle and thinking clips as keyed poses, from the Codex motion design.

Times are milliseconds on a 12 fps grid. Lengths are screen pixels; angles are degrees clockwise.
Faces start and end on REST. Loops share their first and last frame, so the last is dropped.
"""
from dataclasses import replace

from dots_faces import REST, Eye, Pose, frames, sample

FPS = 12
SHUT = REST.eyes(lid=1)


def arcs(pose, size=(25, 12)):
    return pose.eyes(shape="arc", k=1, arc=size)


def hold(pose, *times):
    return [(ms, pose) for ms in times]


THINK = Pose(dx=3, angle=3).eyes(dx=28, dy=-36, h=.94)
JOY = Pose(dy=-5, sx=.99, sy=1.02)
GLARE = Eye(w=1.1, h=.8, lid=.2, slant=12, brow=1, brow_tip=7)
WINKING = Pose(dy=-1, angle=-1, left=Eye(lid=1), right=Eye(dy=-1, h=1.05))

FACES = {
    "happy": [(0, REST), (167, replace(SHUT, dy=-1)), *hold(arcs(JOY), 333, 1083),
              (1333, replace(SHUT, dy=-1)), (1667, REST)],
    "sad": [(0, REST), *hold(Pose(dy=6, sx=1.025, sy=.975).eyes(dy=10, h=.85, brow=1, brow_tip=-12), 500, 1417),
            (2000, REST)],
    "angry": [(0, REST), *hold(Pose(dy=3, sx=1.025, sy=.98, left=replace(GLARE, dx=3), right=replace(GLARE, dx=-3)),
                               250, 1083), (1667, REST)],
    "surprised": [(0, REST), *hold(Pose(dy=-8, sx=.98, sy=1.04, mouth=(23, 29)).eyes(dy=-4, w=1.25, h=1.2), 250, 750),
                  (1500, REST)],
    "laughing": [(0, REST), (167, SHUT),
                 (333, replace(arcs(Pose(dy=-4, sx=.99, sy=1.02), (26, 12)), mouth=(50, 30), tongue=1)),
                 (583, replace(arcs(Pose(dy=2, sx=1.025, sy=.975), (26, 12)), mouth=(45, 25), tongue=1)),
                 *hold(replace(arcs(Pose(dy=-2, sy=1.01), (26, 12)), mouth=(45, 25), tongue=1), 833, 1417),
                 (1667, SHUT), (2000, REST)],
    "love": [(0, REST), (167, SHUT), *hold(Pose(dy=-3, angle=3).eyes(shape="heart", k=1), 333, 1250),
             (1500, replace(SHUT, angle=1.5)), (1917, REST)],
    "confused": [(0, REST), *hold(Pose(dx=-3, angle=-7, left=Eye(dy=-4, w=1.05, h=1.12, brow=1.25, brow_w=1.25, brow_gap=12),
                                       right=Eye(dy=2, h=.8)), 500, 1417), (2000, REST)],
    "sleepy": [(0, REST), (500, Pose(dy=3).eyes(lid=.45)),
               *hold(Pose(dy=7, sx=1.02, sy=.98, angle=2).eyes(lid=.7), 917, 1917), (2583, REST)],
    "wink": [(0, REST), (167, WINKING),
             *hold(Pose(dy=-2, angle=-2, left=Eye(shape="arc", k=1, arc=(23, 5)), right=Eye(dy=-1, h=1.05)),
                   250, 583),
             (750, WINKING), (1250, REST)],
    "thinking": [(0, REST), *hold(THINK, 500, 1250), (1750, REST)],
}

# The awake idle: a breath under one glance and two blinks at uneven times.
IDLE_MS = 10000
BREATH = [(0, REST), (2500, Pose(sx=.994, sy=1.012)), (5000, REST), (7500, Pose(sx=.995, sy=1.01)),
          (10000, REST)]
GLANCES = [(0, REST), (1833, REST), (1917, SHUT), (2083, REST), (3333, REST), *hold(REST.eyes(dx=12), 3667, 4000),
           (4500, REST), (6917, REST), (7000, SHUT), (7167, REST), (10000, REST)]

THINKING = {
    "enter": [(0, REST), (167, Pose(dx=.5, angle=.5).eyes(dx=10, dy=-13)), (500, THINK)],
    "loop": [(0, THINK), (500, THINK), (833, replace(THINK, sx=.996, sy=1.008)), *hold(THINK, 1250, 1750),
             (2083, replace(THINK, angle=2.5)), *hold(THINK, 2500, 3000)],
    "exit": [(0, THINK), (250, Pose(dx=1.5, angle=1.5).eyes(dx=7, dy=-9, h=.97)), (500, REST)],
}


def idle():
    out = []
    for i in range(round(IDLE_MS * FPS / 1000)):
        body, eyes = sample(BREATH, i, FPS), sample(GLANCES, i, FPS)
        out.append(replace(body, left=eyes.left, right=eyes.right))
    return out


def clips():
    """Every clip's poses by name: the ten faces, `wake` (the awake idle) and the thinking state."""
    out = {name: frames(keys, FPS) for name, keys in FACES.items()}
    out["wake"] = idle()
    out["thinking-in"] = frames(THINKING["enter"], FPS)
    out["thinking-loop"] = frames(THINKING["loop"], FPS)[:-1]
    out["thinking-out"] = frames(THINKING["exit"], FPS)
    return out
