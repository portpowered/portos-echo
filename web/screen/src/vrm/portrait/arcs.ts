// A fitted pose is a surface, not just joint angles. When the wrist turns
// through half a revolution, interpolating two sets of corrective offsets
// collapses its cross-section. Carry each loop on a moving frame instead.
// Only models explicitly describing a pair of swept, UV-mapped limbs opt in.
import * as T from "three";
import { armFilter, blendSocket, preserveReach } from "./reach";
import type { VRM } from "@pixiv/three-vrm";

interface Layout {
    arms: string;
    pads: string;
    body: string;
    start: number;
    end: number;
}

function valid(value: unknown): value is Layout {
    if (!value || typeof value !== "object") return false;
    const { arms, pads, body, start, end } = value as Partial<Layout>;
    const names = [arms, pads, body];
    return (
        names.every((v) => typeof v === "string" && !!v) &&
        new Set(names).size === 3 &&
        typeof start === "number" &&
        typeof end === "number" &&
        start > 0 &&
        end > start &&
        Number.isFinite(end)
    );
}

interface Guide {
    ids: number[];
    // The last section carries all distal vertices, including the separate pads.
    members: number[][];
    u: number;
}

type Socket = { rows: Guide[]; indices: number[]; coat: T.SkinnedMesh };

type Section = { center: T.Vector3; radial: T.Vector3 };

export type ArcSample = { points: Float32Array[]; sides: Section[][] };

function coordinate(m: T.SkinnedMesh, i: number) {
    const attr = m.geometry.attributes.position!;
    return [attr.getX(i), attr.getY(i), attr.getZ(i)].join(",");
}

// U is longitudinal, V goes around a loop. Group each side independently;
// the islands may be packed at different offsets. Include the flared rows
// inside the shoulder where the vertex X coordinate is not constant.
function guides(
    parts: T.SkinnedMesh[],
    body: Map<string, number>,
    sign: number,
    layout: Layout,
) {
    const arm = parts[0]!;
    const { position, uv } = arm.geometry.attributes;
    if (!uv || !position || uv.count !== position.count) return;
    const rows = new Map<number, number[]>();
    for (let i = 0; i < position.count; i++) {
        if (!position.getX(i)) return;
        if (sign * position.getX(i) < 0) continue;
        const key = uv.getX(i);
        if (!rows.has(key)) rows.set(key, []);
        rows.get(key)!.push(i);
    }
    if (rows.size < 4 || rows.size > 512) return;
    const sequence = [...rows].sort(([a], [b]) => a - b);
    const root = sequence[0]![1];
    if (
        root.length < 9 ||
        root.length > 1024 ||
        !root.every((i) => body.has(coordinate(arm, i)))
    )
        return;
    const span: Guide[] = [];
    for (const [, ids] of sequence) {
        const x =
            ids.reduce((sum, i) => sum + sign * position.getX(i), 0) /
            ids.length;
        if (x <= layout.end) {
            if (ids.length !== root.length) return;
            ids.sort((a, b) => uv.getY(a) - uv.getY(b));
            const members = parts.map((): number[] => []);
            members[0] = ids.slice();
            const u = T.MathUtils.inverseLerp(layout.start, layout.end, x);
            span.push({ ids, members, u: Math.max(0, u) });
        } else {
            if (!span.length) return;
            const distal = span[span.length - 1]!.members[0]!;
            for (const i of ids) distal.push(i);
        }
    }
    if (span.length < 4 || span[span.length - 1]!.u < 0.85) return;
    for (let p = 1; p < parts.length; p++) {
        const a = parts[p]!.geometry.attributes.position!;
        for (let i = 0; i < a.count; i++) {
            if (sign * a.getX(i) > 0)
                span[span.length - 1]!.members[p]!.push(i);
        }
    }
    return span;
}

// A proxy shares the static attributes and material, but no skin or shape
// keys. Uploaded positions are already deformed, in mesh-local space.
function proxy(source: T.SkinnedMesh) {
    const base = source.geometry,
        geom = new T.BufferGeometry();
    geom.setIndex(base.index);
    for (const [k, a] of Object.entries(base.attributes)) {
        if (!k.startsWith("skin") && k !== "tangent") geom.setAttribute(k, a);
    }
    const length = base.attributes.position!.count * 3;
    const allocate = () =>
        new T.Float32BufferAttribute(length, 3).setUsage(T.DynamicDrawUsage);
    const xyz = allocate(),
        normal = allocate();
    geom.setAttribute("position", xyz).setAttribute("normal", normal);
    for (const g of base.groups)
        geom.addGroup(g.start, g.count, g.materialIndex);
    const mesh = new T.Mesh(geom, source.material);
    mesh.frustumCulled = false;
    mesh.visible = false;
    mesh.renderOrder = source.renderOrder;
    mesh.castShadow = source.castShadow;
    mesh.receiveShadow = source.receiveShadow;
    mesh.matrixAutoUpdate = false;
    mesh.matrix.copy(source.matrix);
    source.parent!.add(mesh);
    // A UV island splits coincident vertices all the way to the toes.
    // Keep those duplicates for texture filtering, but share their light.
    const groups = new Map<string, number[]>();
    for (let i = 0; i < xyz.count; i++) {
        const key = coordinate(source, i);
        if (!groups.has(key)) groups.set(key, []);
        groups.get(key)!.push(i);
    }
    const cuts = [...groups.values()].filter((group) => group.length > 1);
    return { source, mesh, xyz, normal, cuts };
}

type Part = ReturnType<typeof proxy>;

function section(points: Float32Array, row: Guide): Section {
    const center = new T.Vector3(),
        radial = new T.Vector3(),
        vertex = new T.Vector3();
    // The UV cut duplicates the first vertex. Its twin does not contribute
    // twice to the centroid or to the first harmonic of the ring.
    const count = row.ids.length - 1;
    for (let i = 0; i < count; i++) {
        vertex.fromArray(points, 3 * row.ids[i]!);
        center.add(vertex);
        radial.addScaledVector(vertex, Math.cos((2 * Math.PI * i) / count));
    }
    return { center: center.divideScalar(count), radial: radial.normalize() };
}

function tangent(rows: Section[], i: number, out: T.Vector3) {
    return out
        .subVectors(
            rows[Math.min(rows.length - 1, i + 1)]!.center,
            rows[Math.max(0, i - 1)]!.center,
        )
        .normalize();
}

// Lock the boundary to the live skinned torso, across the material cut.
// Carry its offset through the socket so the welded edge won't leave a
// narrow crease when the torso bends differently from the interpolant.
function weld({ xyz }: Part, { rows, indices, coat }: Socket) {
    const pos = new T.Vector3(),
        delta = new T.Vector3(),
        v = new T.Vector3();
    for (const [column, i] of rows[0]!.ids.entries()) {
        coat.getVertexPosition(indices[column]!, pos);
        delta.subVectors(pos, v.fromBufferAttribute(xyz, i));
        xyz.setXYZ(i, pos.x, pos.y, pos.z);
        for (let r = 1; r < Math.min(12, rows.length); r++) {
            const j = rows[r]!.ids[column]!;
            const weight = 1 - T.MathUtils.smoothstep(r, 0, 12);
            v.fromBufferAttribute(xyz, j).addScaledVector(delta, weight);
            xyz.setXYZ(j, v.x, v.y, v.z);
        }
    }
}

// Match the GPU skinning calculation, including normals from corrective
// shapes. A direction has w=0 so joint translation cannot affect it.
function finishNormals({ normal }: Part, { rows, indices, coat }: Socket) {
    const n = new T.Vector3(),
        delta = new T.Vector3(),
        d = new T.Vector4();
    const shapes = coat.geometry.morphAttributes.normal ?? [];
    for (const [column, i] of rows[0]!.ids.entries()) {
        const j = indices[column]!;
        n.fromBufferAttribute(coat.geometry.attributes.normal!, j);
        shapes.forEach((shape, k) => {
            const w = coat.morphTargetInfluences?.[k] ?? 0;
            if (w) n.addScaledVector(delta.fromBufferAttribute(shape, j), w);
        });
        coat.applyBoneTransform(j, d.set(n.x, n.y, n.z, 0)).normalize();
        normal.setXYZ(i, d.x, d.y, d.z);
        blendSocket(normal, rows, column, delta.set(d.x, d.y, d.z), n);
    }
}

function chestSpace(mesh: T.SkinnedMesh, joint: number) {
    const rig = mesh.skeleton;
    return new T.Matrix4()
        .copy(mesh.bindMatrixInverse)
        .multiply(rig.bones[joint]!.matrixWorld)
        .multiply(rig.boneInverses[joint]!)
        .multiply(mesh.bindMatrix);
}
// This surface is re-normalized in every frame, even when the only motion
// is breathing. Accumulate unnormalized triangle normals directly into
// the dynamic buffer to preserve area weighting without per-index getters.
function recalculate({ mesh, xyz, normal, cuts }: Part) {
    const index = mesh.geometry.index?.array;
    const p = xyz.array,
        n = normal.array;
    if (!index) return mesh.geometry.computeVertexNormals();
    n.fill(0);
    function add(i: number, x: number, y: number, z: number) {
        n[i] = n[i]! + x;
        n[i + 1] = n[i + 1]! + y;
        n[i + 2] = n[i + 2]! + z;
    }
    for (let i = 0; i < index.length; i += 3) {
        const a = 3 * index[i]!,
            b = 3 * index[i + 1]!,
            c = 3 * index[i + 2]!;
        const bx = p[b]! - p[a]!,
            by = p[b + 1]! - p[a + 1]!,
            bz = p[b + 2]! - p[a + 2]!;
        const cx = p[c]! - p[a]!,
            cy = p[c + 1]! - p[a + 1]!,
            cz = p[c + 2]! - p[a + 2]!;
        const x = by * cz - bz * cy,
            y = bz * cx - bx * cz,
            z = bx * cy - by * cx;
        add(a, x, y, z);
        add(b, x, y, z);
        add(c, x, y, z);
    }
    for (const ids of cuts) {
        let x = 0,
            y = 0,
            z = 0;
        for (const i of ids) {
            x += n[3 * i]!;
            y += n[3 * i + 1]!;
            z += n[3 * i + 2]!;
        }
        for (const i of ids) normal.setXYZ(i, x, y, z);
    }
    for (let i = 0; i < n.length; i += 3) {
        const x = n[i]!,
            y = n[i + 1]!,
            z = n[i + 2]!;
        const inv = 1 / (Math.sqrt(x * x + y * y + z * z) || 1);
        n[i] = x * inv;
        n[i + 1] = y * inv;
        n[i + 2] = z * inv;
    }
    normal.needsUpdate = true;
}

// Bend progressively near the elbow, then carry the entire wrist and pads.
function flick(parts: Part[], rows: Guide[], angle: number) {
    const at = rows.find((row) => row.u > 0.4)!;
    const c = section(parts[0]!.xyz.array as Float32Array, at).center;
    for (const { members, u } of rows) {
        if (u <= 0.26) continue;
        const alpha = angle * T.MathUtils.smoothstep(u, 0.26, 0.56);
        const cos = Math.cos(alpha),
            sin = Math.sin(alpha);
        members.forEach((ids, p) => {
            const attr = parts[p]!.xyz;
            for (const i of ids) {
                const x = attr.getX(i) - c.x,
                    y = attr.getY(i) - c.y;
                attr.setXY(i, c.x + cos * x - sin * y, c.y + sin * x + cos * y);
            }
        });
    }
}

// A folded forearm passes in front of its partner. Choose which from
// the fitted wrist depths, never from a gesture name or fixed side.
function clearance(a: ArcSample, b: ArcSample, t: number) {
    function reach({ sides }: ArcSample) {
        const [l, r] = sides.map((s) => s[s.length - 1]!.center);
        return { cross: l!.x - r!.x, depth: l!.z - r!.z };
    }
    const p = reach(a),
        q = reach(b),
        front = p.cross > q.cross ? p : q;
    const cross = T.MathUtils.lerp(p.cross, q.cross, t);
    const amount = T.MathUtils.smoothstep(cross, -0.26, 0.12);
    const weight = T.MathUtils.smoothstep(
        Math.abs(p.cross - q.cross),
        0,
        0.072,
    );
    const space =
        front.cross > 0
            ? 0.19 *
              T.MathUtils.smoothstep(4 * t * (1 - t), 0, 0.6) *
              amount *
              weight
            : 0;
    return front.depth > 0
        ? [space * 0.6, -space * 0.4]
        : [-space * 0.4, space * 0.6];
}
function transport(
    parts: Part[],
    rows: Guide[],
    side: number,
    a: ArcSample,
    b: ArcSample,
    t: number,
    chest: T.Matrix4,
    pass: number,
) {
    const start = a.sides[side]!,
        end = b.sides[side]!;
    const mid = rows.map(({ u }, i) => {
        const l = start[i]!.center,
            r = end[i]!.center;
        const center = new T.Vector3().lerpVectors(l, r, t);
        // The elbow and wrist sweep forward as they cross the torso. Scale
        // the excursion with travel so a stationary arm stays stationary.
        const room = 0.748 - Math.max(l.z, r.z);
        const excursion = Math.min(room, 0.255 * l.distanceTo(r));
        const arc = 4 * t * (1 - t) * u * u * (2 - u) * excursion;
        center.z += arc;
        const lift = pass * T.MathUtils.smoothstep(i / rows.length, 0.08, 0.48);
        center.z += lift * (pass < 0 ? 0.31 : 1 - 0.82 * u * u);
        center.z -= arc * T.MathUtils.smoothstep(-pass, 0, 0.05) * 0.72;
        center.y += lift * 0.75;
        center.x += (side ? 1 : -1) * 0.35 * arc;
        center.y -= 0.08 * arc;
        return center;
    });
    preserveReach(mid, start, end, t);
    const dir = new T.Vector3(),
        x = new T.Vector3(),
        y = new T.Vector3(),
        cross = new T.Vector3();
    const qa = new T.Quaternion(),
        qb = new T.Quaternion(),
        twist = new T.Quaternion();
    const v = new T.Vector3(),
        w = new T.Vector3(),
        linear = new T.Vector3();
    let roll = 0;
    for (const [i, row] of rows.entries()) {
        const l = start[i]!,
            r = end[i]!;
        dir.subVectors(
            mid[Math.min(i + 1, rows.length - 1)]!,
            mid[Math.max(0, i - 1)]!,
        ).normalize();
        qa.setFromUnitVectors(tangent(start, i, x), dir);
        qb.setFromUnitVectors(tangent(end, i, y), dir);
        x.copy(l.radial).applyQuaternion(qa).projectOnPlane(dir).normalize();
        y.copy(r.radial).applyQuaternion(qb).projectOnPlane(dir).normalize();
        // Transport both frames onto the new tangent, then interpolate
        // their roll about it, unwrapping over the length of the arm.
        const angle = Math.atan2(dir.dot(cross.crossVectors(x, y)), x.dot(y));
        roll = angle + Math.round((roll - angle) / (2 * Math.PI)) * 2 * Math.PI;
        qa.premultiply(twist.setFromAxisAngle(dir, roll * t));
        qb.premultiply(twist.setFromAxisAngle(dir, roll * (t - 1)));
        const blend = T.MathUtils.smoothstep(i, 0, 14);
        for (const [p, ids] of row.members.entries()) {
            const { xyz } = parts[p]!;
            for (const j of ids) {
                v.fromArray(a.points[p]!, j * 3);
                w.fromArray(b.points[p]!, j * 3);
                if (blend < 1) linear.lerpVectors(v, w, t);
                v.sub(l.center).applyQuaternion(qa);
                w.sub(r.center).applyQuaternion(qb);
                v.lerp(w, t).add(mid[i]!);
                if (blend < 1) v.lerp(linear, 1 - blend);
                v.applyMatrix4(chest);
                xyz.setXYZ(j, v.x, v.y, v.z);
            }
        }
    }
}

export function createArcs(vrm: VRM, specs: unknown) {
    if (!valid(specs)) return;
    const arms: T.SkinnedMesh[] = [],
        pads: T.SkinnedMesh[] = [],
        body: T.SkinnedMesh[] = [];
    vrm.scene.traverse((object) => {
        const m = object as T.SkinnedMesh;
        if (!m.isSkinnedMesh || !m.parent || Array.isArray(m.material)) return;
        if (m.material.name === specs.arms) arms.push(m);
        if (m.material.name === specs.pads) pads.push(m);
        if (m.material.name === specs.body) body.push(m);
    });
    const count = (m: T.SkinnedMesh) =>
        m.geometry.attributes.position?.count ?? 0;
    const arm = arms[0],
        coat = body.sort((a, b) => count(b) - count(a))[0];
    const bone = vrm.humanoid?.getRawBoneNode("upperChest");
    if (!bone || !arm || !coat || arms.length !== 1) return;
    if (!pads.length || pads.length > 4) return;
    const joint = arm.skeleton?.bones.findIndex((b) => b === bone);
    if (joint == null || joint < 0 || !arm.skeleton.boneInverses[joint]) return;
    const sources = [arm, ...pads];
    for (const m of [...sources, ...body]) {
        const attrs = m.geometry.attributes;
        const { position } = attrs;
        if (!m.skeleton || !position || position.count > 200000) return;
        if (!attrs.normal || !attrs.skinIndex || !attrs.skinWeight) return;
    }
    const boundary = new Map<string, number>();
    for (let i = 0; i < coat.geometry.attributes.position!.count; i++)
        boundary.set(coordinate(coat, i), i);
    const left = guides(sources, boundary, -1, specs),
        right = guides(sources, boundary, 1, specs);
    if (!left || !right) return;
    const sides = [left, right],
        parts = sources.map(proxy);
    const filters = sides.map(armFilter);
    const sockets = sides.map((rows) => ({
        rows,
        coat,
        indices: rows[0]!.ids.map((i) => boundary.get(coordinate(arm, i))!),
    }));
    function sample(): ArcSample {
        const inverse = chestSpace(arm!, joint).invert(),
            v = new T.Vector3();
        const points = parts.map(({ source, mesh, xyz }) => {
            const data = new Float32Array(xyz.count * 3);
            for (let i = 0; i < xyz.count; i++) {
                if (mesh.visible) v.fromBufferAttribute(xyz, i);
                else source.getVertexPosition(i, v);
                v.applyMatrix4(inverse).toArray(data, 3 * i);
            }
            return data;
        });
        return {
            points,
            sides: sides.map((rows) =>
                rows.map((row) => section(points[0]!, row)),
            ),
        };
    }
    function reset() {
        for (const { source, mesh } of parts) {
            mesh.visible = false;
            source.visible = true;
        }
    }
    function move(a: ArcSample, b: ArcSample, t: number, angle = 0) {
        if (!Number.isFinite(t)) return reset();
        const chest = chestSpace(arm!, joint);
        if (a === b || t <= 0 || t >= 1) {
            // Use the exact authored surface, in the current chest frame.
            // Rebuild normals even at rest: bind-space morph normals need
            // not agree with a surface corrected after skinning.
            const key = t <= 0 ? a : b;
            parts.forEach(({ xyz }, p) => {
                xyz.array.set(key.points[p]!);
                xyz.applyMatrix4(chest);
            });
        } else {
            const d = clearance(a, b, t);
            sides.forEach((rows, s) =>
                transport(parts, rows, s, a, b, t, chest, d[s]!),
            );
        }
        if (angle && Number.isFinite(angle)) flick(parts, left!, angle);
        for (const socket of sockets) weld(parts[0]!, socket);
        for (const part of parts) {
            const { source, mesh, xyz } = part;
            source.visible = false;
            mesh.visible = true;
            xyz.needsUpdate = true;
            recalculate(part);
        }
        for (const filter of filters) filter(parts[0]!.normal);
        for (const socket of sockets) finishNormals(parts[0]!, socket);
    }
    return { sample, move, reset };
}
