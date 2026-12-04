"""Draw the 768 x 448 pack frames. The release ships the frozen encoded archives."""
import math
from pathlib import Path
from functools import lru_cache

import numpy as np
from PIL import Image, ImageDraw, ImageEnhance

SIZE = (768, 448)
BACKGROUND = (16, 24, 39)
CARD = {"setup", "approval", "error"}
SHAPES = {"closed": (0, 0), "half": (16, 7), "open": (23, 21),
          "a": (21, 17), "i": (24, 5), "u": (9, 11), "e": (22, 10), "o": (14, 17)}
MASTER = Image.open(Path(__file__).with_name("mascot.webp")).convert("RGBA")
MASTER = MASTER.crop(MASTER.getchannel("A").point(lambda a: 255 if a > 16 else 0).getbbox())
Y, X = np.mgrid[:SIZE[1], :SIZE[0]].astype(np.float32)
RAMP = np.array([[240, 251, 255], [202, 236, 253], [254, 254, 255], [127, 204, 250],
                 [62, 148, 239], [43, 99, 209], [112, 178, 242]])


@lru_cache(maxsize=12)
def sleepy_face(name, openness):
    """Compress the original eyes into lids, carrying the adjacent fur into the fold."""
    source, eyes = (
        (MASTER, [(162, 185), (232, 185)]) if name == "dots"
        else (MUSE, [(136, 98), (217, 99)])
    )
    face = source.copy()
    radius = 20 if name == "dots" else 11
    for cx, cy in eyes:
        half = 2 * radius
        box = (cx-half, cy-half, cx+half+1, cy+half+1)
        patch = np.asarray(source.crop(box))
        yy, xx = np.mgrid[-half:half+1, -half:half+1]
        lid = max(2, radius * openness)
        # A shallow arc gives the compressed eye a relaxed expression.
        arc = 2 * (1 - np.minimum(1, (xx / radius)**2)) * (1-openness)
        offset = yy - arc
        mapped = np.interp(offset, [-half,-lid,lid,half], [-half,-radius,radius,half])
        weight = np.clip((half-np.abs(xx))/radius, 0, 1)
        sample = np.clip(half + yy + weight*(mapped-yy), 0, 2*half)
        lo = sample.astype(int)
        frac = (sample-lo)[..., None]
        pixels = patch[lo, xx+half]*(1-frac) + patch[np.minimum(lo+1,2*half), xx+half]*frac
        face.paste(Image.fromarray(pixels.round().astype(np.uint8)), box)
    return face


def mascot(state, t, shape):
    body = sleepy_face("dots", t if state == "waking" else 0).copy() if state in ("idle", "waking") else MASTER.copy()
    pen = ImageDraw.Draw(body)
    w, h = body.size
    mx, my = round(w * .5), round(h * .58)
    width, height = SHAPES[shape]
    if width:
        pen.ellipse((mx-width//2, my-height//2, mx+width//2, my+height//2), fill="#153431")
        if height >= 10:
            pen.ellipse((mx-width//4, my+1, mx+width//4, my+height//2-1), fill="#dc937d")
    return place_body(body, state, t)


def place_body(body, state, t):
    canvas = Image.new("RGB", SIZE, BACKGROUND)
    w, h = body.size
    wave = math.sin(t)
    angle = {"listening": -7+2*wave, "thinking": 6+5*wave, "connecting": 4*wave,
             "approval": -10, "error": 9, "setup": -4, "happy": 10*wave}.get(state, 0)
    lift = {"listening": 3*wave, "thinking": 2*math.cos(t), "connecting": 5*wave,
            "happy": 12*abs(wave)}.get(state, 0)
    height = 330 if state in CARD else 368
    if state == "muted":
        body = ImageEnhance.Color(body).enhance(.18)
        height -= 15
    width = round(w*height/h)
    if state in ("idle", "waking"):
        settle = (1+math.cos(t))/2 if state == "idle" else 1-t
        compression = round(12*settle)
        height -= compression
        width += round(4*settle)
        lift -= compression/2
    body = body.resize((width, height), Image.Resampling.LANCZOS)
    body = body.rotate(angle, Image.Resampling.BICUBIC, expand=True)
    cx = 235 if state in CARD else 290
    canvas.paste(body, (cx-body.width//2, round(219-body.height/2-lift)), body)
    return canvas


def orb(state, t, shape):
    width, height = SHAPES[shape]
    x0 = 235 if state in CARD else 290
    radius = 157 if state in CARD else 172
    pulse = {"listening": .045, "thinking": .02, "connecting": .085, "happy": .06}.get(state, 0)
    sleep = (1+math.cos(t))/2 if state == "idle" else 1-t
    if state in ("idle", "waking"):
        radius *= 1-.045*sleep
    x = (X-x0) / (radius*(1+pulse*math.sin(t)+width*.002))
    y = (Y-219) / (radius*(1+pulse*math.sin(t)+height*.005))
    distance = np.hypot(x, y)
    z = np.sqrt(np.maximum(0, 1-distance**2))
    tilt = {"thinking": .65, "approval": -.5, "setup": .1}.get(state, .3)
    motion = 2*t if state == "thinking" else t
    if state == "idle":
        motion = .95*(1-math.cos(t))/2
    band = y + tilt*x + .15*np.sin(4*x+1.8*y+.9*math.sin(motion)) + .12*np.sin(7*x+2*z+.7*math.cos(motion))
    u = np.clip(.47+.69*band+.12*(1-z)+height*.008, 0, 1)
    rgb = np.stack([np.interp(u, [0,.18,.34,.46,.60,.83,1], c) for c in RAMP.T], axis=-1)
    rgb *= (.83+.17*z)[..., None]
    if state in ("idle", "waking"):
        rgb *= 1 - (.16 + .15*sleep if state == "idle" else .31*sleep)
    if state == "muted":
        rgb = rgb.mean(axis=-1, keepdims=True)*.65
    if state == "error":
        rgb = rgb[..., ::-1]
    alpha = np.clip((1-distance)*radius+.5, 0, 1)[..., None]
    return Image.fromarray(np.uint8(BACKGROUND+(rgb-BACKGROUND)*alpha))


CHARACTERS = Path(__file__).with_name("characters")
MUSE = Image.open(CHARACTERS / "meta-muse.webp").convert("RGBA")
BOT = Image.open(CHARACTERS / "grok-bot.webp").convert("RGBA")


def muse(state, t, shape):
    body = sleepy_face("muse", t if state == "waking" else 0).copy() if state in ("idle", "waking") else MUSE.copy()
    pen = ImageDraw.Draw(body)
    x, y = round(body.width * .503), round(body.height * .295)
    width, height = SHAPES[shape]
    if shape == "closed":
        pen.arc((x-9, y-6, x+9, y+2), 10, 170, fill="#43342c", width=3)
    else:
        pen.ellipse((x-width//2, y-height//2, x+width//2, y+height//2), fill="#4b3833")
        if height >= 10:
            pen.ellipse((x-width//4, y+2, x+width//4, y+height//2), fill="#cf9384")
    return place_body(body, state, t)


def grok_bot(state, t, shape):
    # Scale the upper face around its eye line. Only the interior of the disc
    # moves, leaving the rim and its contact with the navy background stable.
    body = BOT.copy()
    patch = (round(body.width*.49), round(body.height*.155),
             round(body.width*.865), round(body.height*.42))
    interior = Image.new("L", body.size)
    inset = round(body.width*.035)
    ImageDraw.Draw(interior).ellipse((inset, inset, body.width-inset, body.height-inset), fill=255)
    black = body.getpixel((body.width//2, body.height//2))
    eyes = Image.composite(body, Image.new("RGBA", body.size, black), interior).crop(patch)
    width, height = SHAPES[shape]
    scale_y = 1 + height*.016 - width*.017
    if state == "idle":
        scale_y = .14 + .035*(1-math.cos(t))/2
    elif state == "waking":
        scale_y = .14 + .86*t
    if state == "muted":
        scale_y = .32
    squint = eyes.resize((eyes.width, round(eyes.height*scale_y)), Image.Resampling.LANCZOS)
    body.paste(body.getpixel((body.width//2, body.height//2)), patch)
    shift = round(4*math.sin(t)) if state == "thinking" else 0
    body.paste(squint, (patch[0]+shift, patch[1]+(eyes.height-squint.height)//2))
    return place_body(Image.composite(body, BOT, interior), state, t)
