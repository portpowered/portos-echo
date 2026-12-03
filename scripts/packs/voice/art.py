"""Draw the 768 x 448 pack frames. The release ships the frozen encoded archives."""
import math
from pathlib import Path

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


def mascot(state, t, shape):
    body = MASTER.copy()
    pen = ImageDraw.Draw(body)
    w, h = body.size
    mx, my = round(w * .5), round(h * .58)
    width, height = SHAPES[shape]
    if width:
        pen.ellipse((mx-width//2, my-height//2, mx+width//2, my+height//2), fill="#153431")
        if height >= 10:
            pen.ellipse((mx-width//4, my+1, mx+width//4, my+height//2-1), fill="#dc937d")
    if state == "idle":
        body = body.rotate(2.4*(1-math.cos(t))/2, Image.Resampling.BICUBIC, expand=True)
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
    body = body.resize((round(w*height/h), height), Image.Resampling.LANCZOS)
    body = body.rotate(angle, Image.Resampling.BICUBIC, expand=True)
    cx = 235 if state in CARD else 290
    canvas.paste(body, (cx-body.width//2, round(219-body.height/2-lift)), body)
    return canvas


def orb(state, t, shape):
    width, height = SHAPES[shape]
    x0 = 235 if state in CARD else 290
    radius = 157 if state in CARD else 172
    pulse = {"listening": .045, "thinking": .02, "connecting": .085, "happy": .06}.get(state, 0)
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
    body = MUSE.copy()
    pen = ImageDraw.Draw(body)
    x, y = round(body.width * .503), round(body.height * .295)
    width, height = SHAPES[shape]
    if shape == "closed":
        pen.arc((x-9, y-6, x+9, y+2), 10, 170, fill="#43342c", width=3)
    else:
        pen.ellipse((x-width//2, y-height//2, x+width//2, y+height//2), fill="#4b3833")
        if height >= 10:
            pen.ellipse((x-width//4, y+2, x+width//4, y+height//2), fill="#cf9384")
    if state == "idle":
        # Expand the plush slightly from its feet while keeping the floor line fixed.
        breath = (1-math.cos(t))/2
        body = body.resize((round(body.width*(1-.018*breath)), body.height), Image.Resampling.LANCZOS)
        canvas = place_body(body, state, t)
        top, floor = 35, 403
        rise = round(5*breath)
        pose = canvas.crop((0, top, SIZE[0], floor)).resize((SIZE[0], floor-top+rise), Image.Resampling.LANCZOS)
        canvas.paste(pose, (0, top-rise))
        return canvas
    return place_body(body, state, t)


def grok_bot(state, t, shape):
    # Scale the upper face around its eye line. Only the interior of the disc
    # moves, leaving the rim and its contact with the navy background stable.
    body = BOT.copy()
    patch = (round(body.width*.49), round(body.height*.155),
             round(body.width*.865), round(body.height*.42))
    eyes = body.crop(patch)
    width, height = SHAPES[shape]
    scale_y = 1 + height*.016 - width*.017
    if state == "idle":
        scale_y -= .85*((1-math.cos(t))/2)**6
    if state == "muted":
        scale_y = .32
    squint = eyes.resize((eyes.width, round(eyes.height*scale_y)), Image.Resampling.LANCZOS)
    body.paste(body.getpixel((body.width//2, body.height//2)), patch)
    shift = round(4*math.sin(t)) if state == "thinking" else 0
    body.paste(squint, (patch[0]+shift, patch[1]+(eyes.height-squint.height)//2))
    return place_body(body, state, t)
