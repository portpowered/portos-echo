// Whether this screen has a font for a CJK caption's characters. Without one
// the browser draws each missing character as a font's notdef glyph: an empty
// box, or nothing at all. A character is missing when it draws exactly as
// U+10FFFD, a private-use code point no font covers, draws in the same font.
const CJK =
    /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/gu;
const NOTDEF = "\u{10FFFD}";
const SIZE = 24;

export class Glyphs {
    private context: CanvasRenderingContext2D | null | undefined;
    // Per font family: the notdef's pixels and each character's verdict.
    private readonly notdefs = new Map<string, Uint8ClampedArray>();
    private readonly known = new Map<string, boolean>();

    // True when any CJK character in `text` has no font on this screen.
    missing(text: string, family: string): boolean {
        const context = this.canvas();
        if (!context) return false;
        context.font = `600 ${SIZE}px ${family}`;
        for (const char of new Set(text.match(CJK))) {
            const key = `${family}\n${char}`;
            let absent = this.known.get(key);
            if (absent === undefined) {
                absent = same(
                    this.notdef(context, family),
                    draw(context, char),
                );
                this.known.set(key, absent);
            }
            if (absent) return true;
        }
        return false;
    }

    private canvas(): CanvasRenderingContext2D | null {
        if (this.context === undefined) {
            const canvas = document.createElement("canvas");
            canvas.width = SIZE * 2;
            canvas.height = SIZE * 2;
            this.context = canvas.getContext("2d", {
                willReadFrequently: true,
            });
        }
        return this.context;
    }

    private notdef(
        context: CanvasRenderingContext2D,
        family: string,
    ): Uint8ClampedArray {
        let pixels = this.notdefs.get(family);
        if (!pixels) {
            pixels = draw(context, NOTDEF);
            this.notdefs.set(family, pixels);
        }
        return pixels;
    }
}

function draw(
    context: CanvasRenderingContext2D,
    text: string,
): Uint8ClampedArray {
    const { width, height } = context.canvas;
    context.clearRect(0, 0, width, height);
    context.fillStyle = "#000";
    context.textBaseline = "middle";
    context.fillText(text, SIZE / 2, height / 2);
    return context.getImageData(0, 0, width, height).data;
}

function same(a: Uint8ClampedArray, b: Uint8ClampedArray): boolean {
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
    return true;
}
