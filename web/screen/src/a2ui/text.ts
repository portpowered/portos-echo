// The basic catalog's Text with the Echo's variants for long content (MCP
// connections Task 14; contract `a2ui::basic::TextVariant`): `h1`, `h2` and
// `h3` for a page's headings and `strong` for an unread email. web_core's Text
// element already draws `h1` to `h3` as headings; `strong` is body text made
// bold by surface.css. Its schema is the published one with the variants
// added, so every other field is checked as before.
import { Catalog, type ComponentApi } from "@a2ui/web_core";
import { basicCatalog } from "@a2ui/web_core/catalogs/basic/v1";
import { EchoIcon } from "./basic/icon";
import { EchoImage } from "./basic/image";
import { EchoAudioPlayer, EchoDateTimeInput } from "./basic/inputs";

const TEXT_VARIANTS = ["caption", "body", "h1", "h2", "h3", "strong"];

type Json = Record<string, unknown>;
type Drawn = ComponentApi & {
    readonly tagName: string;
    readonly element: CustomElementConstructor;
};

/** The basic catalog's components, with Text taking the Echo's variants,
 *  Icon drawing its names itself (./basic/icon.ts) and DateTimeInput and
 *  AudioPlayer drawn for touch (./basic/inputs.ts). */
const DRAWN: Record<string, { tagName: string } & CustomElementConstructor> = {
    Icon: EchoIcon,
    Image: EchoImage,
    DateTimeInput: EchoDateTimeInput,
    AudioPlayer: EchoAudioPlayer,
};
export function echoTextComponents(): Drawn[] {
    // The published document always holds Text, with its `properties`.
    const published = basicCatalog.toJson() as {
        catalogId: string;
        components: { Text: Json & { properties: Record<string, Json> } };
        $defs: Json;
    };
    const text = published.components.Text;
    const properties = text.properties;
    const document = {
        catalogId: published.catalogId,
        components: {
            Text: {
                ...text,
                properties: {
                    ...properties,
                    variant: { ...properties.variant, enum: TEXT_VARIANTS },
                },
                unevaluatedProperties: false,
            },
        },
        $defs: { Weight: published.$defs.Weight },
        functions: {},
    };
    const schema = Catalog.fromJson(document, "1.0").components.get("Text");
    return [...basicCatalog.components.values()].map((entry) =>
        entry.name === "Text" && schema
            ? { ...entry, schema: schema.schema }
            : DRAWN[entry.name]
              ? {
                    ...entry,
                    tagName: DRAWN[entry.name]!.tagName,
                    element: DRAWN[entry.name]!,
                }
              : entry,
    );
}

/** The basic catalog without `openUrl`, the screen has no browser, and with
 *  the Echo's Text variants. */
export function screenCatalog() {
    const functions = [...basicCatalog.functions]
        .filter(([name]) => name !== "openUrl")
        .map(([, implementation]) => implementation);
    return basicCatalog.copyWith({
        functions,
        components: echoTextComponents(),
    });
}
