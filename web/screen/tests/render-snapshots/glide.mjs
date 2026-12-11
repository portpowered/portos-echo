// Idle to speaking from several points of the idle loop, rendered at fixed
// times rather than recorded while it plays: the idle loop is held on a frame,
// the speaking clip and its glide are stopped where they are revealed, and the
// eye centroid shown (frame centroid plus the glide's translate) is taken
// before the switch, then every display frame (1/60 s) of the glide with the
// speaking clip seeked to that time, then at rest. The run reports the largest
// step between two of them in CSS px. Sampling real playback on animation
// frames measured how busy the runner was: a starved decoder or dropped frames
// turned the glide into a jump (2026-12-11).
import { freeze, frozen } from "./harness.mjs";

const STARTS = [1.9, 5.4, 7.7, 10.5, 12.3];

function sample(video) {
    return video.evaluate(async (video) => {
        window.freezer.disconnect();
        const leaving = video.parentElement.querySelector(
            "video[data-leaving]",
        );
        const glide = [video, leaving].flatMap((node) => node.getAnimations());
        const canvas = new OffscreenCanvas(240, 150);
        const context = canvas.getContext("2d", { willReadFrequently: true });
        const point = (shown) => {
            const box = shown.getBoundingClientRect();
            const scale = box.width / canvas.width;
            context.clearRect(0, 0, canvas.width, canvas.height);
            context.drawImage(shown, 0, 0, canvas.width, canvas.height);
            const { data } = context.getImageData(
                0,
                0,
                canvas.width,
                canvas.height,
            );
            let sx = 0;
            let sy = 0;
            let n = 0;
            for (let i = 0; i < data.length; i += 4)
                if (
                    data[i + 3] >= 128 &&
                    Math.max(data[i], data[i + 1], data[i + 2]) >= 128
                ) {
                    const p = i / 4;
                    sx += p % canvas.width;
                    sy += Math.floor(p / canvas.width);
                    n++;
                }
            const shift = new DOMMatrix(getComputedStyle(shown).transform);
            return [
                (sx / n) * scale + shift.e,
                (sy / n) * scale + shift.f,
                new URL(shown.dataset.clip).pathname.split("/").at(-1),
            ];
        };
        // Show frame `n` of the 30 fps clip, seeked to its middle: a time on
        // a frame's edge could show either frame.
        const seek = (n) =>
            new Promise((resolve) => {
                video.addEventListener("seeked", resolve, { once: true });
                video.currentTime = (n + 0.5) / 30;
            });
        // The idle frame as the switch found it, the glide not yet begun.
        const points = [point(leaving)];
        const end = Math.max(
            ...glide.map((a) => a.effect.getComputedTiming().endTime),
        );
        // Every display frame of the glide; two of them show each clip frame.
        for (let frame = 0; (frame * 1000) / 60 < end; frame++) {
            for (const animation of glide)
                animation.currentTime = (frame * 1000) / 60;
            await seek(frame >> 1);
            points.push(point(video));
        }
        for (const animation of glide) animation.finish();
        await seek(Math.floor((end * 30) / 1000));
        points.push(point(video));
        return { points, glides: glide.length };
    });
}

export async function glideRuns(page, emit, hold) {
    const runs = [];
    for (const start of STARTS) {
        await emit(page, { state: "ready", message: "" });
        await hold(page, "idle.webm", Math.round(start * 30));
        await freeze(page, "speaking.webm");
        await emit(page, { state: "speaking" });
        const video = await frozen(page, "speaking.webm");
        const { points, glides } = await sample(video);
        await video.dispose();
        let jump = 0;
        for (let i = 1; i < points.length; i++)
            jump = Math.max(
                jump,
                Math.hypot(
                    points[i][0] - points[i - 1][0],
                    points[i][1] - points[i - 1][1],
                ),
            );
        runs.push({
            start,
            jump: Math.round(jump * 10) / 10,
            frames: points.length,
            glides,
            ended: points.at(-1)[2],
        });
    }
    return runs;
}
