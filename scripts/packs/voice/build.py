"""Build a new immutable edition on Linux with Pillow, numpy and ffmpeg."""
import argparse
import gzip
import json
import math
from pathlib import Path
import subprocess
import tarfile
import tempfile

from art import CARD, SHAPES, SIZE, grok_bot, mascot, muse, orb
from dots_clips import FACES, FPS as DOTS_FPS, clips as dots_clips
from dots_faces import DISABLED, render as dots_render

VERSIONS = {"dots": "1.7.0", "voice-orb": "1.4.0", "meta-muse": "1.3.0", "grok-bot": "1.3.0"}
# clock top %, date top %, clock size, weight, color, date size and color.
CLOCKS = {
    "dots": (77, 69, 68, 700, "#F4F7FF", 23, "#9BCDF9"),
    "grok-bot": (77, 69, 62, 600, "#F3F3EB", 22, "#BBC5D2"),
    "meta-muse": (68, 89, 66, 500, "#F5E8CE", 25, "#D8CDBE"),
    "voice-orb": (68, 89, 68, 400, "#E1F1FF", 24, "#B4CEE9"),
}
STATES = ("idle", "listening", "connecting", "thinking", "speaking", "setup", "approval", "error", "muted", "happy")
SYLLABLES = ("closed", "half", "a", "open", "e", "closed", "u", "o", "half", "i", "closed", "half")


def encode(folder, name, images, mode, fps=8, held=False):
    pixels = b"".join(image.tobytes() for image in images)
    for ext, codec in (("webm", ["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", "26"]),
                       ("mp4", ["-c:v", "libx264", "-bf", "0", "-crf", "18", "-movflags", "+faststart"])):
        timing = ["-vf", "setpts=if(eq(N\\,2)\\,79\\,N)", "-fps_mode", "vfr"] if held else []
        subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-f", "rawvideo", "-pixel_format", "rgb24",
                        "-video_size", f"{SIZE[0]}x{SIZE[1]}", "-framerate", str(fps), "-i", "pipe:0",
                        *timing, "-an", "-threads", "2", *codec, "-pix_fmt", "yuv420p",
                        str(folder/f"{name}.{ext}")], input=pixels, check=True)
    return {"mode": mode, "mp4": name+".mp4", "webm": name+".webm"}


def clip(folder, state, draw):
    held = state in CARD or state == "muted"
    # Idle spans one breath. Waking opens the eyes once on connection.
    idle = state == "idle"
    frames = 40 if idle else (4 if state == "waking" else (3 if held else 24))
    images = []
    for i in range(frames):
        phase = i/(frames-1) if state == "waking" else math.tau*i/frames
        shape = SYLLABLES[i//2] if state == "speaking" else "closed"
        images.append(draw(state, phase, shape))
    return encode(folder, state, images, "once" if state in ("happy", "waking") else "loop", held=held)


def dots_faces(folder, character):
    """Dots' ten faces, its awake idle and its thinking state: 12 fps clips that leave and return to rest."""
    poses = dots_clips()
    draw = {name: [dots_render(pose) for pose in frames] for name, frames in poses.items()}
    character["emotes"] = {face: encode(folder, f"face-{face}", draw[face], "once", DOTS_FPS) for face in FACES}
    character["states"]["disabled"] = {"clip": encode(folder, "disabled", [dots_render(DISABLED)] * 3,
                                                       "loop", held=True)}
    character["states"]["wake"] = {"clip": encode(folder, "wake", draw["wake"], "loop", DOTS_FPS)}
    character["states"]["thinking"] = {
        "enter": encode(folder, "thinking-in", draw["thinking-in"], "once", DOTS_FPS),
        "clip": encode(folder, "thinking-loop", draw["thinking-loop"], "loop", DOTS_FPS),
        "exit": encode(folder, "thinking-out", draw["thinking-out"], "once", DOTS_FPS),
    }


def build(out, name, draw):
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        mouth = {}
        for shape in SHAPES:
            file = "rest.png" if shape == "closed" else f"{shape}.webp"
            mouth[shape] = file
            draw("rest", 0, shape).save(folder/file, **({"lossless": True} if shape != "closed" else {}))
        # Dots draws its faces and thinking state from dots_clips.py instead.
        drawn = [state for state in STATES if name != "dots" or state not in ("happy", "thinking")]
        clips = {state: clip(folder, state, draw) for state in drawn}
        emotes = {"happy": clips.pop("happy")} if "happy" in clips else {}
        character = {"rest": "rest.png", "mouth": mouth, "emotes": emotes,
                     "states": {state: {"clip": value} for state, value in clips.items()}}
        character["states"]["connecting"]["enter"] = clip(folder, "waking", draw)
        if name == "dots":
            dots_faces(folder, character)
        clock_y, date_y, size, weight, color, date_size, date_color = CLOCKS[name]
        layout = {"safe_area": {"x": 0, "y": 0, "width": 100, "height": 100},
                  "stage": {"anchor": {"x": 50, "y": 50}, "scale": 2, "background": "#101827"},
                  "slots": {"clock": {"x": 95, "y": clock_y}, "date": {"x": 95, "y": date_y},
                            "status": {"x": 80, "y": 14, "font_scale": 1},
                            **{slot: {"x": 70, "y": 24} for slot in ("approval", "error", "link_code")}},
                  "css": "theme.css"}
        style = Path(__file__).with_name("clock.css").read_text()
        style += f".pack-clock {{ font-size: {size}px; font-weight: {weight}; color: {color}; }}\n"
        style += f".pack-date {{ font-size: {date_size}px; color: {date_color}; }}\n"
        (folder/"theme.css").write_text(style)
        (folder/"pack.json").write_text(json.dumps(dict(format=1, name=name, version=VERSIONS[name],
                                                        character=character, layout=layout), indent=2))
        with (out/f"{name}-{VERSIONS[name]}.screenpack.tar.gz").open("xb") as stream:
            with gzip.GzipFile(filename="", fileobj=stream, mode="wb", mtime=0) as gz:
                with tarfile.open(fileobj=gz, mode="w", format=tarfile.USTAR_FORMAT) as archive:
                    for path in sorted(folder.iterdir()):
                        info = tarfile.TarInfo(path.name)
                        info.size = path.stat().st_size
                        with path.open("rb") as member:
                            archive.addfile(info, member)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    renderers = {"dots": mascot, "voice-orb": orb, "meta-muse": muse, "grok-bot": grok_bot}
    parser.add_argument("--pack", choices=renderers, action="append")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    for name in args.pack or renderers:
        build(args.out, name, renderers[name])
