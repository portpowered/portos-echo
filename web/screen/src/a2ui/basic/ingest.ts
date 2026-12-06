// What the page changes in an A2UI message before web_core sees it (owner
// 2026-12-05), in one place, so a surface an agent wrote to the A2UI 1.0
// spec draws as meant:
// - A data binding `{"path": …}` becomes web_core's `{"@path": …}`: the spec
//   allows both, but web_core resolves only `@path` and drew the other as
//   "[object Object]". A List's template (`{path, componentId}`) and an
//   updateDataModel's own `path` are not bindings and stay.
// - An Icon name the basic catalog does not have (a typo, `checkCircle`)
//   draws nothing instead of failing the whole surface: it becomes an empty
//   `svgPath`, which basic/icon.ts draws as nothing. The page counts them.
import { IconApi } from "@a2ui/web_core/catalogs/basic/v1";

type Body = Record<string, unknown>;

const isBody = (value: unknown): value is Body =>
    typeof value === "object" && value !== null && !Array.isArray(value);

/** `value` with every `{"path": "…"}` binding written as `{"@path": "…"}`. */
function bindings(value: unknown): unknown {
    if (Array.isArray(value)) return value.map(bindings);
    if (!isBody(value)) return value;
    const keys = Object.keys(value);
    if (
        keys.length === 1 &&
        keys[0] === "path" &&
        typeof value.path === "string"
    )
        return { "@path": value.path };
    return Object.fromEntries(
        keys.map((key) => [key, bindings(value[key])] as const),
    );
}

const iconName = IconApi.schema.shape.name;

/** A message's components, normalized, and how many icon names it dropped. */
export function ingest(message: Body): { message: Body; dropped: number } {
    let dropped = 0;
    const components = (list: unknown) =>
        Array.isArray(list)
            ? list.map((part: unknown) => {
                  if (!isBody(part)) return part;
                  const next = bindings(part) as Body;
                  if (
                      next.component === "Icon" &&
                      typeof next.name === "string" &&
                      !iconName.safeParse(next.name).success
                  ) {
                      dropped++;
                      next.name = { svgPath: "" };
                  }
                  return next;
              })
            : list;
    const out = { ...message };
    for (const key of ["createSurface", "updateComponents"])
        if (isBody(out[key]) && "components" in (out[key] as Body))
            out[key] = {
                ...(out[key] as Body),
                components: components((out[key] as Body).components),
            };
    return { message: out, dropped };
}
