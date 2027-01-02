//! The `echo-screen` skill (design 2026-12-02-a2ui-screen.md, 4.3): how to use
//! the Echo's screen and our catalog. The runner reads it with `read_skill`
//! once, so the guidance is not sent on every turn. Without a Maps key the
//! skill never names `Map` or `maps_route`. The standing screen rules are
//! not in the skill: every call with the screen tools carries them, with
//! what the screen shows as the call starts (design 4.4, amended 2026-12-04).
use super::{A2ui, store::Media};

pub const NAME: &str = "echo-screen";

pub use echo_bridge_host::runner_skills::ScreenSkill;

/// The runner's standing rule while it has the screen tools. What the screen
/// shows outlives the call, so stop-like words go to `screen_control` first;
/// only `no_surface` turns them into the end of the call.
pub(super) const RUNNER_RULE: &str = "The Echo's screen keeps showing what you put on it after the call ends, so \
the user's short commands are often about the screen. For native audio, use screen_control with stop, pause or \
play to stop, pause or resume it, even with a card open. Otherwise, when the user says stop, close it, turn it off, enough, \
go away, pause, bare play or resume, and the screen may show something (see Screen at call start, or something you showed \
in this call), call screen_control first: close for stop, close it, turn it off, enough or go away; pause for \
pause; play for play, go on or resume. Do not call end_session or extend_session for those words. Only when \
screen_control answers no_surface do they mean the call, as above. A question, such as what time is it, is \
never a request to end the call: answer it, whatever the screen shows. After screen_control, finish with an \
empty reply after a successful short control. Report a failure or the result of a new request. A request to play a title or topic starts new media even \
if a video is open. For YouTube on this Echo read echo-screen and render WebVideo. Keep contact matches private. \
When your answer is a short list of about five items or fewer, such as emails, events, tasks or results, also show it on the screen without being asked: a side list card, as the echo-screen skill's Top items recipe draws it. A longer list, or show me all, goes full screen.";

/// The voice's half: delegate screen commands without a goodbye.
pub(super) const VOICE_RULE: &str = "While native audio is playing or paused or the screen shows something, stop, \
close it, turn it off, enough, pause, bare play and resume are about the screen, not the call: delegate them to the \
background agent with the user's exact words, then say only a brief okay, never goodbye. For a new title or topic, \
delegate the whole request and wait silently for the result. A question asked \
while the screen shows something is an ordinary question.";

/// What the screen shows, for a model: the main component and, for media,
/// what it does. Never ids, values, text or URLs.
pub(super) fn describe(open: Option<&super::store::Surface>) -> String {
    let Some(open) = open else {
        return "nothing".into();
    };
    let kind = open.kind().unwrap_or("a surface");
    match open.plays().then(|| open.media()) {
        Some(Media::None) => format!("{kind} (not playing)"),
        Some(media) => format!("{kind} ({})", media.as_str()),
        None => kind.into(),
    }
}

const SCREEN: &str = "# The Echo's screen

The Echo has a 960x600 landscape touch screen. It has no keyboard and never opens links.
One surface is shown at a time: a new `createSurface` replaces the open one, and the face
returns when it closes or sits idle. Live captions cover the bottom strip of the screen, so
keep the bottom free of anything the user must read.

Show something when it helps: pictures, a video, a short list or a card. Say the answer
aloud as well; the screen adds to the voice, it never replaces it.

## Where a surface goes

`createSurface.metadata.extensions.echo_placement` says where the surface sits:

- `\"side\"`: short things, such as a weather card, the top three emails, a few events or a
  to-do list. The card takes the right-side slot, over the face, which stays as it is.
  Up to five compact rows fit.
- `\"full\"`: long lists, tables, an email's body, a page, or when the user asks to see
  everything. The face shrinks to a badge in the corner.
- `\"auto\"`, or no `echo_placement`: the side while the content fits there, else the whole
  screen.

The screen never cuts a side card off: one that does not fit moves to the whole screen. A
Gallery or WebVideo always takes the whole screen. The face may change while a card is
up (`show_emotion`); the card stays.

## Short lists go on the screen too

When the spoken answer is a short list of about five items or fewer (emails, events, tasks,
results), also render it as a side list card with the Top items recipe below, even when the
user did not ask for the screen. Never display private contact matches. Say the answer aloud
as well. A longer list, or \"show me all\", goes full screen.

## Frame first

For a lookup that takes a while, such as a connected service's mail, calendar or notes,
first render the card's frame: its title as a short loading line and no items yet. When the
data arrives, fill the same surface with `updateDataModel` and the same `surfaceId`, never a
new `createSurface`, which would draw the card again. Parts already on screen stay where
they are; only the new ones slide in. With the Top items recipe, the frame is the recipe
with `\"title\": \"Checking your email…\"` and `\"items\": []`; the fill is one
`updateDataModel` with `\"path\": \"/\"` and the whole data model: the real title and the
items. Every component of a surface must be reachable from `root`, so keep the frame's
components as the recipe has them.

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
`fit`: `cover` (default, fills the screen) or `contain`, for portrait pictures where cover
would crop heads.

```json
[{\"version\":\"1.0\",\"createSurface\":{\"surfaceId\":\"pandas\",
  \"catalogId\":\"urn:portos:echo:a2ui:catalog:v1\",\"dataModel\":{\"index\":0},
  \"components\":[{\"id\":\"root\",\"component\":\"Gallery\",\"index\":{\"@path\":\"/index\"},
    \"images\":[{\"url\":\"https://example.org/panda.jpg\",\"caption\":\"A red panda\",
      \"source\":\"https://example.org/pandas\"}]}]}}]
```

When the user says next, back, close or stop, call `screen_control` with `next`, `previous`
or `close`. A touch already moves the gallery; nothing comes back to you.

### Finding pictures

Search the web for pages about the subject, then take each page's `og:image` (or
`twitter:image`, or the first large `<img>`) as the picture and the page as its `source`.
Use only `https:` picture URLs that load directly as an image; skip logos, icons and
thumbnails smaller than about 600 px. Four to eight pictures are usually enough.

## Pictures in a list

Put an `Image` on a list's items only when the user asks for pictures or the results you
already have carry real image URLs (such as web.run `image_query`); never invent a URL, and
leave the picture out of an item that has none.

Every item with a picture has this one shape: a `Row` of the `Image` first, then a `Column`
of two `Text`s, the name (`strong`) and one short detail (`caption`, under 60 characters:
the kind, the distance, the price or the source). The screen draws it like a video app's
\"Up next\" list: the picture a 16:9 thumbnail at the left, the name and the detail beside it.
Never put the `Image` above its words, in a `Card` of its own or alone in a `Row`, and never
a paragraph under it. One item is exactly these five components, in a `List` template:

```json
{\"id\":\"pick\",\"component\":\"Button\",\"child\":\"pickRow\",
  \"action\":{\"event\":{\"name\":\"pick\",\"context\":{\"name\":{\"@path\":\"name\"}}}}},
{\"id\":\"pickRow\",\"component\":\"Row\",\"children\":[\"pickImage\",\"pickText\"]},
{\"id\":\"pickImage\",\"component\":\"Image\",\"url\":{\"@path\":\"image\"},
  \"description\":{\"@path\":\"name\"}},
{\"id\":\"pickText\",\"component\":\"Column\",\"children\":[\"pickName\",\"pickDetail\"]},
{\"id\":\"pickName\",\"component\":\"Text\",\"variant\":\"strong\",\"text\":{\"@path\":\"name\"}},
{\"id\":\"pickDetail\",\"component\":\"Text\",\"variant\":\"caption\",\"text\":{\"@path\":\"detail\"}}
```

A side list of two or more items with pictures fills the right side to the bottom and
scrolls, so keep it on the side however long. The whole surface:

```json
[{\"version\":\"1.0\",\"createSurface\":{\"surfaceId\":\"picks\",
  \"catalogId\":\"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json\",
  \"metadata\":{\"extensions\":{\"echo_placement\":\"side\"}},
  \"dataModel\":{\"title\":\"Lunch picks\",\"items\":[{\"name\":\"Noodle bar\",
    \"detail\":\"Noodles · 5 min walk\",\"image\":\"https://example.org/noodles.jpg\"}]},
  \"components\":[
    {\"id\":\"root\",\"component\":\"Column\",\"children\":[\"title\",\"items\"]},
    {\"id\":\"title\",\"component\":\"Text\",\"variant\":\"h3\",\"text\":{\"@path\":\"/title\"}},
    {\"id\":\"items\",\"component\":\"List\",\"children\":{\"path\":\"/items\",\"componentId\":\"pick\"}},
    {\"id\":\"pick\",\"component\":\"Button\",\"child\":\"pickRow\",
      \"action\":{\"event\":{\"name\":\"pick\",\"context\":{\"name\":{\"@path\":\"name\"}}}}},
    {\"id\":\"pickRow\",\"component\":\"Row\",\"children\":[\"pickImage\",\"pickText\"]},
    {\"id\":\"pickImage\",\"component\":\"Image\",\"url\":{\"@path\":\"image\"},
      \"description\":{\"@path\":\"name\"}},
    {\"id\":\"pickText\",\"component\":\"Column\",\"children\":[\"pickName\",\"pickDetail\"]},
    {\"id\":\"pickName\",\"component\":\"Text\",\"variant\":\"strong\",\"text\":{\"@path\":\"name\"}},
    {\"id\":\"pickDetail\",\"component\":\"Text\",\"variant\":\"caption\",
      \"text\":{\"@path\":\"detail\"}}]}}]
```

## WebVideo

For YouTube playback on this Echo use the requested watch URL's `v=` value, a `youtu.be`
link's last path segment, or the selected search result's video ID. Otherwise search by
title or topic with Port OS MCP. Call `endpoint_query` with
`{\"query\":{\"interfaces\":{\"has\":\"media-search\"}}}`. Choose YouTube, even if another provider
also offers search. Call `control` on its id with `media-search/search-media`,
`waitForResult` true, a new `idempotencyKey` and this payload.

```json
{\"query\":\"<title or topic>\",\"type\":\"video\",\"maxResults\":3}
```

Pick the best clear match from `results[].message.body.tracks[]` by `name` and channel
(`artists[].name`). If unclear ask which one. If none match, say so. Take the final segment
of its `id` (`m/youtube/video/video/<id>` or
`portos-media://portoperatingsystem.com/youtube/video/video/<id>`). Use only that raw ID
(1–32 letters A-Z or a-z, digits, hyphens or underscores). Never invent one. Replace
`synthetic01` below and pass the array as `screen_render`'s `messages`, skipping any list or
loading frame. For a requested offset add `start` in seconds.

```json
[{\"version\":\"1.0\",\"createSurface\":{\"surfaceId\":\"clip\",
  \"catalogId\":\"urn:portos:echo:a2ui:catalog:v1\",
  \"components\":[{\"id\":\"root\",\"component\":\"WebVideo\",\"provider\":\"youtube\",
    \"videoId\":\"synthetic01\",\"autoplay\":true}]}}]
```

After rendering say you are opening the video. Only a playing state confirms playback.
The video pauses while the user talks and resumes once the
Echo has answered. It plays once: when it ends, the screen closes a few seconds later.
`screen_control` `pause` and `play` control it, and `close` stops it. If the owner of the video refused embedding,
the screen says so and you receive an `EMBED_REFUSED` note: tell the user and offer another
video. For a direct video file use the basic `Video`.
";

/// One worked recipe per kind of connected-service content (MCP connections
/// Task 15). The render-snapshot suite renders these JSON blocks as written,
/// with its synthetic fixtures in the data model, and runs the look check on
/// them (`web/screen/tests/render-snapshots/connections.test.mjs`).
pub(crate) const RECIPES: &str = r#"
## Showing a connected service's content

Emails, pages and calendars from a connected service use the basic catalog with these
recipes. Fill the data model with plain text: the service's words, never HTML, and never a
picture URL taken from the content. Keep the useful part first: the sender and subject, the
event's time and title.

- Text in a `Row` stays on one line and ends in "…" when it is too long; text in a `Column`
  wraps. So a line that must not wrap is a `Row`, even of one `Text`.
- Body text is a plain `Text`. `caption` is for small labels such as times and counts,
  `strong` marks something new (an unread email), and `h1` and `h2` are headings.
- A long surface scrolls by touch, and `screen_control` `scroll_down` and `scroll_up` move it
  one screen when the user asks.

### Top items

A short list on the side: three to five tiles, each a `Card` with an icon, a bold title
(up to two lines with three tiles or fewer, one in a longer list, then "…"), and one
quieter line such as the sender, the time or the place. `title` names the list ("Top emails", "Today", "To do"). Keep each title
short, a subject or an event's name; no body text and no previews.

A named `Icon` draws as an outline (`mail`, `event`, `calendarToday`, `locationOn`, `person`
and the like); a name the screen has none for draws nothing. The tile's icon says what the item
is: mail is the path below; for events use the name `event`, for places `locationOn`. Never put a
check mark on a list row or a card: it reads as done. Use a picture, a meaningful icon, or none.

```json
[{"version":"1.0","createSurface":{"surfaceId":"top",
  "catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
  "metadata":{"extensions":{"echo_placement":"side"}},
  "dataModel":{"title":"Top emails",
    "items":[{"title":"Haircut booking","detail":"Salon · 9:41 AM"},
      {"title":"Yoga lessons","detail":"Studio · Yesterday"},
      {"title":"Gym membership","detail":"Front desk · Mon"}]},
  "components":[
    {"id":"root","component":"Column","children":["title","items"]},
    {"id":"title","component":"Text","variant":"h3","text":{"@path":"/title"}},
    {"id":"items","component":"List","children":{"path":"/items","componentId":"tile"}},
    {"id":"tile","component":"Card","child":"tileRow"},
    {"id":"tileRow","component":"Row","align":"center","children":["tileIcon","tileText"]},
    {"id":"tileIcon","component":"Icon","name":{"svgPath":"M20 4H4c-1.1 0-1.99.9-1.99 2L2 18c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2zm0 4l-8 5-8-5V6l8 5 8-5v2z"}},
    {"id":"tileText","component":"Column","weight":1,"children":["tileTop","tileBottom"]},
    {"id":"tileTop","component":"Row","children":["tileTitle"]},
    {"id":"tileTitle","component":"Text","variant":"strong","weight":1,"text":{"@path":"title"}},
    {"id":"tileBottom","component":"Row","children":["tileDetail"]},
    {"id":"tileDetail","component":"Text","variant":"caption","weight":1,"text":{"@path":"detail"}}]}}]
```

### Email list

The whole mailbox, on the whole screen.

Unread emails go in `unread`, newest first, then the rest in `read`. `title` names the
mailbox and `summary` counts them ("3 unread", "No new email"). Leave the snippet out:
the user asks for one email to read it.

```json
[{"version":"1.0","createSurface":{"surfaceId":"mail",
  "catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
  "metadata":{"extensions":{"echo_placement":"full"}},
  "dataModel":{"title":"Inbox","summary":"1 unread",
    "unread":[{"from":"Sam Rivera","time":"9:41 AM","subject":"Lunch on Friday?"}],
    "read":[{"from":"Garden club","time":"Mon","subject":"Spring planting notes"}]},
  "components":[
    {"id":"root","component":"Column","children":["head","unread","read"]},
    {"id":"head","component":"Row","align":"center","children":["title","summary"]},
    {"id":"title","component":"Text","variant":"h2","weight":1,"text":{"@path":"/title"}},
    {"id":"summary","component":"Text","variant":"caption","text":{"@path":"/summary"}},
    {"id":"unread","component":"List","children":{"path":"/unread","componentId":"new"}},
    {"id":"new","component":"Column","children":["newTop","newLine","newRule"]},
    {"id":"newTop","component":"Row","align":"center","children":["newFrom","newTime"]},
    {"id":"newFrom","component":"Text","variant":"strong","weight":1,"text":{"@path":"from"}},
    {"id":"newTime","component":"Text","variant":"caption","text":{"@path":"time"}},
    {"id":"newLine","component":"Row","children":["newSubject"]},
    {"id":"newSubject","component":"Text","weight":1,"text":{"@path":"subject"}},
    {"id":"newRule","component":"Divider"},
    {"id":"read","component":"List","children":{"path":"/read","componentId":"old"}},
    {"id":"old","component":"Column","children":["oldTop","oldLine","oldRule"]},
    {"id":"oldTop","component":"Row","align":"center","children":["oldFrom","oldTime"]},
    {"id":"oldFrom","component":"Text","weight":1,"text":{"@path":"from"}},
    {"id":"oldTime","component":"Text","variant":"caption","text":{"@path":"time"}},
    {"id":"oldLine","component":"Row","children":["oldSubject"]},
    {"id":"oldSubject","component":"Text","weight":1,"text":{"@path":"subject"}},
    {"id":"oldRule","component":"Divider"}]}}]
```

### One email

The body is the plain text the bridge gives for the email, one entry per paragraph.

```json
[{"version":"1.0","createSurface":{"surfaceId":"email",
  "catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
  "metadata":{"extensions":{"echo_placement":"full"}},
  "dataModel":{"subject":"Lunch on Friday?","from":"Sam Rivera","time":"9:41 AM",
    "paragraphs":[{"text":"Are you free for lunch on Friday?"},{"text":"Sam"}]},
  "components":[
    {"id":"root","component":"Column","children":["subject","meta","rule","body"]},
    {"id":"subject","component":"Text","variant":"h2","text":{"@path":"/subject"}},
    {"id":"meta","component":"Row","align":"center","children":["from","time"]},
    {"id":"from","component":"Text","variant":"strong","weight":1,"text":{"@path":"/from"}},
    {"id":"time","component":"Text","variant":"caption","text":{"@path":"/time"}},
    {"id":"rule","component":"Divider"},
    {"id":"body","component":"Column","children":{"path":"/paragraphs","componentId":"paragraph"}},
    {"id":"paragraph","component":"Text","text":{"@path":"text"}}]}}]
```

### A page

Each block of the page is one component, in order. The page's title and first-level headings
are `h1`, second-level headings `h2`, and third-level headings `strong`. A paragraph is a
`Text`. Bulleted items are `Text`s starting with "• " in a `List`; a nested item goes in a
`List` inside that one. A picture the user asked for is an `Image` with the page's own
`https:` URL and `fit` `contain`. For a long page, show the first forty blocks and say so.

```json
[{"version":"1.0","createSurface":{"surfaceId":"page",
  "catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
  "metadata":{"extensions":{"echo_placement":"full"}},
  "components":[
    {"id":"root","component":"Column","children":["b1","b2","b3","b4","b5"]},
    {"id":"b1","component":"Text","variant":"h1","text":"Trip plan"},
    {"id":"b2","component":"Text","text":"We leave on Saturday morning."},
    {"id":"b3","component":"Text","variant":"h2","text":"Packing"},
    {"id":"b4","component":"List","children":["b4a","b4b"]},
    {"id":"b4a","component":"Text","text":"• Rain jackets"},
    {"id":"b4b","component":"List","children":["b4c"]},
    {"id":"b4c","component":"Text","text":"• One for each of us"},
    {"id":"b5","component":"Image","url":"https://example.org/map.png","fit":"contain",
      "description":"Route map"}]}}]
```

### Agenda

One row per event in start order, overlapping ones too. `time` is the start, `detail` the
length and place, and for an event that overlaps the one before it, "overlaps" and that
event's title. `summary` counts the events ("4 events", "Nothing planned").

```json
[{"version":"1.0","createSurface":{"surfaceId":"agenda",
  "catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
  "metadata":{"extensions":{"echo_placement":"full"}},
  "dataModel":{"title":"Thursday 3 December","summary":"1 event",
    "events":[{"time":"9:00 AM","title":"Team sync","detail":"30 min · Room 2"}]},
  "components":[
    {"id":"root","component":"Column","children":["head","events"]},
    {"id":"head","component":"Row","align":"center","children":["title","summary"]},
    {"id":"title","component":"Text","variant":"h2","weight":1,"text":{"@path":"/title"}},
    {"id":"summary","component":"Text","variant":"caption","text":{"@path":"/summary"}},
    {"id":"events","component":"List","children":{"path":"/events","componentId":"event"}},
    {"id":"event","component":"Column","children":["eventRow","eventRule"]},
    {"id":"eventRow","component":"Row","children":["eventTime","eventWhat"]},
    {"id":"eventTime","component":"Text","weight":1,"text":{"@path":"time"}},
    {"id":"eventWhat","component":"Column","weight":4,"children":["eventLine","eventMore"]},
    {"id":"eventLine","component":"Row","children":["eventTitle"]},
    {"id":"eventTitle","component":"Text","variant":"strong","weight":1,"text":{"@path":"title"}},
    {"id":"eventMore","component":"Row","children":["eventDetail"]},
    {"id":"eventDetail","component":"Text","variant":"caption","weight":1,"text":{"@path":"detail"}},
    {"id":"eventRule","component":"Divider"}]}}]
```
"#;

const MAP: &str = "
## Map

A Google map. Call `maps_route` first for directions: it returns `route`, `summary` and
`markers` ready for the `Map`; copy them as given. Without an origin the route starts at home.

```json
{\"id\":\"root\",\"component\":\"Map\",\"route\":{\"polyline\":\"<from maps_route>\",\"mode\":\"drive\"},
 \"summary\":{\"duration\":\"25 min\",\"distance\":\"18 km\",\"arriveBy\":\"<from maps_route>\"},
 \"markers\":[{\"position\":{\"lat\":52.52,\"lng\":13.40},\"label\":\"Start\"}]}
```

For a place without a route, give `center`, `zoom` (1 to 20) and a marker. A map always takes
the whole screen.
";

const CAMERA: &str = "
## CameraStream

A camera's live view, for a user who asks to watch one. Find the camera with `endpoint_query`:
its endpoint accepts `rtc-session/initiate-session-with-offer`. Give its endpoint id as given and
a short label.

```json
{\"id\":\"root\",\"component\":\"CameraStream\",\"endpoint\":\"<endpoint id>\",\"label\":\"Front door\"}
```

A live view takes the whole screen; show one camera at a time. To look at what it shows, call
`screen_camera_frame` (no arguments): it returns the newest frame. While the live view is open
that is the only way to look: never `snapshot/get-snapshot` that endpoint then. Snapshot it only
when no live view of it is open.
";

impl A2ui {
    /// The skill for this call: it names `Map` only while a Maps key is
    /// configured, and `CameraStream` only while the screen serves live views.
    #[must_use]
    pub fn skill(&self) -> ScreenSkill {
        let maps = self.maps_offered();
        let camera = self.camera_offered();
        let mut parts = String::from("layout, Gallery, YouTube search and WebVideo");
        if maps {
            parts.push_str(", Map");
        }
        if camera {
            parts.push_str(", CameraStream (a camera's live view)");
        }
        let description = format!(
            "How to use the Echo's screen: {parts}, finding pictures, pictures in a list, and recipes for emails, pages and calendars. Read before the first screen_render."
        );
        let mut body = String::from(SCREEN);
        body.push_str(RECIPES);
        if maps {
            body.push_str(MAP);
        }
        if camera {
            body.push_str(CAMERA);
        }
        ScreenSkill {
            name: NAME,
            description,
            body,
            runner: String::new(),
            voice: String::new(),
        }
    }

    /// The skill with this call's screen rules and what the screen shows as
    /// the call starts, with a shown live view's notes.
    pub async fn call_skill(&self) -> ScreenSkill {
        let now = self.screen_now().await;
        let (runner, voice) = match self.camera_shown().await {
            Some(shown) => (
                format!(" {}", super::camera_stream::runner_note(&shown)),
                format!(" {}", super::camera_stream::voice_note(&shown)),
            ),
            None => (String::new(), String::new()),
        };
        ScreenSkill {
            runner: format!("\n\n{RUNNER_RULE}\nScreen at call start: {now}.{runner}"),
            voice: format!("\n\n{VOICE_RULE}\nScreen at call start: {now}.{voice}"),
            ..self.skill()
        }
    }

    /// What the screen shows now, as `describe` says it.
    pub async fn screen_now(&self) -> String {
        let store = self.inner.store.lock().await;
        let surface = store.open();
        match self.active_audio() {
            Some(state) if surface.is_none() => format!("native audio ({state})"),
            Some(state) => format!("{} and native audio ({state})", describe(surface)),
            None => describe(surface),
        }
    }
}
