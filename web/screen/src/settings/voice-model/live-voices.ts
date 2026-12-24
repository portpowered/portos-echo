// The Live API's built-in voices, by the language and accent OpenAI lists for
// each (developers.openai.com, Live conversations guide, 2026-12-23). The API
// checks the pick, so a voice saved before this list changed stays offered.
type VoiceGroup = readonly [label: string, voices: readonly string[]];
export const liveVoices: readonly VoiceGroup[] = [
    // Accepted by the API without a listed language; marin is its default.
    [
        "Standard",
        [
            "marin",
            "alloy",
            "ash",
            "ballad",
            "cedar",
            "coral",
            "echo",
            "sage",
            "shimmer",
            "verse",
        ],
    ],
    ["English (North American)", ["gleam", "meridian"]],
    ["English (Southern U.S.)", ["cinder", "delta"]],
    ["English (British)", ["halo", "vesper"]],
    ["English (Irish)", ["stone", "willow"]],
    ["English (Australian)", ["pearl", "quartz", "ripple"]],
    ["English (Indian)", ["aabha"]],
    ["English (Filipino)", ["beacon"]],
    ["Arabic (Egyptian)", ["nader", "yomna"]],
    ["Chinese (Mandarin)", ["bailin", "tanyang"]],
    ["French", ["brise", "sillage"]],
    ["German", ["flitz", "juni", "nuri"]],
    ["Hindi", ["nira"]],
    ["Japanese", ["harema", "shida"]],
    ["Korean", ["noeul", "sandeul"]],
    ["Portuguese (Brazilian)", ["bossa", "tempo"]],
    ["Spanish (Argentine)", ["calandria", "compas", "hornero"]],
    ["Spanish (Mexican)", ["destello", "luciernaga"]],
    ["Spanish (Spain)", ["lino", "senda"]],
    ["Turkish", ["orkun", "yaz"]],
];

const accented: Readonly<Record<string, string>> = {
    compas: "Compás",
    luciernaga: "Luciérnaga",
};

export function voiceTitle(name: string) {
    return accented[name] ?? name.charAt(0).toUpperCase() + name.slice(1);
}
