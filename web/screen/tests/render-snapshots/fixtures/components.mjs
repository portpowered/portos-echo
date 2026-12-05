// One small, realistic surface per component of the screen's A2UI catalogs
// (design 2026-12-02-a2ui-screen.md, 4.2 and 4.3): every basic catalog
// component (web_core's basic catalog, with the Echo's Text variants) under a
// title, asking for the side card, and our catalog's Gallery, WebVideo and
// Map, which always take the whole screen. Long words and long labels are on
// purpose: on the side nothing may run out of the card. Pictures are inline
// SVG and media are data: URLs, so nothing leaves the page.
// tests/a2ui/components.mjs checks their geometry; components.test.mjs
// renders them.

export const BASIC =
    "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
export const ECHO = "urn:portos:echo:a2ui:catalog:v1";

const svg = (width, height, fill) =>
    "data:image/svg+xml," +
    encodeURIComponent(
        `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><rect width="${width}" height="${height}" fill="${fill}"/></svg>`,
    );
const MAIL =
    "M20 4H4c-1.1 0-1.99.9-1.99 2L2 18c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2zm0 4l-8 5-8-5V6l8 5 8-5v2z";
const text = (id, words, variant) => ({
    id,
    component: "Text",
    text: words,
    ...(variant && { variant }),
});
const event = (name) => ({ event: { name } });
const button = (id, words, variant) => [
    {
        id,
        component: "Button",
        child: `${id}t`,
        action: event(id),
        ...(variant && { variant }),
    },
    text(`${id}t`, words),
];

/** Each basic component's parts, the first ones the title's siblings. */
const PARTS = {
    Text: [
        text(
            "a",
            "The neighbourhood association meets on Thursday at the library to plan the spring clean-up and the summer fair.",
        ),
        text(
            "b",
            "https://www.example.org/a/really/long/link/without/any/spaces/that/keeps/going",
            "caption",
        ),
    ],
    Image: [
        {
            id: "a",
            component: "Image",
            url: svg(400, 300, "#2f7d5a"),
            description: "A green square",
        },
    ],
    Icon: [
        { id: "a", component: "Row", align: "center", children: ["i", "t"] },
        { id: "i", component: "Icon", name: { svgPath: MAIL } },
        text("t", "Three new emails from the school"),
        { id: "b", component: "Icon", name: "calendarToday" },
        // A name the screen has no outline for draws nothing.
        { id: "c", component: "Icon", name: "visibilityOff" },
    ],
    Video: [
        {
            id: "a",
            component: "Video",
            url: "data:video/mp4;base64,AAAA",
            posterUrl: svg(640, 360, "#33405e"),
        },
    ],
    AudioPlayer: [
        {
            id: "a",
            component: "AudioPlayer",
            url: "data:audio/mpeg;base64,AAAA",
            description: "Morning briefing, 5 December",
        },
    ],
    Row: [
        { id: "a", component: "Row", children: ["x", "y", "z"] },
        text("x", "Monday 9:00"),
        text("y", "Dentist appointment at the clinic on the high street"),
        text("z", "Confirmed"),
    ],
    Column: [
        { id: "a", component: "Column", children: ["x", "y", "z"] },
        text("x", "Flight BA 283"),
        text("y", "Departs 11:40 from Terminal 5, the gate opens at 10:50"),
        text("z", "Seat 32A", "caption"),
    ],
    List: [
        { id: "a", component: "List", children: ["x", "y", "z"] },
        text("x", "Milk"),
        text("y", "Bread"),
        text("z", "Everything for the birthday cake, candles included"),
    ],
    Card: [
        { id: "a", component: "Card", child: "c" },
        { id: "c", component: "Column", children: ["x", "y"] },
        text("x", "Weather", "strong"),
        text("y", "Sunny, 14 to 19 degrees, a light wind from the west"),
    ],
    Divider: [
        text("a", "Unread"),
        { id: "b", component: "Divider" },
        text("c", "Read earlier"),
    ],
    Tabs: [
        {
            id: "a",
            component: "Tabs",
            tabs: [
                { title: "Today", child: "x" },
                { title: "Tomorrow", child: "y" },
                { title: "This weekend", child: "z" },
            ],
        },
        text("x", "Sunny and mild all day."),
        text("y", "Showers in the afternoon."),
        text("z", "Dry, and cooler on Sunday."),
    ],
    Modal: [
        { id: "a", component: "Modal", trigger: "open", content: "x" },
        ...button("open", "Show details"),
        text("x", "The parcel is at the depot and arrives tomorrow."),
    ],
    Button: [
        { id: "a", component: "Row", children: ["reply", "archive", "later"] },
        ...button("reply", "Reply", "primary"),
        ...button("archive", "Archive"),
        ...button("later", "Remind me later", "borderless"),
    ],
    TextField: [
        {
            id: "a",
            component: "TextField",
            label: "Message",
            value: "",
            placeholder: "Type a short reply",
        },
        {
            id: "b",
            component: "TextField",
            label: "Notes",
            value: "Pick up the dry cleaning before six",
            variant: "longText",
        },
    ],
    CheckBox: [
        {
            id: "a",
            component: "CheckBox",
            label: "Water the plants",
            value: true,
        },
        {
            id: "b",
            component: "CheckBox",
            label: "Take the recycling out to the kerb before the morning collection",
            value: false,
        },
    ],
    ChoicePicker: [
        {
            id: "a",
            component: "ChoicePicker",
            label: "Dinner",
            value: ["pasta"],
            options: [
                ["Pasta", "pasta"],
                ["Curry", "curry"],
                ["Fish and chips from the place on the corner", "fish"],
            ].map(([label, value]) => ({ label, value })),
        },
        {
            id: "b",
            component: "ChoicePicker",
            label: "Rooms",
            variant: "multipleSelection",
            displayStyle: "chips",
            value: ["kitchen"],
            options: ["Kitchen", "Living room", "Bedroom", "Office"].map(
                (label) => ({ label, value: label.toLowerCase() }),
            ),
        },
    ],
    Slider: [
        {
            id: "a",
            component: "Slider",
            label: "Volume",
            min: 0,
            max: 100,
            value: 40,
        },
    ],
    DateTimeInput: [
        {
            id: "a",
            component: "DateTimeInput",
            label: "Remind me at",
            value: "",
            enableDate: true,
            enableTime: true,
        },
    ],
};

// Lists with pictures (owner 2026-12-05): rows of a thumbnail beside words,
// explicit and from a template over the data model, and picks (Buttons) with
// a picture. Generic names; one picture never loads and one item has none.
// The templated list binds its picture and name with A2UI 1.0's `path` and
// its detail with web_core's `@path`: the page reads both.
const pic = (fill) => svg(160, 120, fill);
/** A picture that never loads: these bytes are no PNG. */
export const BROKEN = "data:image/png;base64,AAAA";
export const PLACES = [
    {
        name: "Noodle bar",
        detail: "Noodles · 5 min walk",
        image: pic("#c9783a"),
    },
    { name: "Taco stand", detail: "Tacos · 8 min walk", image: pic("#3a8fc9") },
    { name: "Salad place", detail: "Salads · 10 min walk", image: BROKEN },
    { name: "Soup kitchen", detail: "Soups · 12 min walk" },
];
const thumbRow = (id, place) => [
    { id, component: "Row", children: [`${id}i`, `${id}c`] },
    {
        id: `${id}i`,
        component: "Image",
        url: place.image,
        description: place.name,
    },
    { id: `${id}c`, component: "Column", children: [`${id}n`, `${id}d`] },
    text(`${id}n`, place.name, "strong"),
    text(`${id}d`, place.detail, "caption"),
];
/** Six picks with pictures, one that fails: more than the side card shows. */
export const SIX = [
    ...PLACES.slice(0, 3),
    {
        name: "Curry house",
        detail: "Curries · 14 min walk",
        image: pic("#8a5cc9"),
    },
    { name: "Bakery", detail: "Bread · 15 min walk", image: pic("#c9b23a") },
    {
        name: "Dumpling shop",
        detail: "Dumplings · 18 min walk",
        image: pic("#3ac98a"),
    },
];
/** Picks: Buttons, each a Row of a picture beside a name and a detail. */
const picks = (places) =>
    places.flatMap((place, i) => [
        {
            id: `p${i}`,
            component: "Button",
            child: `p${i}r`,
            action: event(`pick${i}`),
        },
        { id: `p${i}r`, component: "Row", children: [`p${i}i`, `p${i}c`] },
        {
            id: `p${i}i`,
            component: "Image",
            url: place.image,
            description: place.name,
        },
        { id: `p${i}c`, component: "Column", children: [`p${i}n`, `p${i}d`] },
        text(`p${i}n`, place.name, "strong"),
        text(`p${i}d`, place.detail, "caption"),
    ]);
const image = (id, place, variant) => ({
    id,
    component: "Image",
    url: place.image,
    description: place.name,
    ...(variant && { variant }),
});
/** One paragraph for an item, as a model writes it: name, detail, credit. */
const paragraph = (place) =>
    `${place.name}: ${place.detail}. Photo: example.org`;
/** Items as a model may shape them (owner 2026-12-05, after the Echo). */
const COMPOSED = {
    // Column[Image, Text]: the device's lunch picks.
    "Columns with pictures": PLACES.slice(0, 3).flatMap((place, i) => [
        { id: `c${i}`, component: "Column", children: [`c${i}i`, `c${i}t`] },
        image(`c${i}i`, place),
        text(`c${i}t`, paragraph(place)),
    ]),
    // List of Card > Column[Image, Text, Text].
    "Cards with pictures": [
        { id: "a", component: "List", children: ["k0", "k1", "k2"] },
        ...PLACES.slice(0, 3).flatMap((place, i) => [
            { id: `k${i}`, component: "Card", child: `k${i}c` },
            {
                id: `k${i}c`,
                component: "Column",
                children: [`k${i}i`, `k${i}n`, `k${i}d`],
            },
            image(`k${i}i`, place, "header"),
            text(`k${i}n`, place.name, "h3"),
            text(`k${i}d`, place.detail, "caption"),
        ]),
    ],
    // Row[Image, Text], the words after the picture or before it.
    "Rows with one text": PLACES.slice(0, 3).flatMap((place, i) => [
        {
            id: `w${i}`,
            component: "Row",
            children: i === 1 ? [`w${i}t`, `w${i}i`] : [`w${i}i`, `w${i}t`],
        },
        image(`w${i}i`, place),
        text(`w${i}t`, paragraph(place)),
    ]),
    // Column[Image, Text] for each Image variant: icon and avatar stay small.
    "Pictures by variant": [
        "smallFeature",
        "mediumFeature",
        "largeFeature",
        "header",
        "avatar",
        "icon",
    ].flatMap((variant, i) => [
        { id: `v${i}`, component: "Column", children: [`v${i}i`, `v${i}t`] },
        image(`v${i}i`, PLACES[i % 2], variant),
        text(`v${i}t`, `${PLACES[i % 2].name}, ${variant}`),
    ]),
};
const LISTS = {
    "List with thumbnails": [
        { id: "a", component: "List", children: ["r0", "r1", "r2"] },
        ...PLACES.slice(0, 3).flatMap((place, i) => thumbRow(`r${i}`, place)),
    ],
    "Picks with pictures": picks(PLACES.slice(0, 3)),
    "Six picks with pictures": picks(SIX),
    "Templated list with pictures": [
        {
            id: "a",
            component: "List",
            children: { path: "/items", componentId: "tile" },
        },
        { id: "tile", component: "Card", child: "tileRow" },
        {
            id: "tileRow",
            component: "Row",
            children: ["tileImage", "tileText"],
        },
        {
            id: "tileImage",
            component: "Image",
            url: { path: "image" },
            description: { "@path": "name" },
        },
        {
            id: "tileText",
            component: "Column",
            children: ["tileName", "tileDetail"],
        },
        {
            id: "tileName",
            component: "Text",
            variant: "strong",
            text: { path: "name" },
        },
        {
            id: "tileDetail",
            component: "Text",
            variant: "caption",
            text: { "@path": "detail" },
        },
    ],
};
/** The templated list's items: a picture, one that fails, and none. */
export const TEMPLATED = [PLACES[0], PLACES[2], PLACES[3]];
const DATA = { "Templated list with pictures": { items: TEMPLATED } };

/** Our catalog's components, each the root of its surface. */
const MEDIA = {
    Gallery: {
        component: "Gallery",
        images: [{ url: svg(40, 30, "#c33"), caption: "Red" }],
    },
    WebVideo: {
        component: "WebVideo",
        provider: "youtube",
        videoId: "abc123def45",
    },
    Map: { component: "Map", center: { lat: 51.5, lng: -0.12 }, zoom: 12 },
};

/** The basic catalog's components, in the catalog's order. */
export const BASIC_COMPONENTS = Object.keys(PARTS);
/** Our catalog's components, always the whole screen. */
export const MEDIA_COMPONENTS = Object.keys(MEDIA);
/** The lists with pictures. */
export const LIST_FIXTURES = Object.keys(LISTS);
/** More shapes of an item with a picture. */
export const COMPOSED_FIXTURES = Object.keys(COMPOSED);

/** The createSurface message for component or list `name`, asking for the
 *  side or `placement`. */
export function componentSurface(name, placement = "side") {
    const metadata = { extensions: { echo_placement: placement } };
    if (MEDIA[name])
        return {
            createSurface: {
                surfaceId: name.toLowerCase(),
                catalogId: ECHO,
                metadata,
                dataModel: {},
                components: [{ id: "root", ...MEDIA[name] }],
            },
        };
    const parts = PARTS[name] ?? LISTS[name] ?? COMPOSED[name];
    const owned = new Set(
        parts.flatMap((part) => [
            part.child,
            part.trigger,
            part.content,
            ...(Array.isArray(part.children)
                ? part.children
                : [part.children?.componentId]),
            ...(part.tabs ?? []).map((tab) => tab.child),
        ]),
    );
    return {
        createSurface: {
            surfaceId: name.toLowerCase().replaceAll(" ", "-"),
            catalogId: BASIC,
            metadata,
            dataModel: structuredClone(DATA[name] ?? {}),
            components: [
                {
                    id: "root",
                    component: "Column",
                    children: [
                        "title",
                        ...parts
                            .filter((part) => !owned.has(part.id))
                            .map((part) => part.id),
                    ],
                },
                text("title", `${name} on the side`, "h3"),
                ...parts,
            ],
        },
    };
}
