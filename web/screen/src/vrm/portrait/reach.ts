import { MathUtils, Vector3, type BufferAttribute } from "three";

// A bent elbow can turn a single ring of triangles toward the rim light.
// Smooth along each strand of the arm, keeping the weld, hand and UV cuts
// intact. Read a column before writing it, reusing the same scratch space.
export function armFilter(rows: { ids: number[] }[]) {
    const length = rows.length;
    const scratch = new Float32Array(3 * length);
    const v = new Vector3(),
        sample = new Vector3();
    return (normal: BufferAttribute) => {
        for (let c = 0; c < rows[0]!.ids.length; c++) {
            for (let r = 0; r < length; r++)
                v.fromBufferAttribute(normal, rows[r]!.ids[c]!).toArray(
                    scratch,
                    3 * r,
                );
            for (let r = 1; r < length - 1; r++) {
                v.set(0, 0, 0);
                const end = Math.min(length - 1, r + 4);
                for (let j = Math.max(0, r - 4); j <= end; j++)
                    v.addScaledVector(
                        sample.fromArray(scratch, 3 * j),
                        5 - Math.abs(j - r),
                    );
                if (v.lengthSq() < 1e-8) continue;
                v.normalize();
                normal.setXYZ(rows[r]!.ids[c]!, v.x, v.y, v.z);
            }
        }
    };
}

// A single welded row leaves a bright ring where the arm's own triangle
// normals take over. Taper the coat direction into the flared socket, with
// the seam fixed and at least the distal half lit entirely by its own shape.
export function blendSocket(
    normal: BufferAttribute,
    rows: { ids: number[] }[],
    column: number,
    coat: Vector3,
    v: Vector3,
) {
    const end = Math.min(25, Math.floor(rows.length / 2));
    for (let r = 1; r < end; r++) {
        const i = rows[r]!.ids[column]!;
        const weight = 0.84 * (1 - MathUtils.smoothstep(r, 2, end));
        v.fromBufferAttribute(normal, i).lerp(coat, weight);
        if (v.lengthSq() < 1e-8) continue;
        v.normalize();
        normal.setXYZ(i, v.x, v.y, v.z);
    }
}

interface Joint {
    center: Vector3;
}

// Opposing sweeps can put several neighboring guide rings in the same
// place mid-gesture. Transport the interpolated length along the new path
// from the shoulder out. Let the wrist travel rather than squeezing it.
export function preserveReach(
    mid: Vector3[],
    start: Joint[],
    end: Joint[],
    t: number,
) {
    if (t <= 0 || t >= 1 || mid.length < 4) return;
    const segment = new Vector3();
    const delta = new Vector3();
    const guide = new Vector3();
    const result: Vector3[] = [];
    const a = new Vector3(),
        b = new Vector3(),
        bias = new Vector3();
    for (let i = 1; i < mid.length; i++) {
        const p = mid[i]!;
        segment.subVectors(p, mid[i - 1]!);
        // The wrist may need to turn through nearly 180 degrees. Give it
        // a forward arc so the tangent never snaps through zero halfway.
        const a0 = start[i - 1]!.center;
        const b0 = end[i - 1]!.center;
        a.subVectors(start[i]!.center, a0).normalize();
        b.subVectors(end[i]!.center, b0).normalize();
        const swing = MathUtils.smoothstep(-a.dot(b), 0, 0.87);
        const d = segment.length();
        const length = MathUtils.lerp(
            start[i]!.center.distanceTo(start[i - 1]!.center),
            end[i]!.center.distanceTo(end[i - 1]!.center),
            t,
        );
        if (swing > 0) {
            const axis = a.sub(b).normalize();
            bias.set(0, 0, 1).projectOnPlane(axis);
            if (bias.lengthSq() < 0.02) bias.set(1, 0, 0).projectOnPlane(axis);
            const turn =
                swing *
                4 *
                t *
                (1 - t) *
                MathUtils.smoothstep(i, 8, mid.length - 1);
            const adjusted = segment
                .clone()
                .addScaledVector(bias.normalize(), turn * length * 0.64);
            if (adjusted.lengthSq() > 1e-12) {
                adjusted.setLength(MathUtils.lerp(d, length, turn));
                delta.add(adjusted).sub(segment);
            }
            segment.copy(adjusted);
        }
        // Use the wider tangent at tight bends. Decay the correction at
        // the socket so the shoulder weld continues to follow the chest.
        const near = Math.max(0, i - 3);
        const far = Math.min(mid.length - 1, i + 2);
        guide.subVectors(mid[far]!, mid[near]!);
        // A nearly cancelled tangent should have diminishing influence
        // instead of reversing a full length correction in a single tick.
        const floor = 0.16 * length * (far - near);
        guide.divideScalar(Math.max(1e-9, Math.hypot(guide.length(), floor)));
        const strength = MathUtils.smoothstep(i, 0, 9);
        const change = length - segment.length();
        const step = MathUtils.clamp(change, -d * 0.72, length * 0.95);
        delta.addScaledVector(guide, strength * step * 0.94);
        // Delay mutation until all tangent estimates have consumed the point.
        result[i] = p.clone().add(delta);
    }
    for (let i = 1; i < mid.length; i++) mid[i]!.copy(result[i]!);
}
