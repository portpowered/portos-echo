// An opt-in portrait is rendered in two passes. The first keeps the VRM's
// MToon material, normal maps and rim. The second reads visible depth to
// darken the coat immediately behind a paw without adding a shadow plane.
import * as THREE from "three";

const vertexShader = `
    varying vec2 st;
    void main() {
        st = uv;
        gl_Position = vec4(position.xy, 0., 1.);
    }
`;

const fragmentShader = `
    uniform sampler2D image, depthImage;
    uniform vec2 pixel, focal;
    uniform vec4 projection;
    varying vec2 st;

    // Undo the Z and W rows of the camera projection. Distances in this
    // pass are metres, including on a perspective camera or rotated view.
    float distanceAt(vec2 uv) {
        float ndc = 2. * texture2D(depthImage, uv).r - 1.;
        return (projection.z - ndc * projection.w) /
               (projection.x - ndc * projection.y);
    }

    void main() {
        vec4 base = texture2D(image, st);
        vec3 pigment = base.rgb / max(base.a, .001);
        if (base.a > .001 && texture2D(depthImage, st).r < 1.) {
            float z = distanceAt(st);
            vec2 perMetre = focal / (projection.w - projection.y * z);
            vec2 width = max(pixel, perMetre * .0027);
            // Only ink the nearer side of an overlap. Avoid a black line
            // across a gently sloping surface or a change of material.
            float edge = 0.;
            vec2 dir = vec2(1., 0.);
            const mat2 eighth = mat2(.707107, .707107, -.707107, .707107);
            for (int i = 0; i < 8; ++i) {
                float d = distanceAt(st + width * dir) - z;
                edge += smoothstep(.013, .073, d);
                dir = eighth * dir;
            }

            // A golden-angle spiral, offset upwards toward the key light.
            // Bias each sample by its radius to exclude the receiver itself.
            float shadow = 0.;
            const mat2 turn = mat2(-.737369, .675490, -.675490, -.737369);
            for (int i = 0; i < 16; ++i) {
                float r = .0035 + float(i) * .00335;
                vec2 uv = st + r * (dir + vec2(0., .32)) * perMetre;
                float d = z - distanceAt(uv);
                shadow += smoothstep(.003 + 1.4 * r, .019 + 2.5 * r, d)
                        * (1. - smoothstep(.28, .56, d));
                dir = turn * dir;
            }
            pigment *= exp(-shadow * .119);
            pigment = mix(pigment, vec3(.006, .0045, .004),
                          smoothstep(.1, 3.8, edge) * .96);
        }
        // Convert unassociated colour before returning premultiplied pixels
        // to the transparent WebView. Untouched pixels stay transparent.
        gl_FragColor = vec4(pigment, base.a);
        #include <colorspace_fragment>
        gl_FragColor.rgb *= gl_FragColor.a;
    }
`;

function contactPass(
    renderer: THREE.WebGLRenderer,
    camera: THREE.Camera,
    samples: number,
) {
    const target = new THREE.WebGLRenderTarget(1, 1, {
        type: renderer.extensions.has("EXT_color_buffer_float")
            ? THREE.HalfFloatType
            : THREE.UnsignedByteType,
        depthTexture: new THREE.DepthTexture(1, 1, THREE.UnsignedIntType),
        samples: Math.min(samples, renderer.capabilities.maxSamples),
        minFilter: THREE.NearestFilter,
        magFilter: THREE.NearestFilter,
    });
    const pixel = new THREE.Vector2();
    const focal = new THREE.Vector2();
    const projection = new THREE.Vector4();
    const material = new THREE.ShaderMaterial({
        uniforms: {
            image: { value: target.texture },
            depthImage: { value: target.depthTexture },
            pixel: { value: pixel },
            focal: { value: focal },
            projection: { value: projection },
        },
        depthTest: false,
        depthWrite: false,
        vertexShader,
        fragmentShader,
    });
    const layer = new THREE.Scene();
    const plane = new THREE.Mesh(new THREE.PlaneGeometry(2, 2), material);
    plane.frustumCulled = false;
    layer.add(plane);
    const lens = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
    const size = new THREE.Vector2();
    let ready = false;
    return {
        bind() {
            const { x, y } = renderer.getDrawingBufferSize(size);
            const changed = target.width !== x || target.height !== y;
            if (changed) target.setSize(x, y);
            renderer.setRenderTarget(target);
            if (!ready || changed) {
                const gl = renderer.getContext();
                ready =
                    gl.checkFramebufferStatus(gl.FRAMEBUFFER) ===
                    gl.FRAMEBUFFER_COMPLETE;
                if (!ready) return false;
            }
            const m = camera.projectionMatrix.elements;
            pixel.set(1 / x, 1 / y);
            focal.set(m[0] / 2, m[5] / 2);
            projection.set(m[10], m[11], m[14], m[15]);
            return true;
        },
        draw() {
            renderer.render(layer, lens);
        },
        dispose() {
            target.dispose();
            plane.geometry.dispose();
            material.dispose();
        },
    };
}

// Baked amber in the coat atlas represents the original front-view light.
// Reduce that cast before adding the live rim. The blue channel carries
// the neutral nap, and the original rim mask keeps light off tucked seams.
const coatLight = `
    float bronze = smoothstep(.001, .023, col.r - col.b);
    vec3 charcoal = col.b * vec3(.94, 1.01, 1.015);
    col = mix(col, charcoal, .94 * bronze);
    col = mix(vec3(.035, .038, .038), col, .65);
    float sheen = 1. + 1.30 * max(0., dot(normal, viewDir));
    col += rimMix * rim * vec3(1.44, 1.40, 1.37) * sheen;
`;

function toneCoat(scene: THREE.Scene) {
    const original = new Map<THREE.ShaderMaterial, string>();
    const tips = new Map<THREE.MeshBasicMaterial, [THREE.Color, boolean]>();
    scene.traverse((mesh) => {
        if (!(mesh instanceof THREE.Mesh)) return;
        const material: unknown = mesh.material;
        if (
            material instanceof THREE.MeshBasicMaterial &&
            material.name === "Midnight / guard hairs" &&
            !tips.has(material)
        ) {
            tips.set(material, [material.color.clone(), material.vertexColors]);
            material.vertexColors = false;
            material.color.setRGB(0.036, 0.036, 0.035);
            material.needsUpdate = true;
            return;
        }
        if (
            !(material instanceof THREE.ShaderMaterial) ||
            !/^Midnight \/ (Coat|Forepaws|Socks|Tail)$/.test(material.name) ||
            original.has(material)
        )
            return;
        const source = material.fragmentShader;
        const rim = "col += rimMix * rim;";
        if (!source.includes(rim)) return;
        original.set(material, source);
        material.fragmentShader = source
            .replace(rim, coatLight)
            .replace(
                "vec3 viewDir = normalize( vViewPosition );",
                "vec3 viewDir = isOrthographic ? vec3(0.,0.,1.) : normalize(vViewPosition);",
            );
        material.needsUpdate = true;
    });
    return () => {
        for (const [material, [color, vertexColors]] of tips) {
            material.color.copy(color);
            material.vertexColors = vertexColors;
            material.needsUpdate = true;
        }
        for (const [material, source] of original) {
            material.fragmentShader = source;
            material.needsUpdate = true;
        }
    };
}

// Keep the whole authored silhouette inside both wide and tall stages.
export function framePortrait(
    camera: THREE.PerspectiveCamera,
    frame: { width: number; height: number; center: number },
) {
    const { height, width, center } = frame;
    camera.fov = 8;
    const distance =
        (Math.max(height, width / camera.aspect) * 0.5) /
        Math.tan((camera.fov * Math.PI) / 360);
    camera.far = distance + 10;
    camera.near = Math.max(0.05, distance - 6);
    camera.position.set(0, center, distance);
    camera.lookAt(0, center, 0);
}

export function portrait(
    renderer: THREE.WebGLRenderer,
    scene: THREE.Scene,
    camera: THREE.Camera,
    key: THREE.DirectionalLight,
    // A lean budget skips multisampling: 4x is 60 bytes a pixel, 0x is 12.
    samples = 4,
) {
    let restore: (() => void) | undefined;
    const original = key.clone();
    key.color.set(0xf5f9f6);
    key.intensity = 1.43;
    key.position.set(-3, 4, 5);
    // The runtime's ambient light already supplies .25 of the fill.
    const fill = new THREE.HemisphereLight(0xfdfef8, 0xe4f4ed, 1.76);
    const back = new THREE.DirectionalLight(0xffd5b0, 0.55);
    back.position.set(2, 2, -4);
    scene.add(fill, back);
    let pass: ReturnType<typeof contactPass> | undefined = contactPass(
        renderer,
        camera,
        samples,
    );
    return {
        render() {
            restore ??= toneCoat(scene);
            if (!pass) return renderer.render(scene, camera);
            const previous = renderer.getRenderTarget();
            try {
                if (pass.bind()) {
                    renderer.render(scene, camera);
                } else {
                    // Some device drivers cannot resolve a multisampled
                    // depth texture. Retain direct lighting in that case.
                    pass.dispose();
                    pass = undefined;
                }
            } finally {
                renderer.setRenderTarget(previous);
            }
            if (pass) pass.draw();
            else renderer.render(scene, camera);
        },
        dispose() {
            pass?.dispose();
            pass = undefined;
            restore?.();
            scene.remove(fill, back);
            key.color.copy(original.color);
            key.intensity = original.intensity;
            key.position.copy(original.position);
        },
    };
}
