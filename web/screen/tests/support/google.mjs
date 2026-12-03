// Stand-ins for Google's two page-side services, for the catalog tests: a
// fake Maps JavaScript API that draws a synthetic map (a gradient, the route
// as an SVG line, round markers) and records what it drew, and a fake
// youtube-nocookie embed page that speaks the IFrame API's postMessage
// protocol. Both are served through Playwright routes; nothing leaves the
// test machine.
export const MAPS = "https://maps.googleapis.com";
export const EMBED = "https://www.youtube-nocookie.com";

/** The fake `google.maps`; records into `window.e2eMaps`. */
export const MAPS_SCRIPT = `(() => {
    const script = document.currentScript;
    const query = new URL(script.src).searchParams;
    const record = (window.e2eMaps = {
        loads: (window.e2eMaps?.loads ?? 0) + 1,
        keyed: query.get("key") !== null,
        maps: 0,
        polylines: 0,
        markers: 0,
    });
    const svg = "http://www.w3.org/2000/svg";
    class LatLngBounds {
        constructor() { this.points = []; }
        extend(point) { this.points.push(point); }
    }
    class Map {
        constructor(node, options) {
            record.maps++;
            this.node = node;
            this.center = options.center;
            this.zoom = options.zoom;
            this.points = [];
            node.style.background =
                "linear-gradient(135deg, #cfe3c4 0%, #e8efe0 40%, #bcd6ef 100%)";
            this.layer = document.createElementNS(svg, "svg");
            this.layer.setAttribute("viewBox", "0 0 100 100");
            this.layer.setAttribute("preserveAspectRatio", "none");
            this.layer.style.cssText =
                "position:absolute;inset:0;width:100%;height:100%";
            node.append(this.layer);
        }
        setCenter(center) { this.center = center; }
        setZoom(zoom) { this.zoom = zoom; }
        fitBounds(bounds) { this.points = bounds.points.slice(); this.draw(); }
        place(point) {
            const all = this.points.length ? this.points : [point];
            const lats = all.map((p) => p.lat);
            const lngs = all.map((p) => p.lng);
            const span = (values, value) => {
                const low = Math.min(...values);
                const high = Math.max(...values);
                return high === low ? 50 : 10 + (80 * (value - low)) / (high - low);
            };
            return [span(lngs, point.lng), 100 - span(lats, point.lat)];
        }
        draw() {
            for (const overlay of this.overlays ?? []) overlay.paint?.();
        }
        add(overlay) {
            (this.overlays ??= []).push(overlay);
            overlay.paint();
        }
    }
    class Polyline {
        constructor(options) {
            record.polylines++;
            this.options = options;
            options.map.add(this);
        }
        paint() {
            const map = this.options.map;
            this.node?.remove();
            this.node = document.createElementNS(svg, "polyline");
            this.node.setAttribute(
                "points",
                this.options.path.map((p) => map.place(p).join(",")).join(" "),
            );
            this.node.setAttribute("fill", "none");
            this.node.setAttribute("stroke", this.options.strokeColor);
            this.node.setAttribute("stroke-width", "1.2");
            map.layer.append(this.node);
        }
        setMap(map) { if (!map) { record.polylines--; this.node?.remove(); } }
    }
    class Marker {
        constructor(options) {
            record.markers++;
            this.options = options;
            options.map.add(this);
        }
        paint() {
            const map = this.options.map;
            const [x, y] = map.place(this.options.position);
            this.node?.remove();
            this.node = document.createElement("div");
            this.node.className = "e2e-marker";
            this.node.style.cssText =
                "position:absolute;width:22px;height:22px;margin:-11px;" +
                "border-radius:50%;background:#d93025;border:3px solid #fff;" +
                "left:" + x + "%;top:" + y + "%";
            map.node.append(this.node);
        }
        setMap(map) { if (!map) { record.markers--; this.node?.remove(); } }
    }
    window.google = { maps: { Map, Marker, Polyline, LatLngBounds } };
    const ready = query.get("callback");
    if (ready) queueMicrotask(() => window[ready]?.());
})();`;

/**
 * The fake embed page. `playing` answers like a working embed; `error150`
 * answers onReady then the owner's refusal; `silent` never gets ready.
 * Every command it receives is posted back as `{event:"e2eCommand"}` so the
 * page under test can count them.
 */
export function embedPage(mode) {
    return `<!doctype html><html><head><meta charset="utf-8"><style>
html,body{margin:0;height:100%;background:#000}
.frame{position:absolute;inset:0;background:linear-gradient(90deg,#24324d,#7a3b5d 50%,#d98e3a)}
.bar{position:absolute;left:0;right:0;bottom:0;height:6px;background:#f00}
</style></head><body><div class="frame"></div><div class="bar"></div><script>
const mode = ${JSON.stringify(mode)};
const send = (body) => parent.postMessage(JSON.stringify(body), "*");
let listening = false;
addEventListener("message", (event) => {
    let data;
    try { data = JSON.parse(event.data); } catch { return; }
    if (data.event === "listening" && !listening) {
        listening = true;
        if (mode === "silent") return;
        send({ event: "onReady", id: data.id, channel: "widget" });
        if (mode === "error150")
            send({ event: "onError", info: 150, id: data.id, channel: "widget" });
        else send({ event: "onStateChange", info: 1, id: data.id, channel: "widget" });
    }
    if (data.event === "command") {
        send({ event: "e2eCommand", func: data.func });
        const state = { pauseVideo: 2, playVideo: 1 }[data.func];
        if (state) send({ event: "onStateChange", info: state, id: data.id, channel: "widget" });
    }
});
</script></body></html>`;
}

/** A Playwright route handler serving the fake Maps script. */
export function mapsRoute(seen = []) {
    return (route) => {
        seen.push(route.request().url());
        return route.fulfill({
            status: 200,
            contentType: "text/javascript",
            body: MAPS_SCRIPT,
        });
    };
}

/** A Playwright route handler serving the fake embed page in `mode`. */
export function embedRoute(mode, seen = []) {
    return async (route) => {
        const request = route.request();
        seen.push({ url: request.url(), headers: await request.allHeaders() });
        return route.fulfill({
            status: 200,
            contentType: "text/html",
            body: embedPage(mode),
        });
    };
}
