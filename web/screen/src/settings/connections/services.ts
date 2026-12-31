import { element } from "../forms";
import { carousel } from "../layout/carousel";
import type { CatalogConnectionV2, ConnectionAuthV2 } from "../model";
import { tile } from "./tile";

const PER_PAGE = 4;
const hints: Record<ConnectionAuthV2, string> = {
    oauth: "Phone",
    key: "Key",
    own_app: "Set up once",
};

function hint({ auth }: CatalogConnectionV2) {
    return auth
        .map((way, index) => (index ? hints[way].toLowerCase() : hints[way]))
        .join(" or ");
}

function card(service: CatalogConnectionV2) {
    const button = element("button");
    button.type = "button";
    button.className = "pack-card service-card";
    const name = element("span", service.display_name);
    name.className = "service-name";
    const how = element("span", hint(service));
    how.className = "service-hint";
    button.append(tile(service.display_name, service.picture), name, how);
    return button;
}

/** "Add a service": the services not saved yet, four to a page. */
export function serviceCarousel(start: (service: CatalogConnectionV2) => void) {
    const section = element("section");
    section.className = "connection-services";
    section.setAttribute("aria-label", "Add a service");
    let wire = "";
    return {
        element: section,
        render(services: CatalogConnectionV2[]) {
            const next = JSON.stringify(services);
            if (next === wire) return;
            wire = next;
            section.hidden = !services.length;
            section.replaceChildren();
            if (!services.length) return;
            const cards = services.map((service) => {
                const button = card(service);
                button.addEventListener("click", () => start(service));
                return button;
            });
            const count = element("span");
            const row = carousel(
                "Services",
                cards,
                PER_PAGE,
                (index, focus) => {
                    row.show(index);
                    if (focus) cards[index]?.focus({ preventScroll: true });
                },
                (page, pages) => (count.textContent = `${page + 1} / ${pages}`),
            );
            row.rail.classList.add("service-rail");
            row.previous.textContent = "‹";
            row.previous.setAttribute("aria-label", "Previous services");
            row.next.textContent = "›";
            row.next.setAttribute("aria-label", "Next services");
            const header = element("div");
            header.className = "connection-heading";
            header.append(element("h3", "Add a service"));
            if (cards.length > PER_PAGE) {
                const pager = element("div");
                pager.className = "pack-navigation";
                pager.append(row.previous, count, row.next);
                header.append(pager);
            }
            section.append(header, row.rail);
            row.show(0);
        },
    };
}
