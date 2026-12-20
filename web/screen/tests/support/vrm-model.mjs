// A tiny VRM figure, generated: a humanoid skeleton in the T-pose with a box
// on its head and one on its hips, every expression preset (without binds),
// and nothing from a third-party model. `vrmModel()` is a VRM 1.0 binary
// glTF; `vrmModel("0.0")` the same figure as VRM 0.x, which faces -Z.
// `textures` adds a textured quad per [width, height], a solid PNG each, as a
// VRoid export carries its atlases.
import { crc32, deflateSync } from "node:zlib";

// [name, parent, offset] with her left at +X, facing +Z (VRM 1.0).
function skeleton() {
    const bones = [
        ["hips", undefined, [0, 0.9, 0]],
        ["spine", "hips", [0, 0.1, 0]],
        ["chest", "spine", [0, 0.12, 0]],
        ["upperChest", "chest", [0, 0.12, 0]],
        ["neck", "upperChest", [0, 0.12, 0]],
        ["head", "neck", [0, 0.08, 0]],
    ];
    for (const side of ["left", "right"]) {
        const s = side === "left" ? 1 : -1;
        bones.push(
            [`${side}Eye`, "head", [0.03 * s, 0.05, 0.08]],
            [`${side}Shoulder`, "upperChest", [0.03 * s, 0.08, 0]],
            [`${side}UpperArm`, `${side}Shoulder`, [0.08 * s, 0, 0]],
            [`${side}LowerArm`, `${side}UpperArm`, [0.25 * s, 0, 0]],
            [`${side}Hand`, `${side}LowerArm`, [0.22 * s, 0, 0]],
            [`${side}UpperLeg`, "hips", [0.1 * s, -0.05, 0]],
            [`${side}LowerLeg`, `${side}UpperLeg`, [0, -0.4, 0]],
            [`${side}Foot`, `${side}LowerLeg`, [0, -0.4, 0]],
        );
        // The thumb points out and forward, as on VRoid models.
        const thumb = ["Metacarpal", "Proximal", "Distal"];
        thumb.forEach((segment, i) =>
            bones.push([
                `${side}Thumb${segment}`,
                i ? `${side}Thumb${thumb[i - 1]}` : `${side}Hand`,
                i ? [0.02 * s, 0, 0.02] : [0.02 * s, 0, 0.03],
            ]),
        );
        const fingers = { Index: 0.02, Middle: 0, Ring: -0.02, Little: -0.04 };
        const segments = ["Proximal", "Intermediate", "Distal"];
        for (const [finger, z] of Object.entries(fingers))
            segments.forEach((segment, i) =>
                bones.push([
                    `${side}${finger}${segment}`,
                    i ? `${side}${finger}${segments[i - 1]}` : `${side}Hand`,
                    i ? [0.03 * s, 0, 0] : [0.08 * s, 0, z],
                ]),
            );
    }
    return bones;
}

// VRM 0.x names the thumb's joints one further along.
const THUMB_0 = {
    Metacarpal: "Proximal",
    Proximal: "Intermediate",
    Distal: "Distal",
};
function name0(name) {
    const thumb = /^(left|right)Thumb(\w+)$/.exec(name);
    return thumb ? `${thumb[1]}Thumb${THUMB_0[thumb[2]]}` : name;
}

function box(size) {
    const h = size / 2;
    const positions = [];
    for (const x of [-h, h])
        for (const y of [-h, h])
            for (const z of [-h, h]) positions.push(x, y, z);
    // prettier-ignore
    const indices = [0,1,3, 0,3,2, 4,6,7, 4,7,5, 0,4,5, 0,5,1, 2,3,7, 2,7,6, 0,2,6, 0,6,4, 1,5,7, 1,7,3];
    return { positions, indices };
}

const PRESETS_1 = [
    "happy",
    "angry",
    "sad",
    "relaxed",
    "surprised",
    "aa",
    "ih",
    "ou",
    "ee",
    "oh",
    "blink",
    "blinkLeft",
    "blinkRight",
    "neutral",
];
const PRESETS_0 = {
    joy: "Joy",
    angry: "Angry",
    sorrow: "Sorrow",
    fun: "Fun",
    a: "A",
    i: "I",
    u: "U",
    e: "E",
    o: "O",
    blink: "Blink",
    blink_l: "Blink_L",
    blink_r: "Blink_R",
    neutral: "Neutral",
};

export function vrmModel(version = "1.0", { textures = [] } = {}) {
    const v0 = version === "0.0";
    const bones = skeleton();
    const index = new Map(bones.map(([name], i) => [name, i]));
    // VRM 0.x faces -Z: her left is at -X.
    const place = ([x, y, z]) => (v0 ? [-x, y, -z] : [x, y, z]);
    const nodes = bones.map(([name, , offset]) => ({
        name: `J_${name}`,
        translation: place(offset),
        children: bones
            .map(([, parent], i) => (parent === name ? i : -1))
            .filter((i) => i >= 0),
    }));
    // Two boxes, one on the head and one on the hips, as their own nodes.
    const shapes = [
        ["head", box(0.16)],
        ["hips", box(0.24)],
    ];
    const chunks = [];
    const accessors = [];
    const bufferViews = [];
    let offset = 0;
    const add = (array, target, type, componentType, count, extra = {}) => {
        const bytes = Buffer.from(array.buffer);
        bufferViews.push({
            buffer: 0,
            byteOffset: offset,
            byteLength: bytes.length,
            target,
        });
        accessors.push({
            bufferView: bufferViews.length - 1,
            componentType,
            count,
            type,
            ...extra,
        });
        chunks.push(bytes);
        offset += bytes.length;
        return accessors.length - 1;
    };
    const meshes = shapes.map(([bone, shape], i) => {
        const h = Math.max(...shape.positions);
        const position = add(
            new Float32Array(shape.positions),
            34962,
            "VEC3",
            5126,
            8,
            { min: [-h, -h, -h], max: [h, h, h] },
        );
        const indices = add(
            new Uint16Array(shape.indices),
            34963,
            "SCALAR",
            5123,
            shape.indices.length,
        );
        nodes.push({ name: `box_${bone}`, mesh: i });
        nodes[index.get(bone)].children.push(nodes.length - 1);
        return {
            primitives: [
                { attributes: { POSITION: position }, indices, material: i },
            ],
        };
    });
    const materials = [
        [0.95, 0.8, 0.7, 1],
        [0.3, 0.5, 0.9, 1],
    ].map((baseColorFactor) => ({
        pbrMetallicRoughness: { baseColorFactor, metallicFactor: 0 },
        extensions: { KHR_materials_unlit: {} },
    }));
    const images = textures.map(([width, height], i) => {
        const bytes = png(width, height);
        const bufferView = bufferViews.push({
            buffer: 0,
            byteOffset: offset,
            byteLength: bytes.length,
        });
        chunks.push(pad(bytes, 0));
        offset += pad(bytes, 0).length;
        // A quad in front of the head, drawn with this image.
        const position = add(
            new Float32Array([
                -0.05, 0, 0.1, 0.05, 0, 0.1, -0.05, 0.1, 0.1, 0.05, 0.1, 0.1,
            ]),
            34962,
            "VEC3",
            5126,
            4,
            { min: [-0.05, 0, 0.1], max: [0.05, 0.1, 0.1] },
        );
        const uv = add(
            new Float32Array([0, 1, 1, 1, 0, 0, 1, 0]),
            34962,
            "VEC2",
            5126,
            4,
        );
        const indices = add(
            new Uint16Array([0, 1, 2, 2, 1, 3]),
            34963,
            "SCALAR",
            5123,
            6,
        );
        materials.push({
            pbrMetallicRoughness: {
                baseColorTexture: { index: i },
                metallicFactor: 0,
            },
            extensions: { KHR_materials_unlit: {} },
        });
        meshes.push({
            primitives: [
                {
                    attributes: { POSITION: position, TEXCOORD_0: uv },
                    indices,
                    material: materials.length - 1,
                },
            ],
        });
        nodes.push({ name: `atlas_${i}`, mesh: meshes.length - 1 });
        nodes[index.get("head")].children.push(nodes.length - 1);
        return { bufferView: bufferView - 1, mimeType: "image/png" };
    });
    const humanoid = v0
        ? {
              humanBones: bones.map(([name], node) => ({
                  bone: name0(name),
                  node,
                  useDefaultValues: true,
              })),
          }
        : {
              humanBones: Object.fromEntries(
                  bones.map(([name], node) => [name, { node }]),
              ),
          };
    const extensions = v0
        ? {
              VRM: {
                  specVersion: "0.0",
                  meta: {
                      title: "Generated test figure",
                      version: "1",
                      author: "portos-echo tests",
                      allowedUserName: "Everyone",
                      licenseName: "CC0",
                  },
                  humanoid,
                  blendShapeMaster: {
                      blendShapeGroups: Object.entries(PRESETS_0).map(
                          ([presetName, name]) => ({
                              name,
                              presetName,
                              binds: [],
                          }),
                      ),
                  },
                  firstPerson: {
                      firstPersonBone: index.get("head"),
                      firstPersonBoneOffset: { x: 0, y: 0.06, z: 0 },
                      lookAtTypeName: "Bone",
                      ...Object.fromEntries(
                          [
                              "lookAtHorizontalInner",
                              "lookAtHorizontalOuter",
                              "lookAtVerticalDown",
                              "lookAtVerticalUp",
                          ].map((map) => [
                              map,
                              {
                                  curve: [0, 0, 0, 1, 1, 1, 1, 0],
                                  xRange: 90,
                                  yRange: 10,
                              },
                          ]),
                      ),
                  },
                  secondaryAnimation: { boneGroups: [], colliderGroups: [] },
                  materialProperties: [],
              },
          }
        : {
              VRMC_vrm: {
                  specVersion: "1.0",
                  meta: {
                      name: "Generated test figure",
                      version: "1",
                      authors: ["portos-echo tests"],
                      licenseUrl: "https://vrm.dev/licenses/1.0/",
                  },
                  humanoid,
                  expressions: {
                      preset: Object.fromEntries(
                          PRESETS_1.map((name) => [name, {}]),
                      ),
                  },
                  lookAt: {
                      type: "bone",
                      offsetFromHeadBone: [0, 0.06, 0],
                  },
              },
          };
    const binary = Buffer.concat(chunks);
    const json = {
        asset: { version: "2.0", generator: "portos-echo vrm-model.mjs" },
        extensionsUsed: [Object.keys(extensions)[0], "KHR_materials_unlit"],
        scene: 0,
        scenes: [{ nodes: [0] }],
        nodes,
        meshes,
        materials,
        accessors,
        bufferViews,
        buffers: [{ byteLength: binary.length }],
        extensions,
        ...(images.length && {
            images,
            textures: images.map((_, source) => ({ source })),
        }),
    };
    return glb(json, binary);
}

// A solid grey RGBA PNG, one zlib stream of filter-0 rows.
function png(width, height) {
    const row = Buffer.alloc(1 + width * 4, 0x80);
    row[0] = 0;
    const raw = Buffer.concat(Array.from({ length: height }, () => row));
    const chunk = (type, body) => {
        const head = Buffer.alloc(8);
        head.writeUInt32BE(body.length, 0);
        head.write(type, 4, "latin1");
        const crc = Buffer.alloc(4);
        crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), body])), 0);
        return Buffer.concat([head, body, crc]);
    };
    const ihdr = Buffer.alloc(13);
    ihdr.writeUInt32BE(width, 0);
    ihdr.writeUInt32BE(height, 4);
    ihdr.set([8, 6, 0, 0, 0], 8);
    return Buffer.concat([
        Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
        chunk("IHDR", ihdr),
        chunk("IDAT", deflateSync(raw)),
        chunk("IEND", Buffer.alloc(0)),
    ]);
}

function pad(bytes, fill) {
    const extra = (4 - (bytes.length % 4)) % 4;
    return Buffer.concat([bytes, Buffer.alloc(extra, fill)]);
}

function glb(json, binary) {
    const text = pad(Buffer.from(JSON.stringify(json)), 0x20);
    const bin = pad(binary, 0);
    const header = Buffer.alloc(12);
    header.writeUInt32LE(0x46546c67, 0);
    header.writeUInt32LE(2, 4);
    header.writeUInt32LE(12 + 8 + text.length + 8 + bin.length, 8);
    const chunk = (type, body) => {
        const head = Buffer.alloc(8);
        head.writeUInt32LE(body.length, 0);
        head.writeUInt32LE(type, 4);
        return Buffer.concat([head, body]);
    };
    return Buffer.concat([
        header,
        chunk(0x4e4f534a, text),
        chunk(0x004e4942, bin),
    ]);
}
