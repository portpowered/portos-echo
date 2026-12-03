//! The `echo-screen` skill (design 2026-12-02-a2ui-screen.md, 4.3): how to use
//! the Echo's screen and our catalog. The runner reads it with `read_skill`
//! once, so the guidance is not sent on every turn. Without a Maps key the
//! skill never names `Map` or `maps_route`.
use super::A2ui;

pub(crate) const NAME: &str = "echo-screen";

/// A built-in runner skill: its catalog line and its Markdown body.
pub(crate) struct ScreenSkill {
    pub(crate) name: &'static str,
    pub(crate) description: String,
    pub(crate) body: String,
}

const SCREEN: &str = "# The Echo's screen

The Echo has a 960x600 landscape touch screen. It has no keyboard and never opens links.
One surface is shown at a time: a new `createSurface` replaces the open one, and the face
returns when it closes or sits idle. Live captions cover the bottom strip of the screen, so
keep the bottom free of anything the user must read.

Show something only when it helps: pictures, a video, a short list or a card. Say the
answer aloud as well; the screen adds to the voice, it never replaces it.

## Catalogs

- Basic: `https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json` (Text, Image,
  Video, Column, Row, Card, List, Button and the rest of A2UI 1.0 basic).
- Ours: `urn:portos:echo:a2ui:catalog:v1`. Prefer it for pictures and web video.

Name the catalog in `createSurface.catalogId`. A component from the other catalog names it
with `\"@catalogId\"`. `openUrl` is not available. Action names starting with `echo.` belong
to the page.

## Gallery

Full-screen pictures with the caption and source at the top, \"n of m\", swipe, Next and Back.
`images`: 1 to 24 of `{url, caption?, source?}`, every url `https:`. `index`: the picture
shown, from 0; bind it to the data model (`{\"@path\": \"/index\"}`) so it survives a replay.
`fit`: `contain` (default) or `cover`.

```json
[{\"version\":\"1.0\",\"createSurface\":{\"surfaceId\":\"pandas\",
  \"catalogId\":\"urn:portos:echo:a2ui:catalog:v1\",\"dataModel\":{\"index\":0},
  \"components\":[{\"id\":\"root\",\"component\":\"Gallery\",\"index\":{\"@path\":\"/index\"},
    \"images\":[{\"url\":\"https://example.org/panda.jpg\",\"caption\":\"A red panda\",
      \"source\":\"https://example.org/pandas\"}]}]}}]
```

When the user says next, back or close, call `screen_control` with `next`, `previous` or
`close`. A touch already moves the gallery; nothing comes back to you.

### Finding pictures

Search the web for pages about the subject, then take each page's `og:image` (or
`twitter:image`, or the first large `<img>`) as the picture and the page as its `source`.
Use only `https:` picture URLs that load directly as an image; skip logos, icons and
thumbnails smaller than about 600 px. Four to eight pictures are usually enough.

## WebVideo

A YouTube video in its embed player: `{\"component\":\"WebVideo\",\"provider\":\"youtube\",
\"videoId\":\"<id>\",\"start\":<seconds>?}`. The id is the `v=` value of a watch URL or the last
path segment of a `youtu.be` link. The video pauses while the user talks and resumes after.
`screen_control` `pause` and `play` control it. If the owner of the video refused embedding,
the screen says so and you receive an `EMBED_REFUSED` note: tell the user and offer another
video. For a direct video file use the basic `Video`.
";

const MAP: &str = "
## Map

A Google map. Call `maps_route` first for directions: it returns `route`, `summary` and
`markers` ready for the `Map`; copy them as given. Without an origin the route starts at home.

```json
{\"id\":\"root\",\"component\":\"Map\",\"route\":{\"polyline\":\"<from maps_route>\",\"mode\":\"drive\"},
 \"summary\":{\"duration\":\"25 min\",\"distance\":\"18 km\",\"arriveBy\":\"<from maps_route>\"},
 \"markers\":[{\"position\":{\"lat\":52.52,\"lng\":13.40},\"label\":\"Start\"}]}
```

For a place without a route, give `center`, `zoom` (1 to 20) and a marker.
";

impl A2ui {
    /// The skill for this call: it names `Map` only while a Maps key is configured.
    pub(crate) fn skill(&self) -> ScreenSkill {
        let maps = self.maps_offered();
        let description = if maps {
            "How to use the Echo's screen: layout, Gallery, WebVideo, Map and finding pictures. Read before the first screen_render."
        } else {
            "How to use the Echo's screen: layout, Gallery, WebVideo and finding pictures. Read before the first screen_render."
        };
        let mut body = String::from(SCREEN);
        if maps {
            body.push_str(MAP);
        }
        ScreenSkill {
            name: NAME,
            description: description.into(),
            body,
        }
    }
}
