// `Map` (our catalog): a Google map with markers, a route line and its
// summary at the top of the surface (the captions strip covers the bottom).
// The Maps JavaScript API loads straight from Google with the key the page
// reads from the paired settings endpoint; without a key there is no Map and
// the element fails, naming it.
import { A2uiLitElement } from "@a2ui/lit";
import { html, nothing, type PropertyValues } from "lit";

interface LatLng {
    lat: number;
    lng: number;
}

interface MapProps {
    center?: LatLng;
    zoom?: number;
    markers?: { position: LatLng; label?: string }[];
    route?: { polyline: string; mode: string };
    summary?: {
        duration: string;
        distance: string;
        arriveBy: string;
        leaveBy?: string;
    };
}

/** The page's event for a component that cannot draw. */
export const FAILED_EVENT = "echo-failed";
export const MAPS_SCRIPT = "https://maps.googleapis.com/maps/api/js";
const CALLBACK = "echoMapsReady";
const ROUTE_COLOUR = "#1f6feb";

/* The few Maps JavaScript API shapes the element uses. */
interface Overlay {
    setMap(map: unknown): void;
}
interface Bounds {
    extend(point: LatLng): void;
}
interface GoogleMap {
    fitBounds(bounds: Bounds, padding?: number): void;
    setCenter(point: LatLng): void;
    setZoom(zoom: number): void;
}
interface Maps {
    Map: new (node: HTMLElement, options: object) => GoogleMap;
    Marker: new (options: object) => Overlay;
    Polyline: new (options: object) => Overlay;
    LatLngBounds: new () => Bounds;
}
type MapsWindow = Window & {
    google?: { maps?: Maps };
    [CALLBACK]?: () => void;
};

let settings = "";
let key: Promise<string | undefined> | undefined;
let api: Promise<Maps> | undefined;

/** Where the page reads its Maps key: the paired settings endpoint. */
export function setSettingsUrl(url: string): void {
    if (url !== settings) key = undefined;
    settings = url;
}

function mapsKey(): Promise<string | undefined> {
    key ??= fetch(settings, { cache: "no-store" })
        .then((response) => (response.ok ? response.json() : {}))
        .then((body: { maps_key?: unknown }) =>
            typeof body.maps_key === "string" && body.maps_key
                ? body.maps_key
                : undefined,
        )
        .catch(() => undefined);
    return key;
}

function load(apiKey: string): Promise<Maps> {
    api ??= new Promise<Maps>((resolve, reject) => {
        const scope = window as MapsWindow;
        scope[CALLBACK] = () => {
            const maps = scope.google?.maps;
            if (maps) resolve(maps);
            else reject(new Error("Map: Google Maps did not load"));
        };
        const script = document.createElement("script");
        const url = new URL(MAPS_SCRIPT);
        url.searchParams.set("key", apiKey);
        url.searchParams.set("callback", CALLBACK);
        script.src = url.href;
        script.async = true;
        script.onerror = () => {
            api = undefined;
            reject(new Error("Map: Google Maps did not load"));
        };
        document.head.append(script);
    });
    return api;
}

/** An encoded polyline (Google's algorithm) as points. */
export function decode(encoded: string): LatLng[] {
    const points: LatLng[] = [];
    let at = 0;
    let lat = 0;
    let lng = 0;
    const value = () => {
        let shift = 0;
        let result = 0;
        let byte: number;
        do {
            if (at >= encoded.length) throw new Error("Map: bad polyline");
            byte = encoded.charCodeAt(at++) - 63;
            result |= (byte & 0x1f) << shift;
            shift += 5;
        } while (byte >= 0x20);
        return result & 1 ? ~(result >> 1) : result >> 1;
    };
    while (at < encoded.length) {
        lat += value();
        lng += value();
        points.push({ lat: lat / 1e5, lng: lng / 1e5 });
    }
    return points;
}

/** An RFC 3339 instant as the page's local HH:MM; anything else as it is. */
export function clock(text: string): string {
    if (!/^\d{4}-\d\d-\d\dT/.test(text)) return text;
    const at = new Date(text);
    if (Number.isNaN(at.getTime())) return text;
    return at.toLocaleTimeString("en-GB", {
        hour: "2-digit",
        minute: "2-digit",
        hourCycle: "h23",
    });
}

/** "25 min · 18 km · arrive 10:06", with "leave HH:MM" when given. */
export function summaryText(summary: MapProps["summary"]): string {
    if (!summary) return "";
    const parts = [summary.duration, summary.distance];
    if (summary.leaveBy) parts.push("leave " + clock(summary.leaveBy));
    parts.push("arrive " + clock(summary.arriveBy));
    return parts.join(" · ");
}

export class EchoMap extends A2uiLitElement {
    static tagName = "echo-map";
    private map?: GoogleMap;
    private overlays: Overlay[] = [];
    private drawn?: MapProps;

    private get props(): MapProps | undefined {
        return this.controller?.props as MapProps | undefined;
    }

    private fail(message: string): void {
        this.dispatchEvent(
            new CustomEvent(FAILED_EVENT, {
                bubbles: true,
                composed: true,
                detail: { message },
            }),
        );
    }

    protected updated(changed: PropertyValues): void {
        super.updated(changed);
        const props = this.props;
        if (!props || props === this.drawn) return;
        this.drawn = props;
        void this.draw(props).catch((error: unknown) =>
            this.fail(error instanceof Error ? error.message : "Map: draw"),
        );
    }

    private async draw(props: MapProps): Promise<void> {
        const apiKey = await mapsKey();
        if (!apiKey)
            throw new Error("Map is not offered: no Maps key is configured");
        const maps = await load(apiKey);
        const canvas = this.querySelector<HTMLElement>(".echo-map-canvas");
        if (!canvas || props !== this.drawn) return;
        this.map ??= new maps.Map(canvas, {
            center: props.center ?? { lat: 0, lng: 0 },
            zoom: props.zoom ?? 12,
            disableDefaultUI: true,
            clickableIcons: false,
            gestureHandling: "greedy",
        });
        for (const overlay of this.overlays.splice(0)) overlay.setMap(null);
        const bounds = new maps.LatLngBounds();
        let points = 0;
        const add = (point: LatLng) => {
            bounds.extend(point);
            points++;
        };
        if (props.route) {
            const path = decode(props.route.polyline);
            path.forEach(add);
            this.overlays.push(
                new maps.Polyline({
                    path,
                    map: this.map,
                    strokeColor: ROUTE_COLOUR,
                    strokeOpacity: 0.9,
                    strokeWeight: 6,
                }),
            );
        }
        for (const marker of props.markers ?? []) {
            add(marker.position);
            this.overlays.push(
                new maps.Marker({
                    position: marker.position,
                    map: this.map,
                    title: marker.label ?? "",
                    label: marker.label?.slice(0, 1),
                }),
            );
        }
        if (props.center) this.map.setCenter(props.center);
        if (props.zoom !== undefined) this.map.setZoom(props.zoom);
        else if (points > 1) this.map.fitBounds(bounds, 48);
        else if (points === 1 && !props.center) {
            const [only] = props.markers ?? [];
            if (only) this.map.setCenter(only.position);
        }
    }

    render() {
        const props = this.props;
        if (!props) return nothing;
        const summary = summaryText(props.summary);
        return html`<div class="echo-map">
            <div class="echo-map-canvas"></div>
            ${
                summary
                    ? html`<p class="echo-map-summary">${summary}</p>`
                    : nothing
            }
        </div>`;
    }
}
