// A loaded model's images, kept small. GLTFLoader decodes every image into
// an ImageBitmap that three.js holds after the GPU has its copy: a VRoid
// model's eight to twelve 2048-pixel atlases are 16 MiB each in the WebView
// renderer, on top of their GPU textures. A lean budget scales each image to
// its longest edge first; every budget then uploads all of them and lets the
// decoded copies go.
import * as THREE from "three";

interface Picture {
    width: number;
    height: number;
    close?: () => void;
}
export type Resize = (
    image: Picture,
    width: number,
    height: number,
) => Promise<Picture>;

// A decoded picture (ImageBitmap, image or canvas), never data texture bytes.
function decoded(image: unknown): image is Picture {
    return (
        typeof image === "object" &&
        image !== null &&
        !("data" in image) &&
        typeof (image as Picture).width === "number" &&
        (image as Picture).width > 0
    );
}

// Every texture the scene's materials draw with, including MToon's uniforms.
export function sceneTextures(scene: THREE.Object3D): Set<THREE.Texture> {
    const found = new Set<THREE.Texture>();
    const seen = new Set<THREE.Material>();
    scene.traverse((node) => {
        const own = (node as THREE.Mesh).material;
        if (!own) return;
        for (const material of Array.isArray(own) ? own : [own]) {
            if (seen.has(material)) continue;
            seen.add(material);
            const uniforms = (material as THREE.ShaderMaterial).uniforms ?? {};
            for (const value of [
                ...Object.values(material),
                ...Object.values(uniforms).map((u) => u?.value as unknown),
            ])
                if (value instanceof THREE.Texture) found.add(value);
        }
    });
    return found;
}

const sources = (textures: Iterable<THREE.Texture>) =>
    new Set([...textures].map((texture) => texture.source));

const bitmap: Resize = (image, width, height) =>
    createImageBitmap(image as ImageBitmap, {
        resizeWidth: width,
        resizeHeight: height,
        resizeQuality: "high",
        premultiplyAlpha: "none",
        colorSpaceConversion: "none",
    });

// Scale each image whose longest edge passes `max` down to it, keeping its
// aspect. Shared images are scaled once. Returns how many were scaled.
export async function capTextures(
    textures: Iterable<THREE.Texture>,
    max: number,
    resize: Resize = bitmap,
): Promise<number> {
    let scaled = 0;
    for (const source of sources(textures)) {
        const image: unknown = source.data;
        if (!decoded(image)) continue;
        const scale = max / Math.max(image.width, image.height);
        if (scale >= 1) continue;
        const width = Math.max(1, Math.round(image.width * scale));
        const height = Math.max(1, Math.round(image.height * scale));
        source.data = await resize(image, width, height);
        image.close?.();
        source.needsUpdate = true;
        scaled++;
    }
    return scaled;
}

// Upload every texture now, then drop the decoded copies: the GPU keeps its
// own, and nothing uploads these again (a lost context fails the character).
// Returns the bytes let go.
export function releaseImages(
    renderer: { initTexture(texture: THREE.Texture): void },
    textures: Iterable<THREE.Texture>,
): number {
    const all = [...textures];
    for (const texture of all) renderer.initTexture(texture);
    let freed = 0;
    for (const source of sources(all)) {
        const image: unknown = source.data;
        if (!decoded(image)) continue;
        freed += image.width * image.height * 4;
        image.close?.();
        source.data = { width: image.width, height: image.height };
    }
    return freed;
}
