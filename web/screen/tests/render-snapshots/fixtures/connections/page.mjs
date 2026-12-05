// A synthetic page in blocks, as a page service returns it: three heading
// levels, paragraphs, nested bullets and a picture. The recipe turns each
// block into one component (connections.test.mjs, `pageMessages`).
export const IMAGE = "https://images.connections.test/route-map.png";
const WORDS =
    "The group meets at the north gate, walks the ridge path to the lookout and " +
    "comes back along the river before lunch.";
export const page = {
    plan: [
        ["h1", "Trip plan"],
        ["p", "We leave on Saturday morning and are back on Sunday evening."],
        ["h2", "Packing"],
        ["bullet", "Rain jackets"],
        ["bullet2", "One for each of us, with hoods"],
        ["bullet", "Snacks for the walk"],
        ["h3", "Shared kit"],
        ["p", WORDS],
        ["image", IMAGE, "Route map"],
    ],
    long: [
        ["h1", "Walking club notes"],
        ...Array.from({ length: 6 }, (_, i) => [
            [i % 2 ? "h3" : "h2", `Week ${i + 1}`],
            ["p", WORDS],
            ["bullet", "Meet at the north gate"],
            ["bullet2", "Bring water and a map"],
        ]).flat(),
    ],
};
