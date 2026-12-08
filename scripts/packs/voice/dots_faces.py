"""Draw Dots' faces and awake idle from the master, one pose per frame.

A pose places the body and gives each eye its shape. Lengths are screen pixels on the 768 x 448
stage. Every clip starts and ends on REST, which renders the master exactly as the awake poses
place it, so a face leaves and returns to the awake idle's rest frame pixel for pixel.
"""
from dataclasses import dataclass, field, fields, replace
from functools import lru_cache
import math

import numpy as np
from PIL import Image, ImageDraw, ImageEnhance, ImageFilter

from art import BACKGROUND, MASTER, SIZE

HEIGHT = 368                  # the awake body's height on the stage
PX = MASTER.height / HEIGHT   # master pixels per screen pixel
EYES = ((162, 185), (232, 185))
EYE = (20, 34)                # the master's eye, in master pixels
INK = (17, 16, 19, 255)
TONGUE = (220, 147, 125, 255)
SUPER = 4                     # supersampling for the painted features
SHUT = .15                    # a closing eye meets this far below its centre, in eye heights


@dataclass(frozen=True)
class Eye:
    dx: float = 0
    dy: float = 0
    w: float = 1          # scale of the oval
    h: float = 1
    lid: float = 0        # blink, 0 open .. 1 shut; the upper lid travels most of the way
    low: float = 0        # lower lid raised, 0 .. 1
    slant: float = 0      # degrees; tips the upper lid down toward the nose
    shape: str = "oval"   # oval, arc (a closed eye curved up), heart
    k: float = 0          # how far a shut eye has become its shape, 0 (a shut line) .. 1
    arc: tuple = (25, 12)  # an arc's width and height
    brow: float = 0       # brow strength 0 .. 1
    brow_w: float = 1     # brow length, 1 is 20 px
    brow_tip: float = 0   # how far the brow's inner tip sits below its outer tip
    brow_gap: float = 8   # space between the brow and the top of the eye


@dataclass(frozen=True)
class Pose:
    dx: float = 0
    dy: float = 0         # up is negative
    angle: float = 0      # degrees clockwise
    sx: float = 1
    sy: float = 1
    left: Eye = field(default_factory=Eye)
    right: Eye = field(default_factory=Eye)
    mouth: tuple = (0, 0)  # an open mouth's width and height
    tongue: float = 0

    def eyes(self, **change):
        return replace(self, left=replace(self.left, **change), right=replace(self.right, **change))


REST = Pose()
DISABLED = Pose(dy=5, angle=7, sx=1.025, sy=.92).eyes(shape="cross", dy=6)


def mix(a, b, k):
    """Interpolate two poses; a shape switches as soon as the move starts."""
    if isinstance(a, (int, float)):
        return a + (b - a) * k
    if isinstance(a, tuple):
        return tuple(mix(x, y, k) for x, y in zip(a, b))
    if isinstance(a, str):
        # An eye leaves the oval as the move starts and becomes one again only once it is shut.
        return b if (k >= 1 if b == "oval" else k > 0) else a
    return type(a)(**{f.name: mix(getattr(a, f.name), getattr(b, f.name), k) for f in fields(a)})


@lru_cache(maxsize=1)
def eyeless():
    """The master with its eyes replaced by the fur just below them."""
    face = np.asarray(MASTER).astype(np.float32)
    out = face.copy()
    hw, hh = 16, 24
    for cx, cy in EYES:
        box = face[cy-hh:cy+hh+1, cx-hw:cx+hw+1]
        source = face[cy+48-hh:cy+48+hh+1, cx-hw:cx+hw+1]
        # Match the shade at the eye's edge, so the cheek's shading does not travel up.
        ring = np.ones(box.shape[:2], bool)
        ring[5:-5, 5:-5] = False
        patch = source.copy()
        patch[..., :3] *= box[ring][:, :3].mean(0) / source[ring][:, :3].mean(0)
        mask = Image.new("L", (2*hw+1, 2*hh+1))
        ImageDraw.Draw(mask).ellipse((1, 1, 2*hw-1, 2*hh-1), fill=255)
        weight = np.asarray(mask.filter(ImageFilter.GaussianBlur(1.5)), np.float32)[..., None] / 255
        out[cy-hh:cy+hh+1, cx-hw:cx+hw+1] = box*(1-weight) + patch*weight
    return Image.fromarray(out.clip(0, 255).astype(np.uint8))


@lru_cache(maxsize=2)
def sprite(index):
    """The master's own eye as an ink layer: its colour, with alpha for how far it darkens the fur."""
    cx, cy = EYES[index]
    box = (cx-14, cy-21, cx+15, cy+22)
    eye = np.asarray(MASTER.crop(box)).astype(np.float32)[..., :3]
    fur = np.asarray(eyeless().crop(box)).astype(np.float32)[..., :3]
    alpha = np.clip((fur.mean(-1) - eye.mean(-1)) / np.maximum(1, fur.mean(-1) - 17), 0, 1)[..., None]
    ink = np.where(alpha > .02, (eye - fur*(1-alpha)) / np.maximum(alpha, .02), 17)
    return Image.fromarray(np.dstack([np.clip(ink, 0, 255), alpha[..., 0]*255]).astype(np.uint8), "RGBA")


def stroke(pen, points, width):
    pen.line(points, fill=INK, width=round(width), joint="curve")
    for px, py in (points[0], points[-1]):
        pen.ellipse((px-width/2, py-width/2, px+width/2, py+width/2), fill=INK)


def curve(x, y, w, h):
    """A cap (∩) whose ends sit on y and whose middle rises h above them."""
    return [(x + u*w/2, y - h*(1 - u*u)) for u in np.linspace(-1, 1, 25)]


def heart(pen, x, y, size):
    """An upright heart centred on (x, y), with a clear notch on top."""
    r = size * .27
    top = y - size * .2
    pen.ellipse((x - 2*r, top - r, x + .15*r, top + r), fill=INK)
    pen.ellipse((x - .15*r, top - r, x + 2*r, top + r), fill=INK)
    pen.polygon([(x - 1.95*r, top + .35*r), (x + 1.95*r, top + .35*r), (x, y + size*.5)], fill=INK)


def paint_eye(layer, index, eye):
    s = SUPER * PX                            # layer pixels per screen pixel
    cx, cy = EYES[index]
    x, y = cx*SUPER + eye.dx*s, cy*SUPER + eye.dy*s
    w, h = EYE[0] * eye.w * SUPER, EYE[1] * eye.h * SUPER
    shut = y + SHUT * h
    pen = ImageDraw.Draw(layer)
    if eye.shape == "cross":
        for diagonal in (-1, 1):
            stroke(pen, [(x - 9*s, y - diagonal*9*s), (x + 9*s, y + diagonal*9*s)], 5*s)
    elif eye.shape == "arc":
        aw, ah = eye.arc
        stroke(pen, curve(x, shut + ah*s*eye.k/2, w*1.1 + (aw*s - w*1.1)*eye.k, ah*s*eye.k), 5*s)
    elif eye.shape == "heart":
        if eye.k < .35:
            span = w * .55 * (1 - eye.k/.35)
            stroke(pen, [(x - span, shut), (x + span, shut)], 4*s)
        heart(pen, x, y, 30*s*eye.k)
    else:
        oval(layer, index, x, y, w, h, eye)
    if eye.brow > .01:
        side = 1 if index == 0 else -1       # the inner tip points toward the other eye
        top = y - h/2 + h*(.5 + SHUT)*eye.lid - eye.brow_gap*s - 2*s
        half, tip = 10*s*eye.brow_w, eye.brow_tip*s/2
        stroke(pen, [(x - half*side, top - tip), (x + half*side, top + tip)], 4*s*eye.brow)


def oval(layer, index, x, y, w, h, eye):
    """The master's eye, scaled and cut by its lids; a shut eye keeps a thin dark line."""
    s = SUPER * PX
    top = y - h/2 + eye.lid * (h/2 + SHUT*h)
    bottom = y + h/2 - eye.lid * (h/2 - SHUT*h) - eye.low * h * .5
    if bottom - top < 3.5 * s:
        mid = (top + bottom) / 2
        stroke(ImageDraw.Draw(layer), [(x - w*.55, mid), (x + w*.55, mid)], 4*s)
        return
    # Lids squash the eye between them, as Dots' sleeping lids do, so it stays rounded.
    art = sprite(index)
    y = (top + bottom) / 2
    kx, ky = w / (EYE[0]*SUPER), (bottom - top) / (EYE[1]*SUPER)
    big = art.resize((max(1, round(art.width*kx*SUPER)), max(1, round(art.height*ky*SUPER))),
                     Image.Resampling.BICUBIC)
    piece = Image.new("RGBA", layer.size)
    # The sprite's eye centre is 14 px from its left and 21 px from its top.
    piece.paste(big, (round(x - 14*kx*SUPER), round(y - 21*ky*SUPER)))
    if eye.slant:
        # A slanted lid shaves the eye's top toward the nose.
        cut = Image.new("L", layer.size, 255)
        slope = math.tan(math.radians(eye.slant)) * (1 if index == 0 else -1)
        edge = top + (bottom - top) * .22
        ImageDraw.Draw(cut).polygon([(x - w, edge - w*slope), (x + w, edge + w*slope), (x + w, 0), (x - w, 0)],
                                    fill=0)
        piece.putalpha(Image.fromarray(np.minimum(np.asarray(piece.getchannel("A")), np.asarray(cut))))
    layer.alpha_composite(piece)


def paint_face(pose):
    """The master with this pose's features drawn on its eyeless fur."""
    if pose.left == Eye() and pose.right == Eye() and pose.mouth[1] < .5:
        return MASTER.copy()
    s = SUPER * PX
    base = eyeless()
    layer = Image.new("RGBA", (base.width*SUPER, base.height*SUPER))
    paint_eye(layer, 0, pose.left)
    paint_eye(layer, 1, pose.right)
    mw, mh = pose.mouth
    if mh >= .5:
        # The mouth sits 44 px below the eyes' midpoint.
        mx, my = 197*SUPER, 185*SUPER + 44*s
        pen = ImageDraw.Draw(layer)
        pen.ellipse((mx - mw*s/2, my - mh*s/2, mx + mw*s/2, my + mh*s/2), fill=INK)
        if pose.tongue > .05 and mh > 8:
            tw, th = mw*s*.5, mh*s*.45*pose.tongue
            pen.ellipse((mx - tw/2, my + mh*s/2 - th - s, mx + tw/2, my + mh*s/2 - s), fill=TONGUE)
    face = base.copy()
    face.alpha_composite(layer.resize(base.size, Image.Resampling.LANCZOS))
    return face


def place(body, pose):
    """Place the body as art.place_body places an upright awake pose, then move it by the pose."""
    canvas = Image.new("RGB", SIZE, BACKGROUND)
    w, h = body.size
    height = round(HEIGHT * pose.sy)
    width = round(w * HEIGHT / h * pose.sx)
    body = body.resize((width, height), Image.Resampling.LANCZOS)
    if abs(pose.angle) > .01:
        body = body.rotate(-pose.angle, Image.Resampling.BICUBIC, expand=True)
    # Squash and stretch keep the bottom of the body on the same line.
    centre = 219 + (HEIGHT - height) / 2 + pose.dy
    canvas.paste(body, (round(290 + pose.dx - body.width/2), round(centre - body.height/2)), body)
    return canvas


def render(pose):
    body = paint_face(pose)
    if pose == DISABLED:
        body = ImageEnhance.Brightness(ImageEnhance.Color(body).enhance(0)).enhance(.78)
    return place(body, pose)


def smooth(k):
    return k * k * (3 - 2*k)


def sample(keys, frame, fps=12):
    """The pose at a frame of keyed poses [(ms, pose)], eased between keys."""
    marks = [(round(ms * fps / 1000), pose) for ms, pose in keys]
    for (f0, a), (f1, b) in zip(marks, marks[1:]):
        if f0 <= frame <= f1 and f1 > f0:
            return mix(a, b, smooth((frame - f0) / (f1 - f0)))
    return marks[-1][1]


def frames(keys, fps=12):
    """Every frame's pose, the first and the last key's frames included."""
    return [sample(keys, i, fps) for i in range(round(keys[-1][0] * fps / 1000) + 1)]
