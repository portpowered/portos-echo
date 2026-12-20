// The live VRM character (ADR 0054): loads the pack's model into a canvas on
// the stage and animates it in layers on a simulation clock: body, state
// pose, face, mouth, hand IK, the bounce, and the agent's emotes over all of
// them.
import * as THREE from "three";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import { VRMLoaderPlugin, VRMUtils, type VRM } from "@pixiv/three-vrm";
import type { VrmCharacter, VrmOptions } from "./api";
import { createPlayer, portraitTiming, readProfile } from "./portrait/player";
import { readCage, keys as cageKeys } from "./portrait/cage-data";
import { framePortrait, portrait } from "./portrait/lighting";
import { createMoodBlend } from "./portrait/presence";
import type { Mood } from "./portrait/moods";
import { Body, HairDroop, mirror } from "./body";
import { Face, MouthLayer, adoptVroidMorphs } from "./face";
import { makeHandIK } from "./ik";
import { StateMachine } from "./machine";
import { Bounce } from "./motion/bounce";
import { Idler } from "./motion/idle";
import { Settle, poseOf, timer } from "./pose";
import {
    fetchOptions,
    frameBust,
    nodShape,
    placeFigure,
    type Figure,
} from "./util";
import {
    BLEND_OUT_MS,
    compile,
    lead,
    readEmote,
    sample,
    setsBlink,
    type Tracks,
} from "./emote";
import { applyBones, applyExpressions, boneLookup, mixLook } from "./apply";
import { deviceBudget } from "./budget/budget";
import { capTextures, releaseImages, sceneTextures } from "./budget/textures";

// rAF ticks arrive on the display's beat; a frame a little early still counts.
const SLACK_MS = 4;

interface Layers {
    vrm: VRM;
    body: Body;
    face: Face;
    hair: HairDroop;
}

interface Show {
    name: string;
    tracks?: Tracks;
    start: number;
    end?: number;
    request: AbortController;
    // Page time it was asked for; until its first frame with the definition.
    asked: number;
    drawn?: boolean;
}

export function mount(options: VrmOptions): VrmCharacter {
    const { stage } = options;
    const canvas = document.createElement("canvas");
    canvas.className = "pack-vrm";
    canvas.hidden = true;
    canvas.dataset.frames = "0";
    // Frame caps, texture size and passes (ADR 0054): lean on a 1 GB Echo.
    const budget = deviceBudget();
    canvas.dataset.budget = budget.lean ? "lean" : "full";
    stage.append(canvas);
    const mouth = new MouthLayer();
    let layers: Layers | undefined;
    let renderer: THREE.WebGLRenderer | undefined;
    let player: ReturnType<typeof createPlayer>;
    let lighting: ReturnType<typeof portrait> | undefined;
    let gesture: Show | undefined;
    let returning = true;
    let changeTime = -Infinity;
    let restAt = 0;
    let mood: Mood | undefined;
    const blend = createMoodBlend();

    function draw(): void {
        if (lighting) lighting.render();
        else renderer?.render(scene, camera);
    }
    let disposed = false,
        failed = false;
    let raf = 0;
    let last = -1;
    let simT = 0;
    let frames = 0;
    let show: Show | undefined;
    // Ease the old show out after the new one's lead (portraits capture).
    let fading: Show | undefined;
    // Let the held show blend out, starting `after` ms from now.
    const release = (after = 0) => {
        if (fading && fading.end === undefined)
            fading.end = simT - fading.start + after + BLEND_OUT_MS;
    };
    const loading = new AbortController();
    const sm = new StateMachine(options.seed ?? 1, {
        nod: (t, amp, dur, delay = 0) =>
            layers?.body.pulse(t, dur, { nod: amp }, delay, nodShape),
        turn: (t, amp, dur) =>
            layers?.body.pulse(t, dur, { turn: amp, tilt: amp * 0.3 }),
        pulse: (t, dur, amps, delay = 0) =>
            layers?.body.pulse(t, dur, amps, delay),
        brow: (t, amps, dur, delay = 0) =>
            layers?.face.pulse(t, dur, amps, delay),
        blink: (t, slow) => layers?.face.blink(t, slow),
    });
    const settle = new Settle((pose) => sm.setState(pose), timer);
    const bounce = new Bounce(options.seed ?? 1);
    const idler = new Idler(options.seed ?? 1);
    const scene = new THREE.Scene();
    const camera = new THREE.PerspectiveCamera(22, 1, 0.05, 20);
    const light = new THREE.DirectionalLight(0xffffff, Math.PI * 0.95);
    light.position.set(0.6, 1, 1.2).normalize();
    scene.add(light, new THREE.AmbientLight(0xffffff, 0.25));
    let figure: Figure | undefined;
    const origin = new THREE.Vector3();

    function fail(reason: string): void {
        if (failed || disposed) return;
        failed = true;
        cancelAnimationFrame(raf);
        canvas.hidden = true;
        options.failed(reason);
    }

    function resize(): void {
        const width = Math.max(1, stage.clientWidth);
        const height = Math.max(1, stage.clientHeight);
        renderer?.setPixelRatio(window.devicePixelRatio || 1);
        renderer?.setSize(width, height, false);
        camera.aspect = width / height;
        if (player) {
            framePortrait(camera, player.frame);
        } else if (figure) {
            const at = frameBust(figure, camera.aspect, camera.fov);
            camera.position.set(at.x, at.y, at.z);
            camera.lookAt(at.x, at.y, figure.z);
        }
        camera.updateProjectionMatrix();
        if (layers && renderer && !failed && !disposed) draw();
    }
    const watch = new ResizeObserver(resize);
    watch.observe(stage);

    function cap(): number {
        const { fps } = budget;
        if (sm.state === "sleeping") return fps.sleeping;
        return sm.state === "speaking" || show?.tracks || fading
            ? fps.active
            : fps.idle;
    }

    function tick(dt: number, now: number): void {
        simT += dt * 1000;
        if (!layers) return;
        const { vrm, body, face, hair } = layers;
        const P = sm.update(simT, dt, mouth.rawOpen);
        mouth.update(dt, face.smile, now);
        if (player) {
            vrm.humanoid.resetNormalizedPose();
            // Hold the outgoing grids briefly while the next cue loads.
            const pending =
                player.cage && show && simT - show.start < BLEND_OUT_MS;
            const cue = show?.tracks ? show : pending ? gesture : undefined;
            const index = player.find(cue?.name);
            const track = cue?.tracks;
            const elapsed = simT - (cue?.start ?? 0);
            const extra =
                track && index < 0
                    ? sample(track, elapsed, {
                          speaking:
                              sm.state === "speaking" ||
                              mouth.shape !== undefined,
                      })
                    : undefined;
            face.update(
                simT,
                dt,
                P,
                sm.expr,
                sm.hlExpr,
                mouth,
                !!extra && setsBlink(extra),
            );
            if (extra && face.em)
                applyExpressions(face.em, extra, (n) => face.name(n));
            const blink = face.em?.getValue(face.name("blink")) ?? 0;
            const [key, amount] = Object.entries(mouth.w).sort(
                (a, b) => b[1] - a[1],
            )[0]!;
            const opts = {
                moods: blend(mood, simT / 1000),
                energy: mouth.energy,
                naturalBlink: blink,
                speech:
                    mouth.shape === "closed"
                        ? { key: "closed", amount: mouth.talk }
                        : amount > 0.001
                          ? { key, amount }
                          : null,
            };
            const timing = portraitTiming(
                player.poses[index],
                elapsed,
                track?.emote,
            );
            const back = index < 0 || index === player.rest || timing.returning;
            // Expiry of Rest preserves idle motion.
            if (returning !== back || (!back && gesture !== cue)) {
                player.capture();
                changeTime = simT;
                returning = back;
            }
            gesture = cue;
            const target = back ? player.rest : index;
            const t = (simT - changeTime) / timing.travel;
            if (!back || t < 1 || extra || sm.state === "sleeping")
                restAt = simT;
            if (t >= 1)
                player.sample(target, target, 1, simT / 1000, {
                    ...opts,
                    ...(player.cage &&
                        simT > restAt && { idle: (simT - restAt) / 1000 }),
                    sweep: back ? 0 : timing.sweep,
                });
            else player.reach(target, t, simT / 1000, opts);
            if (extra) {
                applyBones(boneLookup(vrm), extra, mirror(vrm));
                if (face.em)
                    applyExpressions(face.em, extra, (n) => face.name(n));
                vrm.humanoid.update();
                face.em?.update();
            }
            return;
        }
        const motion = bounce.update(simT, dt, {
            state: sm.state,
            open: mouth.rawOpen,
            energy: mouth.energy,
            breath: body.breath,
            depth: P.breathDepth,
        });
        body.update(simT, dt, P, mouth.energy, motion);
        if (figure) placeFigure(vrm.scene, origin, figure, motion);
        if (Math.abs(camera.zoom - P.zoom) > 1e-5) {
            camera.zoom = P.zoom;
            camera.updateProjectionMatrix();
        }
        const speaking = sm.state === "speaking" || mouth.shape !== undefined;
        const play = (from: Show | undefined) => {
            if (!from?.tracks) return undefined;
            const elapsed = simT - from.start;
            if (from.end !== undefined && elapsed >= from.end) return undefined;
            return sample(from.tracks, elapsed, {
                ...(from.end === undefined ? {} : { end: from.end }),
                speaking,
            });
        };
        const out = play(fading);
        if (!out) fading = undefined;
        // Idle variations play only when she is free: no emote, mouth still.
        const idle = idler.update(simT, {
            state: sm.state,
            busy: !!show || !!fading || mouth.shape !== undefined,
        });
        const shown = [idle, out, play(show)].filter(
            (one) => one !== undefined,
        );
        const held = shown.some(setsBlink);
        face.update(simT, dt, P, sm.expr, sm.hlExpr, mouth, held);
        let gaze = face.gaze(P);
        for (const one of shown) {
            applyBones(boneLookup(vrm), one, mirror(vrm));
            if (face.em) applyExpressions(face.em, one, (n) => face.name(n));
            gaze = mixLook(one, gaze);
        }
        face.blinkOver(held);
        face.talkOver(mouth.talk);
        vrm.humanoid.update();
        face.aim(camera, gaze);
        hair.apply(P.droop);
        // Spring bones step at most 0.1 s, however slow the frame cap.
        const steps = Math.max(1, Math.ceil(dt / 0.1 - 1e-9));
        for (let i = 0; i < steps; i++) vrm.update(dt / steps);
    }

    function frame(now: number): void {
        raf = requestAnimationFrame(frame);
        if (!renderer || !layers) return;
        // Settings covers the stage: nothing is drawn, nothing moves.
        if (!stage.clientWidth) {
            last = -1;
            return;
        }
        if (last >= 0 && now - last < 1000 / cap() - SLACK_MS) return;
        // A stall does not jump the clock: at most two frames' worth.
        const most = Math.max(0.1, 2 / cap());
        const dt = last >= 0 ? Math.min((now - last) / 1000, most) : 0;
        last = now;
        try {
            tick(dt, now);
            draw();
        } catch {
            return fail("render");
        }
        canvas.dataset.frames = `${++frames}`;
        if (frames === 1) {
            canvas.hidden = false;
            options.ready();
        }
        if (show?.tracks && !show.drawn) {
            show.drawn = true;
            options.drawn?.(show.name, now - show.asked);
        }
    }

    async function load(): Promise<void> {
        try {
            renderer = new THREE.WebGLRenderer({
                canvas,
                alpha: true,
                antialias: false,
                powerPreference: "default",
            });
        } catch {
            return fail("webgl");
        }
        renderer.setClearColor(0x000000, 0);
        canvas.addEventListener("webglcontextlost", () => fail("context"));
        resize();
        let vrm: VRM | undefined;
        try {
            const response = await fetch(options.model, {
                ...fetchOptions,
                signal: loading.signal,
            });
            if (response.status !== 200) throw new Error("model");
            const bytes = await response.arrayBuffer();
            if (disposed) return;
            const loader = new GLTFLoader();
            loader.register((parser) => new VRMLoaderPlugin(parser));
            const gltf = await loader.parseAsync(bytes, "");
            vrm = gltf.userData.vrm as VRM | undefined;
            if (!vrm) throw new Error("not a VRM");
        } catch {
            return fail("model");
        }
        if (disposed) return VRMUtils.deepDispose(vrm.scene);
        const meta = vrm.scene.userData;
        const profile = readProfile(meta.portosMotion);
        const fields =
            profile?.poses.length === cageKeys && meta.portosCage
                ? await readCage(meta.portosCage, loading.signal)
                : undefined;
        if (disposed) return VRMUtils.deepDispose(vrm.scene);
        if (fields) delete meta.portosCage;
        player = createPlayer(
            vrm,
            profile,
            fields ? { renderer, data: fields } : undefined,
        );
        if (player?.cage) canvas.dataset.cage = String(fields!.fields.length);
        if (player) {
            fading = undefined;
            scene.userData.portosSoftLight = true;
            lighting = portrait(renderer, scene, camera, light, budget.samples);
        } else {
            VRMUtils.removeUnnecessaryVertices(vrm.scene);
            VRMUtils.combineSkeletons(vrm.scene);
            adoptVroidMorphs(vrm);
            VRMUtils.combineMorphs(vrm);
            VRMUtils.rotateVRM0(vrm);
        }
        vrm.scene.traverse((o) => {
            o.frustumCulled = false;
        });
        // Scale the images (lean), upload them, and drop the decoded copies.
        const textures = sceneTextures(vrm.scene);
        if (budget.lean) await capTextures(textures, budget.maxTexture);
        if (disposed) return VRMUtils.deepDispose(vrm.scene);
        releaseImages(renderer, textures);
        scene.add(vrm.scene);
        origin.copy(vrm.scene.position);
        const seed = options.seed ?? 1;
        const body = new Body(vrm, seed);
        for (const [key, name] of [
            ["hand", "collar"],
            ["handMouth", "mouth"],
        ] as const) {
            const fn = makeHandIK(vrm, name);
            if (fn) body.iks.push({ key, fn });
        }
        layers = {
            vrm,
            body,
            face: new Face(vrm, seed),
            hair: new HairDroop(vrm),
        };
        // Frame the rest pose: the camera stays where this puts it.
        if (!player) {
            body.update(0, 0, sm.update(0, 0, 0), 0);
            vrm.update(0);
        }
        vrm.scene.updateMatrixWorld(true);
        const head = new THREE.Vector3();
        const hips = new THREE.Vector3();
        vrm.humanoid.getRawBoneNode("head")?.getWorldPosition(head);
        vrm.humanoid.getRawBoneNode("hips")?.getWorldPosition(hips);
        const torso = Math.max(0.3, head.y - hips.y);
        figure = { x: head.x, z: head.z, head: head.y, torso };
        resize();
        raf = requestAnimationFrame(frame);
    }
    void load();

    async function fetchEmote(current: Show): Promise<void> {
        try {
            const response = await fetch(options.emote(current.name), {
                ...fetchOptions,
                signal: current.request.signal,
            });
            if (response.status !== 200) throw new Error("emote");
            const emote = readEmote(await response.json());
            if (show !== current) return;
            if (!emote) throw new Error("emote");
            current.tracks = compile(emote);
            current.start = simT;
            release(lead(emote));
            bounce.emote(simT, current.name);
        } catch {
            // The state pose stays.
            if (show === current) {
                show = undefined;
                release();
            }
        }
    }

    return {
        state(name) {
            settle.update(poseOf(name));
        },
        emotion(name) {
            if (show && name === show.name) return;
            if (show && !show.tracks) show.request.abort();
            else if (show && !player) {
                release();
                fading = show;
            }
            show = undefined;
            bounce.emote(simT, undefined);
            if (!name || !/^[a-z][a-z0-9_]{0,31}$/.test(name)) {
                release();
                return;
            }
            const next: Show = {
                name,
                start: simT,
                request: new AbortController(),
                asked: performance.now(),
            };
            show = next;
            void fetchEmote(next);
        },
        mood(name) {
            mood = name;
        },
        mouth(shape) {
            mouth.set(shape, performance.now());
        },
        dispose() {
            if (disposed) return;
            disposed = true;
            loading.abort();
            show?.request.abort();
            settle.dispose();
            cancelAnimationFrame(raf);
            watch.disconnect();
            player?.cage?.dispose();
            if (layers) {
                scene.remove(layers.vrm.scene);
                VRMUtils.deepDispose(layers.vrm.scene);
            }
            lighting?.dispose();
            renderer?.dispose();
            renderer?.forceContextLoss();
            canvas.remove();
        },
    };
}

// vrm.js is loaded by the page only for a pack whose character is a VRM model.
window.echoVrm = { mount };
