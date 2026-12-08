"""Render review boards of Dots' clips: a few frames of each clip, large, plus an animated GIF per clip."""
import argparse
from pathlib import Path

from PIL import Image, ImageDraw

from dots_clips import FPS, clips
from art import SIZE, mascot
from dots_faces import DISABLED, REST, render

CROP = (130, 30, 450, 410)


def board(names, all_clips, picks=7, cell=170, at=None):
    """Each clip's row shows `picks` evenly spaced frames, or the frames listed in `at`."""
    columns = len(at) if at else picks
    height = round(cell * (CROP[3] - CROP[1]) / (CROP[2] - CROP[0]))
    out = Image.new("RGB", (cell * columns + 110, (height + 4) * len(names)), (8, 12, 20))
    pen = ImageDraw.Draw(out)
    for row, name in enumerate(names):
        poses = all_clips[name]
        y = row * (height + 4)
        pen.text((4, y + height // 2), name, fill=(220, 225, 240))
        for n in range(columns):
            i = at[n] if at else round(n * (len(poses) - 1) / (picks - 1))
            frame = render(poses[i]).crop(CROP).resize((cell, height), Image.Resampling.LANCZOS)
            out.paste(frame, (110 + n * cell, y))
            pen.text((112 + n * cell, y + 2), str(i), fill=(150, 160, 180))
    return out


def disabled_board():
    """Compare the sleeping idle, awake rest and signed-out pose at stage size."""
    w, h = SIZE
    out = Image.new("RGB", (w, 3*h))
    pen = ImageDraw.Draw(out)
    for row, (label, frame) in enumerate([("Idle", mascot("idle", 0, "closed")),
                                           ("Awake", render(REST)), ("Disabled", render(DISABLED))]):
        out.paste(frame, (0, row*h))
        pen.text((16, row*h + 16), label, fill="white")
    return out


def gif(poses, path):
    frames = [render(p).crop((60, 0, 520, 448)) for p in poses]
    frames[0].save(path, save_all=True, append_images=frames[1:], duration=round(1000 / FPS), loop=0)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--gif", action="store_true")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    disabled_board().save(args.out / "idle-disabled.png")
    every = clips()
    faces = ["happy", "sad", "angry", "surprised", "laughing", "love", "confused", "sleepy", "wink", "thinking"]
    board(faces[:5], every).save(args.out / "faces-1.png")
    board(faces[5:], every).save(args.out / "faces-2.png")
    board(["thinking-in", "thinking-loop", "thinking-out"], every).save(args.out / "thinking-state.png")
    # The awake idle around its first blink, its glance and its second blink.
    board(["wake"], every, at=[0, 22, 23, 24, 25, 40, 44, 50, 56, 83, 84, 86]).save(args.out / "wake.png")
    if args.gif:
        for name, poses in every.items():
            gif(poses, args.out / f"{name}.gif")
