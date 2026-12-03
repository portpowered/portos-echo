// Shared pieces of our catalog's cases (design 6.2): the loopback fake of
// Google's Routes API behind `maps.routes_url`, the bridge.toml lines of a
// world with the fake Maps key, the four-picture Gallery and the page-side
// counters the cases read.
import { once } from "node:events";
import { createServer } from "node:http";
import { IMAGES } from "../stubs.mjs";

export const ECHO = "urn:portos:echo:a2ui:catalog:v1";
export const KEY = "fake-maps-key";
export const HOME = "52.52,13.40";
/** 1500 s, 18 km and a two-point line, as the Routes API answers. */
export const ANSWER = {
    routes: [
        {
            duration: "1500s",
            distanceMeters: 18000,
            polyline: { encodedPolyline: "_p~iF~ps|U_ulLnnqC" },
            legs: [
                {
                    startLocation: {
                        latLng: { latitude: 38.5, longitude: -120.2 },
                    },
                    endLocation: {
                        latLng: { latitude: 40.7, longitude: -120.95 },
                    },
                },
            ],
        },
    ],
};

/** The fake Routes API on 127.0.0.1; `seen` holds every request. */
export async function routes(t) {
    const seen = [];
    const server = createServer((request, response) => {
        const chunks = [];
        request.on("data", (chunk) => chunks.push(chunk));
        request.on("end", () => {
            seen.push({
                method: request.method,
                url: request.url,
                headers: request.headers,
                body: JSON.parse(Buffer.concat(chunks).toString() || "null"),
            });
            response.writeHead(200, { "Content-Type": "application/json" });
            response.end(JSON.stringify(ANSWER));
        });
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => server.close());
    return { seen, origin: "http://127.0.0.1:" + server.address().port };
}

/** bridge.toml lines that offer Map and maps_route with the fake key. */
export const mapsConfig = (origin) => [
    "[maps]",
    `google_api_key = '${KEY}'`,
    `home = '${HOME}'`,
    `routes_url = '${origin}'`,
];

export const CAPTIONS = [
    "A red panda on a branch",
    "Two red pandas",
    "A red panda eating",
    "A sleeping red panda",
];

/** Four pictures in our Gallery, its index bound to the data model. */
export function gallery(id = "pandas") {
    return {
        version: "1.0",
        createSurface: {
            surfaceId: id,
            catalogId: ECHO,
            dataModel: { index: 0 },
            components: [
                {
                    id: "root",
                    component: "Gallery",
                    index: { "@path": "/index" },
                    images: CAPTIONS.map((caption, index) => ({
                        url: `${IMAGES}/panda-${index + 1}.png?size=large`,
                        caption,
                        source: `https://www.wiki.e2e.test/panda-${index + 1}`,
                    })),
                },
            ],
        },
    };
}

/** The gallery's "n of m" once it reads `text`. */
export async function counted(page, text) {
    await page.locator(".echo-gallery-count", { hasText: text }).waitFor();
}

/**
 * Runs in every frame: the top page counts the commands the fake embed saw
 * (it posts them back as `e2eCommand`).
 */
export function countCommands() {
    if (window.top !== window) return;
    window.e2eCommands = [];
    addEventListener("message", (event) => {
        try {
            const data = JSON.parse(event.data);
            if (data.event === "e2eCommand") window.e2eCommands.push(data.func);
        } catch {
            // Not ours.
        }
    });
}
