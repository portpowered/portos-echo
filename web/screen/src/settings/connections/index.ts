import { element } from "../forms";
import type {
    CatalogConnectionV2,
    ConnectionAuthV2,
    ConnectionOperationV2,
    ConnectionsV2,
    SavedConnectionV2,
} from "../model";
import { addressForm } from "./address";
import { operateConnections, readConnections, saveSecret } from "./api";
import { connectionPopup, type Secret, type Service } from "./popup";
import { savedList } from "./saved";
import { serviceCarousel } from "./services";

type Perform = (
    work: (signal: AbortSignal) => Promise<string>,
    message?: string,
) => Promise<boolean>;

type Flow = {
    name: string;
    before: string | undefined;
    seen: boolean;
    until: number;
};

const POLL_MS = 1000;
// How long a sign-in may go without a code or a result before it is over: the
// bridge finds the service's sign-in page first, and checks it after.
const SETTLE_MS = 30_000;
// How long a service may still read as signed out once its code has gone.
const LAG_MS = 10_000;
const UNREACHED = "The Echo did not answer. Open this tab again to retry.";
const UNCONFIRMED = "The request could not be confirmed. Try again.";

const words = (error: unknown, signal?: AbortSignal) =>
    error instanceof Error && !(error instanceof TypeError) && !signal?.aborted
        ? error.message
        : undefined;

// The Connections tab: the saved services, the ones that can be added, and a
// server by its address. It reads the bridge when it is shown and after each
// change, and again and again only while a sign-in waits.
export function mountConnections(
    panel: HTMLElement,
    actions: string,
    perform: Perform,
) {
    const message = element("p");
    message.className = "connection-message";
    message.setAttribute("aria-live", "polite");
    const heading = element("h3", "Connected");
    heading.className = "connection-title";
    const none = element("p", "Nothing is connected yet.");
    const popup = connectionPopup({ cancel, send });
    const saved = savedList({
        again,
        approve: ({ name }, approval) =>
            change({ operation: "set_approval", version: 2, name, approval }),
        remove: ({ name }) =>
            void change({
                operation: "disconnect",
                version: 2,
                name,
                confirm: true,
            }),
    });
    const services = serviceCarousel((service) => choose(service));
    const address = addressForm(
        () =>
            new Set([
                "portos",
                ...(data?.catalog ?? []).map(({ name }) => name),
                ...(data?.connections ?? []).map(({ name }) => name),
            ]),
        (operation, host) => void connect(operation, host),
    );
    const body = element("div");
    body.append(heading, none, saved.element, services.element, address);
    body.hidden = true;
    panel.append(message, body, popup.element);

    let data: ConnectionsV2 | undefined;
    let problem: string | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let current: AbortController | undefined;
    let stopped = false;
    // The sign-in this page follows: what its service's status was before,
    // whether its code has shown, and when to give up without a result.
    let flow: Flow | undefined;
    // A code the user cancelled, until the bridge stops reporting it.
    let cancelled: string | undefined;

    const entry = (name: string) =>
        data?.connections.find((item) => item.name === name);
    const about = (name: string, host = name): Service =>
        entry(name) ??
        data?.catalog.find((item) => item.name === name) ?? {
            display_name: host,
        };

    // The bridge starts a phone sign-in between conversations; until then its
    // service is pending and there is no code.
    const queued = ({ auth, status }: SavedConnectionV2) =>
        auth === "oauth" && status === "pending";

    function halt() {
        clearTimeout(timer);
        current?.abort();
        current = undefined;
    }
    function waiting() {
        if (data?.signin)
            return (
                Date.now() <
                Number(data.signin.expires_at_unix) * 1000 + SETTLE_MS
            );
        return !!flow || !!data?.connections.some(queued);
    }
    async function refresh() {
        halt();
        if (stopped) return;
        const controller = new AbortController();
        current = controller;
        const timeout = setTimeout(() => controller.abort(), 10_000);
        try {
            const read = await readConnections(actions, controller.signal);
            if (current !== controller) return;
            data = read;
            problem = undefined;
        } catch (error) {
            if (current !== controller) return;
            problem = words(error, controller.signal) ?? UNREACHED;
        } finally {
            clearTimeout(timeout);
        }
        current = undefined;
        render();
        if (waiting()) timer = setTimeout(() => void refresh(), POLL_MS);
    }
    function render() {
        message.textContent = problem ?? data?.message ?? "";
        message.hidden = !message.textContent;
        body.hidden = !data;
        if (!data) return;
        const { catalog, connections } = data;
        none.hidden = !!connections.length;
        saved.render(connections);
        services.render(catalog.filter(({ name }) => !entry(name)));
        follow();
    }
    function follow() {
        const signin = data?.signin;
        if (!signin) cancelled = undefined;
        else if (signin.url !== cancelled) {
            flow = {
                name: signin.name,
                before: undefined,
                seen: true,
                until: Date.now() + SETTLE_MS,
            };
            popup.show(about(signin.name), signin);
        }
        if (signin || !flow) return;
        const { auth, status } = entry(flow.name) ?? {};
        if (!data?.message && unsettled(flow, auth, status)) return;
        const { display_name: name } = about(flow.name);
        flow = undefined;
        popup.settle(
            data?.message ??
                (status === "connected"
                    ? `${name} is connected`
                    : status === "pending"
                      ? auth === "own_app"
                          ? `${name}'s app is saved. Sign in after the conversation ends.`
                          : `${name} is ready after the conversation ends`
                      : `${name} did not connect. Try again.`),
        );
    }

    // Whether a sign-in with no code on show can still get one, or a result.
    function unsettled(
        flow: Flow,
        auth?: ConnectionAuthV2,
        status?: SavedConnectionV2["status"],
    ) {
        const left = flow.until - Date.now();
        if (flow.seen)
            return (
                status !== "connected" &&
                status !== "pending" &&
                left > (status === "checking" ? 0 : SETTLE_MS - LAG_MS)
            );
        if (status === "pending") {
            // An app saved earlier waits for the same moment; nothing is queued.
            if (auth !== "oauth" && flow.before === "pending") return false;
            flow.until = Date.now() + SETTLE_MS;
            popup.queued();
            return true;
        }
        return !(status === "connected" && flow.before !== status) && left > 0;
    }

    // One request in Settings' one slot; resolves to why it failed, if it did.
    async function run(work: (signal: AbortSignal) => Promise<void>) {
        let failure: string | undefined = UNCONFIRMED;
        halt();
        await perform(async (signal) => {
            try {
                await work(signal);
                failure = undefined;
            } catch (error) {
                failure = words(error, signal) ?? UNCONFIRMED;
                throw error;
            }
            return "";
        }, "Saving…");
        return failure;
    }
    const operate = (operation: ConnectionOperationV2) =>
        run((signal) => operateConnections(actions, signal, operation));
    async function change(operation: ConnectionOperationV2) {
        const failure = await operate(operation);
        void refresh();
        return failure === undefined;
    }
    async function connect(operation: ConnectionOperationV2, host?: string) {
        if (operation.operation !== "connect") return;
        const { name } = operation;
        popup.wait(about(name, host));
        flow = {
            name,
            before: entry(name)?.status,
            seen: false,
            until: Date.now() + SETTLE_MS,
        };
        const failure = await operate(operation);
        if (failure !== undefined) {
            flow = undefined;
            popup.settle(failure);
        }
        void refresh();
    }
    function choose(service: CatalogConnectionV2, way?: ConnectionAuthV2) {
        const { name } = service;
        popup.begin(
            service,
            (auth) =>
                void connect({ operation: "connect", version: 2, name, auth }),
            way,
        );
    }
    // A saved service signs in the way it was added; one whose key or app is
    // missing gets its first steps again.
    function again({ name, auth, key_set: stored }: SavedConnectionV2) {
        const service = data?.catalog.find((item) => item.name === name);
        if (service && auth !== "oauth" && !stored) choose(service, auth);
        else void connect({ operation: "connect", version: 2, name, auth });
    }
    async function cancel() {
        cancelled = data?.signin?.url;
        flow = undefined;
        popup.hide();
        const failure = await operate({ operation: "cancel", version: 2 });
        if (failure !== undefined) cancelled = undefined;
        void refresh();
    }
    async function send(secret: Secret) {
        const name = data?.signin?.name;
        if (!name) return UNCONFIRMED;
        const failure = await run((signal) =>
            saveSecret(actions, signal, name, { version: 2, ...secret }),
        );
        void refresh();
        return failure;
    }

    return {
        /** The tab is shown: what it says is read again. */
        refresh,
        stop() {
            stopped = true;
            halt();
            popup.hide();
        },
    };
}
