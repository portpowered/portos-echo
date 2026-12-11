import { A2uiImage } from "@a2ui/web_core/catalogs/basic/v1";
import { html, nothing } from "lit";

const LOCAL_MEDIA =
    /^(?:\/camera\/latest\.jpg|\/media\/(?:photos|images)\/[A-Za-z0-9][A-Za-z0-9._-]{0,127})(?![\s\S])/;
let pairing: string | undefined;

export function setImagePairing(actions: string): void {
    const url = new URL(actions);
    const tokens = url.searchParams.getAll("token");
    pairing =
        url.origin === location.origin && tokens.length === 1
            ? tokens[0]
            : undefined;
}

function localUrl(path: string): string {
    const url = new URL(path, location.origin);
    if (pairing) url.searchParams.set("token", pairing);
    return url.href;
}

export function imageUrl(url: string): string {
    return LOCAL_MEDIA.test(url) ? localUrl(url) : url;
}

interface ImageProps {
    url?: unknown;
    variant?: string;
    fit?: string;
    description?: string;
    accessibility?: { label?: string; description?: string };
}

type ImageBase = CustomElementConstructor & {
    tagName: string;
    new (): HTMLElement & {
        readonly controller: { readonly props?: ImageProps };
        render(): unknown;
    };
};

/** Bind the exact logical path at render time, after data bindings resolve. */
export class EchoImage extends (A2uiImage.element as ImageBase) {
    override render(): unknown {
        const props = this.controller.props;
        if (
            !props ||
            typeof props.url !== "string" ||
            !LOCAL_MEDIA.test(props.url)
        )
            return super.render();
        const fit =
            props.fit === "scaleDown" ? "scale-down" : (props.fit ?? "cover");
        return html`<img
            src=${localUrl(props.url)}
            referrerpolicy="no-referrer"
            alt=${props.accessibility?.label ?? props.description ?? ""}
            aria-description=${props.accessibility?.description ?? nothing}
            style="object-fit: ${fit}"
            class="a2ui-image a2ui-image-${props.variant ?? "default"}"
        />`;
    }
}
