// A cage is optional scene data, never code. Each of ten keys has a grid
// at the key and four more along the arc to its neighbour, including 10→1.
type Triple = [number, number, number];
interface Grid {
    shape: Triple;
    min: Triple;
    max: Triple;
}
export interface Field {
    data: Int16Array | Float32Array;
    factor: number;
}
export interface CageData {
    grid: Grid;
    fields: Field[];
}
interface Packed {
    version: 1;
    grid: Grid;
    zipped: boolean;
    layers: [number, string, string, number][];
}

export const keys = 10;
export const steps = 5;
const count = keys * steps;
const triple = (v: unknown): v is Triple =>
    Array.isArray(v) && v.length === 3 && v.every(Number.isFinite);

function valid(value: unknown): value is Packed {
    const p = value as Packed | undefined;
    if (
        p?.version !== 1 ||
        typeof p.zipped !== "boolean" ||
        !Array.isArray(p.layers) ||
        p.layers.length !== count
    )
        return false;
    const g = p.grid;
    if (!g || !triple(g.min) || !triple(g.max) || !triple(g.shape))
        return false;
    const n = g.shape.reduce((a, b) => a * b, 1);
    if (
        n > 49 ** 3 ||
        !g.shape.every(
            (x, i) =>
                Number.isInteger(x) &&
                x >= 2 &&
                x <= 64 &&
                g.min[i]! >= -10 &&
                g.max[i]! <= 10 &&
                g.max[i]! - g.min[i]! >= 0.01,
        )
    )
        return false;
    return p.layers.every(
        (arr, i) =>
            Array.isArray(arr) &&
            arr.length === 4 &&
            arr[0] === i &&
            typeof arr[1] === "string" &&
            arr[1].length > 0 &&
            arr[1].length <= n * 16 + 1024 &&
            ["f32", "i16", "delta16"].includes(arr[2]) &&
            Number.isFinite(arr[3]) &&
            arr[3] > 0 &&
            arr[3] <= 1,
    );
}

function bytes(text: string) {
    const native = (
        Uint8Array as unknown as {
            fromBase64?: (s: string) => Uint8Array<ArrayBuffer>;
        }
    ).fromBase64;
    if (native) return native(text);
    const ascii = atob(text),
        out = new Uint8Array(ascii.length);
    for (let i = 0; i < out.length; i++) out[i] = ascii.charCodeAt(i);
    return out;
}

// Bound the decoded stream before allocating geometry. A truncated grid or
// oversized gzip stream disables the entire extension, never just one pose.
async function inflate(
    raw: Uint8Array<ArrayBuffer>,
    size: number,
    signal?: AbortSignal,
) {
    const out = new Uint8Array(size);
    const reader = new Blob([raw])
        .stream()
        .pipeThrough(new DecompressionStream("gzip"))
        .getReader();
    let pos = 0;
    try {
        while (!signal?.aborted) {
            const part = await reader.read();
            if (part.done) return pos === size ? out : undefined;
            if (part.value.length > size - pos) return;
            out.set(part.value, pos);
            pos += part.value.length;
        }
    } finally {
        await reader.cancel();
    }
}

// Byte planes are X low/high, then Y and Z. Each channel stores the modular
// difference from the previous site in x-fastest order, starting at zero.
function deltas(src: Uint8Array, n: number) {
    const out = new Int16Array(n * 3);
    for (let c = 0; c < 3; c++) {
        let prev = 0;
        for (let i = 0; i < n; i++) {
            const at = c * 2 * n + i;
            prev = (prev + src[at]! + (src[at + n]! << 8)) & 65535;
            out[i * 3 + c] = prev;
        }
    }
    return out;
}

export async function readCage(
    value: unknown,
    signal?: AbortSignal,
): Promise<CageData | undefined> {
    if (!valid(value)) return;
    const { grid, layers, zipped } = value;
    const n = grid.shape.reduce((a, b) => a * b, 1);
    const fields: Field[] = [];
    try {
        for (const [, text, kind, factor] of layers) {
            if (signal?.aborted) return;
            const size = n * (kind === "f32" ? 12 : 6);
            const raw = bytes(text);
            const src = zipped ? await inflate(raw, size, signal) : raw;
            if (!src || src.byteLength !== size) return;
            const data =
                kind === "delta16"
                    ? deltas(src, n)
                    : kind === "i16"
                      ? new Int16Array(src.buffer)
                      : new Float32Array(src.buffer);
            for (const v of data) if (!(Math.abs(v * factor) <= 4)) return;
            fields.push({ data, factor });
        }
    } catch {
        return;
    }
    return { grid, fields };
}
