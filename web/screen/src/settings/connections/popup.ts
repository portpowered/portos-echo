import { linkQr } from "../../connect";
import { formatExpiry } from "../../expiry";
import { OUTCOME_MS, outcomeLine } from "../accounts/signin-popup";
import { element, field } from "../forms";
import { popupCard } from "../layout/popup";
import type {
    CatalogConnectionV2,
    ConnectionAuthV2,
    ConnectionSigninV2,
} from "../model";
import { tile } from "./tile";

export type Secret =
    { key: string } | { client_id: string; client_secret: string };
export type PopupActions = {
    /** Gives up the sign-in the bridge holds open. */
    cancel(): void;
    /** Sends what was typed here; resolves to why it was refused, if it was. */
    send(secret: Secret): Promise<string | undefined>;
};

const scanFor: Record<ConnectionSigninV2["input"], string> = {
    signin: "Scan with your phone to sign in.",
    key: "Scan with your phone and paste the key there.",
    app: "Scan with your phone and paste the app's id and secret there.",
};
const PHONE =
    "The phone must be on the Echo's Wi-Fi. Its browser may warn once about the Echo's certificate.";
const QUEUED = "The code comes when the conversation ends.";
const FORM = "connection-secret";

/** The service a card is about, in the page's words. */
export type Service = { display_name: string; picture?: string };

type Button = [label: string, run: () => void];

// The one card a connection is made on, over Settings: what the service asks
// first, then the code for the phone with its countdown, and how it ended.
// The code's address carries the sign-in's state, so it is only ever drawn as
// the code. Every card's first button leaves it, and Escape does the same.
export function connectionPopup(on: PopupActions) {
    const popup = popupCard("Connect", () =>
        popup.controls.querySelector("button")?.click(),
    );
    const { details, controls } = popup;
    // The address on show, also while its key is typed here.
    let shown: string | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;

    function draw(
        kind: "text" | "code" | "entry",
        body: HTMLElement[],
        buttons: Button[],
        focus?: HTMLElement,
    ) {
        clearTimeout(timer);
        popup.card.dataset.kind = kind;
        const nodes = buttons.map(([label, run]) => {
            const button = element("button", label);
            button.type = "button";
            button.addEventListener("click", run);
            return button;
        });
        details.replaceChildren(...body);
        controls.replaceChildren(...nodes);
        const first = focus ?? nodes[0];
        if (first) popup.open(first);
    }
    function about({ display_name: name, picture }: Service) {
        popup.rename(`Connect ${name}`, tile(name, picture));
    }
    function hide() {
        clearTimeout(timer);
        shown = undefined;
        popup.close();
        details.replaceChildren();
    }
    function words(...lines: string[]) {
        const box = element("div");
        box.className = "device-code-words";
        box.append(...lines.map((line) => element("p", line)));
        return box;
    }
    function wait(text: string) {
        draw("text", [element("p", text)], [["Cancel", on.cancel]]);
    }

    /** Types the key, or the app's id and secret, on the Echo itself. */
    function entry(signin: ConnectionSigninV2) {
        const app = signin.input === "app";
        const input = (type: string, maxLength: number) => {
            const node = element("input");
            node.type = type;
            node.maxLength = maxLength;
            node.required = true;
            node.autocapitalize = "none";
            node.spellcheck = false;
            node.autocomplete = type === "password" ? "new-password" : "off";
            return node;
        };
        const id = input("text", 512);
        const secret = input("password", 4096);
        const problem = element("p");
        problem.setAttribute("role", "alert");
        const form = element("form");
        form.id = FORM;
        form.append(
            ...(app ? [field("Client id", id)] : []),
            field(app ? "Client secret" : "Key", secret),
            problem,
        );
        form.addEventListener("submit", async (event) => {
            event.preventDefault();
            const typed = secret.value.trim();
            const client = id.value.trim();
            if (!typed || (app && !client)) return;
            secret.value = "";
            problem.textContent = "";
            const refused = await on.send(
                app
                    ? { client_id: client, client_secret: typed }
                    : { key: typed },
            );
            if (!form.isConnected) return;
            if (refused === undefined) return wait("Checking…");
            problem.textContent = refused;
            secret.focus();
        });
        draw(
            "entry",
            [form],
            [["Show the code", () => code(signin)]],
            app ? id : secret,
        );
        const save = element("button", "Save");
        save.type = "submit";
        save.setAttribute("form", FORM);
        controls.append(save);
    }
    function code(signin: ConnectionSigninV2) {
        shown = signin.url;
        const qr = linkQr({ verification_uri: signin.url }, "Sign-in code");
        const box = words(
            qr
                ? scanFor[signin.input]
                : "This sign-in link is too long to show.",
            PHONE,
        );
        const left = element("p");
        left.className = "connect-countdown";
        box.append(left);
        draw("code", qr ? [qr, box] : [box], [
            ["Cancel", on.cancel],
            ...(signin.input === "signin"
                ? []
                : [["Type it here", () => entry(signin)] satisfies Button]),
        ]);
        const tick = () => {
            const { label, refreshInMs } = formatExpiry(
                signin.expires_at_unix,
                "clock",
            );
            left.textContent = label;
            // A stale code is never left to scan.
            if (label === "Expired") {
                qr?.remove();
                box.replaceChildren(
                    element("p", "This code expired. Cancel, then try again."),
                );
            }
            timer =
                refreshInMs === undefined
                    ? undefined
                    : setTimeout(tick, refreshInMs);
        };
        tick();
    }

    /** What the service asks before a sign-in starts, then `start`. */
    function begin(
        service: CatalogConnectionV2,
        start: (way: ConnectionAuthV2) => void,
        picked?: ConnectionAuthV2,
    ) {
        about(service);
        const way =
            picked ?? (service.auth.length === 1 ? service.auth[0] : undefined);
        const notice = service.notice ? [service.notice] : [];
        if (!way) {
            const labels: Record<ConnectionAuthV2, string> = {
                oauth: "Sign in on your phone",
                key: "Use a key",
                own_app: "Use my own app",
            };
            const others = service.auth.map(
                (way) =>
                    [
                        labels[way],
                        () => begin({ ...service, notice: "" }, start, way),
                    ] satisfies Button,
            );
            // The last button is the primary one: the preferred way.
            return draw(
                "text",
                [words(...notice, "How do you want to sign in?")],
                [["Cancel", hide], ...others.reverse()],
            );
        }
        const url = way === "oauth" ? undefined : service.setup_url;
        if (!url && way !== "own_app" && !notice.length) return start(way);
        const steps = {
            oauth: [],
            key: ["Make a key on this page, then tap Next."],
            own_app: [
                "1. Make your own app on the service's page.",
                "2. Keep its client id and client secret at hand.",
                "3. Tap Next, and paste both on your phone.",
            ],
        }[way];
        const qr = url
            ? linkQr({ verification_uri: url }, "Setup page")
            : undefined;
        const box = words(...notice, ...(qr || !url ? steps : [...steps, url]));
        draw(qr ? "code" : "text", qr ? [qr, box] : [box], [
            ["Cancel", hide],
            ["Next", () => start(way)],
        ]);
    }

    return {
        element: popup.element,
        begin,
        /** The bridge was asked for a code and has none yet. */
        wait(service: Service) {
            about(service);
            shown = undefined;
            wait("Getting the code…");
        },
        /** The bridge starts it later; said once, with Cancel still there. */
        queued() {
            const [line] = details.children;
            if (popup.element.hidden || line?.textContent === QUEUED) return;
            wait(QUEUED);
        },
        /** Shows the waiting code; the one on show stays as it is. */
        show(service: Service, signin: ConnectionSigninV2) {
            if (signin.url === shown && !popup.element.hidden) return;
            about(service);
            code(signin);
        },
        /** How it ended, briefly; then the card goes. */
        settle(message: string) {
            if (popup.element.hidden) return;
            shown = undefined;
            draw("text", [outcomeLine(message)], [["Close", hide]]);
            timer = setTimeout(hide, OUTCOME_MS);
        },
        hide,
    };
}
