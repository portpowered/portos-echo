"""Generate Companion's show_emotion faces with Codex image generation (owner, 2026-12-04).

Each face is one edit of neutral.png, made the same way as the state frames in prompts.md: the
same frame prompt with one change. Run it from inside a git worktree with a signed-in `codex` CLI:

    python3 scripts/packs/companion/emotes.py [face ...]

Every image is reviewed by eye before it is committed; regenerate any face that is off-model,
has wrong anatomy or text, or does not read as its emotion. The builder never draws a face.
"""
import argparse
from pathlib import Path
import subprocess
import sys

from PIL import Image

ART = Path(__file__).with_name("art")
SIZE = (1024, 1536)
FRAME = (
    "Edit this animation frame of an original anime character to make the next frame of the same animation. "
    "Keep the image IDENTICAL everywhere except the change described below: the same adult woman, same portrait "
    "2:3 canvas, same framing, scale and position with her hair crown just under the top edge and her body cut at "
    "the bottom edge, same outlines, colours and cel shading, same indigo wavy bob with mint hair clip, same teal "
    "and cream high-collar jacket with every fold and seam where it is, same actual transparent background with "
    "true alpha. Nothing may be moved, resized, re-posed, restyled, mirrored or added. THE ONLY CHANGE: {change} "
    "No glow, shadow, text, border or backdrop."
)
FACE_ONLY = (
    "Only the head, hair and face change; the neck, collar, shoulders, arms and whole jacket stay exactly where "
    "they are."
)
FACES = {
    "sad": "she looks sad: inner brows raised and drawn together, eyes open, softly lowered and a little glossy, "
    "a small downturned closed-mouth frown, head lowered a touch.",
    "angry": "she looks playfully angry, mock anger: brows pulled down hard toward her nose in a sharp V, eyes "
    "narrowed and glaring at the viewer, cheeks a little puffed and flushed, lips pressed in a tight pout.",
    "surprised": "she looks surprised: brows raised high, eyes wide open and round with small pupils, mouth open "
    "in a small round 'o', head pulled back a touch.",
    "laughing": "she is laughing: eyes squeezed shut in happy upward-curved arcs, mouth wide open in a big laugh "
    "showing her upper teeth and tongue, cheeks lifted, head tipped back slightly.",
    "love": "she looks lovestruck and adoring: eyes half closed and soft with a warm gaze at the viewer, rosy "
    "blushing cheeks, a dreamy gentle closed-mouth smile, head tilted a little to viewer-right.",
    "confused": "she looks confused: one brow raised high and the other lowered, eyes looking at the viewer, "
    "head tilted about 8 degrees toward viewer-left, lips closed and pushed to one side in a puzzled crooked line.",
    "sleepy": "she looks sleepy: eyelids drooping heavily, almost closed, brows relaxed, head drooping a little "
    "forward and to one side, lips closed in a slack calm line.",
    "wink": "she winks: her eye on viewer-left is closed in a happy upward-curved arc while her eye on "
    "viewer-right stays open looking at the viewer, a cheeky closed-mouth smile.",
}


def prompt(face, out):
    change = f"{FACES[face]} {FACE_ONLY}"
    return (
        "Use your built-in image generation tool to edit the attached image, with transparent output. "
        + FRAME.format(change=change)
        + f" Save the generated PNG as {out.as_posix()} exactly as the tool made it: never composite, patch, "
        "retouch or blend it with the source or any other image in code. Reply with only that path."
    )


def generate(face, root):
    out = Path(".art-out") / f"{face}.png"
    (root / out).unlink(missing_ok=True)
    (root / out).parent.mkdir(exist_ok=True)
    subprocess.run(["codex", "exec", "--sandbox", "workspace-write", "--image", str(ART / "neutral.png")],
                   input=prompt(face, out), text=True, cwd=root, check=True, stdout=subprocess.DEVNULL)
    image = Image.open(root / out)
    if image.mode != "RGBA" or image.getchannel("A").getextrema()[0] != 0:
        raise ValueError(f"{face}: no transparent background")
    if image.size != SIZE:
        image = image.resize(SIZE, Image.Resampling.LANCZOS)
    image.save(ART / f"{face}.png", optimize=True)
    return ART / f"{face}.png"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("faces", nargs="*", help=", ".join(FACES))
    args = parser.parse_args()
    if unknown := set(args.faces) - set(FACES):
        parser.error(f"unknown faces: {sorted(unknown)}")
    root = Path(subprocess.run(["git", "rev-parse", "--show-toplevel"], capture_output=True, text=True,
                               check=True).stdout.strip())
    for face in args.faces or FACES:
        print(generate(face, root), file=sys.stderr)


if __name__ == "__main__":
    main()
