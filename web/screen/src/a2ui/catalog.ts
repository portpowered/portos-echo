// Our catalog, `urn:portos:echo:a2ui:catalog:v1` (design 2026-12-02-a2ui-screen.md,
// section 4.2): `Gallery`, `WebVideo`, `Map` and `CameraStream`, drawn by our
// Lit elements. The
// schemas mirror the contract's `a2ui::echo` types; web_core checks every
// component against them, so a stray key or an unknown component is refused
// with the component named.
import { Catalog, type ComponentApi } from "@a2ui/web_core";
import { EchoCameraStream } from "./camera/stream";
import { EchoGallery } from "./gallery";
import { EchoMap } from "./map";
import { EchoTimer } from "./wakes/timer";
import { EchoWebVideo } from "./webvideo";

export const ECHO_CATALOG = "urn:portos:echo:a2ui:catalog:v1";

const string = { type: "string" };
const latLng = {
    type: "object",
    properties: { lat: { type: "number" }, lng: { type: "number" } },
    required: ["lat", "lng"],
    additionalProperties: false,
};

function component(name: string, properties: object, required: string[]) {
    return {
        type: "object",
        properties: { component: { const: name }, ...properties },
        required: ["component", ...required],
        unevaluatedProperties: false,
    };
}

const DOCUMENT = {
    catalogId: ECHO_CATALOG,
    components: {
        Gallery: component(
            "Gallery",
            {
                images: {
                    type: "array",
                    minItems: 1,
                    maxItems: 24,
                    items: {
                        type: "object",
                        properties: {
                            url: string,
                            caption: string,
                            source: string,
                        },
                        required: ["url"],
                        additionalProperties: false,
                    },
                },
                index: { $ref: "common_types.json#/$defs/DynamicNumber" },
                fit: { type: "string", enum: ["contain", "cover"] },
            },
            ["images"],
        ),
        WebVideo: component(
            "WebVideo",
            {
                provider: { type: "string", enum: ["youtube"] },
                videoId: string,
                start: { type: "number" },
                autoplay: { type: "boolean" },
            },
            ["provider", "videoId"],
        ),
        Map: component(
            "Map",
            {
                center: latLng,
                zoom: { type: "number" },
                markers: {
                    type: "array",
                    items: {
                        type: "object",
                        properties: { position: latLng, label: string },
                        required: ["position"],
                        additionalProperties: false,
                    },
                },
                route: {
                    type: "object",
                    properties: {
                        polyline: string,
                        mode: {
                            type: "string",
                            enum: ["drive", "walk", "bicycle", "transit"],
                        },
                    },
                    required: ["polyline", "mode"],
                    additionalProperties: false,
                },
                summary: {
                    type: "object",
                    properties: {
                        duration: string,
                        distance: string,
                        arriveBy: string,
                        leaveBy: string,
                    },
                    required: ["duration", "distance", "arriveBy"],
                    additionalProperties: false,
                },
            },
            [],
        ),
        // `endpoint` is a Port OS endpoint reference; the bridge checks it.
        CameraStream: component(
            "CameraStream",
            {
                endpoint: string,
                label: { $ref: "common_types.json#/$defs/DynamicString" },
            },
            ["endpoint"],
        ),
        Timer: component(
            "Timer",
            {
                label: { $ref: "common_types.json#/$defs/DynamicString" },
                endsAtMs: { $ref: "common_types.json#/$defs/DynamicNumber" },
                action: { $ref: "common_types.json#/$defs/Action" },
            },
            ["label", "endsAtMs"],
        ),
    },
    functions: {},
};

/** A component of ours with the Lit element that draws it. */
type Drawn = ComponentApi & {
    readonly tagName: string;
    readonly element: CustomElementConstructor;
};

const ELEMENTS: Record<string, { tagName: string } & CustomElementConstructor> =
    {
        Gallery: EchoGallery,
        WebVideo: EchoWebVideo,
        Map: EchoMap,
        CameraStream: EchoCameraStream,
        Timer: EchoTimer,
    };

/** Our catalog with its elements, for the page's message processor. */
export function echoCatalog(): Catalog<Drawn> {
    const parsed = Catalog.fromJson(DOCUMENT, "1.0");
    const entries = [...parsed.components.values()].flatMap((entry) => {
        const element = ELEMENTS[entry.name];
        return element ? [{ ...entry, tagName: element.tagName, element }] : [];
    });
    return new Catalog<Drawn>(ECHO_CATALOG, "1.0", entries, []);
}
