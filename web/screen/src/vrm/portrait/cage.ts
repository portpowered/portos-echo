import * as T from "three";
import { keys, steps, type Field, type CageData } from "./cage-data";

// All coordinates, including field vectors, are world metres. Samples sit
// at both endpoints of the domain. Move the unit cube's endpoints to texel
// centres so the GPU's trilinear reconstruction agrees with the fitter.
const header = `
uniform highp sampler3D pose0;
uniform highp sampler3D pose1;
uniform highp sampler3D pose2;
uniform highp sampler3D pose3;
uniform vec4 fieldWeights;
uniform vec3 fieldOrigin;
uniform vec3 fieldScale;
uniform vec3 fieldH;
vec3 warpAt(vec3 world) {
  vec3 uvw=world*fieldScale+fieldOrigin;
  vec3 d=texture(pose1,uvw).xyz*fieldWeights.y;
  if (fieldWeights.z!=0.) d+=texture(pose2,uvw).xyz*fieldWeights.z;
  if (fieldWeights.x!=0.) d+=texture(pose0,uvw).xyz*fieldWeights.x;
  if (fieldWeights.w!=0.) d+=texture(pose3,uvw).xyz*fieldWeights.w;
  return d;
}
vec3 axisDifference(vec3 at,vec3 h) {
  return (warpAt(at+h)-warpAt(at-h))/(2.0*length(h));
}
`;
const apply = `
vec3 fitPoint=(modelMatrix*vec4(transformed,1.)).xyz;
transformed+=inverse(mat3(modelMatrix))*warpAt(fitPoint);
#ifndef FLAT_SHADED
  vec3 dx=vec3(1.,0.,0.)+axisDifference(fitPoint,vec3(fieldH.x,0.,0.));
  vec3 dy=vec3(0.,1.,0.)+axisDifference(fitPoint,vec3(0.,fieldH.y,0.));
  vec3 dz=vec3(0.,0.,1.)+axisDifference(fitPoint,vec3(0.,0.,fieldH.z));
  mat3 cofactor=mat3(cross(dy,dz),cross(dz,dx),cross(dx,dy));
  vec3 nw=transpose(mat3(viewMatrix))*transformedNormal;
  vec3 corrected=mat3(viewMatrix)*cofactor*nw;
  if (dot(corrected,corrected)>1e-9) {
    transformedNormal=normalize(corrected);
    vNormal=transformedNormal;
  }
#endif
`;

type Four<A> = [A, A, A, A];

export function installCage(
    renderer: T.WebGLRenderer,
    scene: T.Object3D,
    data: CageData,
) {
    if (renderer.capabilities.maxVertexTextures < 8) return;
    const { grid, fields } = data;
    const [nx, ny, nz] = grid.shape;
    const size = nx * ny * nz;
    const step = grid.shape.map(
        (n, i) => (grid.max[i]! - grid.min[i]!) / (n - 1),
    );
    const scale = step.map((h, i) => 1 / (h * grid.shape[i]!));
    const origin = grid.min.map((m, i) => 0.5 / grid.shape[i]! - m * scale[i]!);
    const full = renderer.extensions.has("OES_texture_float_linear");
    const convert = full ? (n: number) => n : T.DataUtils.toHalfFloat;
    const weights = new T.Vector4(0, 1, 0, 0);

    // Only four of the fifty grids can affect a frame. Reuse these textures
    // as the window advances, retaining neighbouring grids across key times.
    function texture() {
        const array = full
            ? new Float32Array(size * 4)
            : new Uint16Array(size * 4);
        const map = new T.Data3DTexture(array, nx, ny, nz);
        map.type = full ? T.FloatType : T.HalfFloatType;
        map.format = T.RGBAFormat;
        map.minFilter = map.magFilter = T.LinearFilter;
        map.unpackAlignment = 1;
        map.generateMipmaps = false;
        return { array, map, source: undefined as Field | undefined };
    }
    const pool = Array.from({ length: 4 }, texture);
    const units = pool.map((x) => ({ value: x.map }));
    const bindings = {
        fieldWeights: { value: weights },
        fieldOrigin: { value: new T.Vector3(...origin) },
        fieldScale: { value: new T.Vector3(...scale) },
        fieldH: { value: new T.Vector3(...step).multiplyScalar(0.42) },
        pose0: units[0],
        pose1: units[1],
        pose2: units[2],
        pose3: units[3],
    };
    const materials = new Set<T.Material>();
    const restore: Array<() => void> = [];
    scene.traverse((o) => {
        if (o instanceof T.Mesh) {
            // Bind-pose bounds miss moving face parts during close-up bows.
            // The shader also moves vertices after CPU visibility testing.
            const culled = o.frustumCulled;
            o.frustumCulled = false;
            restore.push(() => {
                o.frustumCulled = culled;
            });
            for (const m of Array.isArray(o.material)
                ? o.material
                : [o.material])
                materials.add(m);
        }
    });
    for (const m of materials) {
        const compile = m.onBeforeCompile,
            key = m.customProgramCacheKey;
        const cacheKey = key.call(m);
        m.onBeforeCompile = function (shader, context) {
            compile.call(this, shader, context);
            const stage = "#include <project_vertex>";
            if (!shader.vertexShader.includes(stage)) return;
            Object.assign(shader.uniforms, bindings);
            const warp =
                m instanceof T.MeshBasicMaterial
                    ? apply.slice(0, apply.indexOf("#ifndef"))
                    : apply;
            shader.vertexShader =
                header +
                shader.vertexShader.replace(stage, warp + "\n" + stage);
        };
        m.customProgramCacheKey = () => cacheKey + " / shared-world-cage-v1";
        m.needsUpdate = true;
        restore.push(() => {
            m.onBeforeCompile = compile;
            m.customProgramCacheKey = key;
            m.needsUpdate = true;
        });
    }

    let current: Four<Field>, amount: Four<number>;
    function bind(selection: Four<Field>, w: Four<number>) {
        current = selection;
        amount = w;
        for (let k = 0; k < 4; k++) {
            const field = selection[k]!;
            let slot = pool.find((s) => s.source === field);
            if (!slot) {
                slot = pool.find(
                    (s) => !s.source || !selection.includes(s.source),
                )!;
                const { array, map } = slot;
                const { data, factor } = field;
                for (let i = 0, j = 0; i < data.length; i += 3, j += 4) {
                    array[j] = convert(data[i]! * factor);
                    array[j + 1] = convert(data[i + 1]! * factor);
                    array[j + 2] = convert(data[i + 2]! * factor);
                }
                map.needsUpdate = true;
                slot.source = field;
            }
            units[k]!.value = slot.map;
        }
        weights.fromArray(w);
    }
    const at = (i: number, k = 0) => fields[(i * steps + k) % fields.length]!;
    function mix(a: Field, b: Field, t: number) {
        const s = T.MathUtils.smoothstep(t, 0, 1);
        bind([a, a, b, a], [0, 1 - s, s, 0]);
    }
    // Mirror the first/last tangents for zero velocity on each drawn key.
    // A shortcut between non-neighbours has no authored in-between grids.
    function sample(from: number, to: number, t: number) {
        if (from === to || t <= 0 || t >= 1) {
            const f = at(t >= 1 ? to : from);
            bind([f, f, f, f], [0, 1, 0, 0]);
            return;
        }
        if (from === (to + 1) % keys) {
            from = to;
            t = 1 - t;
        } else if (to !== (from + 1) % keys) return mix(at(from), at(to), t);
        const v = steps * t,
            k = Math.min(steps - 1, Math.floor(v)),
            u = v - k,
            u2 = u * u,
            u3 = u2 * u;
        const a = at(from, k),
            b = at(from, k + 1);
        bind(
            [
                k ? at(from, k - 1) : b,
                a,
                b,
                k === steps - 1 ? a : at(from, k + 2),
            ],
            [
                (-u + 2 * u2 - u3) / 2,
                1 - 2.5 * u2 + 1.5 * u3,
                (u + 4 * u2 - 3 * u3) / 2,
                (u3 - u2) / 2,
            ],
        );
    }
    let captured: Field = at(0),
        held = -1;
    function capture() {
        const key = amount.indexOf(1);
        if (key >= 0 && amount.every((a, i) => i === key || a === 0)) {
            captured = current[key]!;
            const pos = fields.indexOf(captured);
            held = pos >= 0 && pos % steps === 0 ? pos / steps : -1;
            return;
        }
        held = -1;
        const data = new Float32Array(size * 3);
        for (let p = 0; p < 4; p++) {
            if (!amount[p]) continue;
            const source = current[p]!,
                w = amount[p]! * source.factor;
            for (let i = 0; i < data.length; i++)
                data[i] = data[i]! + source.data[i]! * w;
        }
        captured = { data, factor: 1 };
    }
    function reach(i: number, t: number) {
        if (held >= 0) sample(held, i, t);
        else mix(captured, at(i), t);
    }
    function dispose() {
        restore.forEach((fn) => fn());
        pool.forEach((slot) => slot.map.dispose());
    }
    return { sample, capture, reach, dispose };
}
