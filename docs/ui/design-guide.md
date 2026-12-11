# UI design guide

This guide records the visual language and interaction contracts first built in the Slint frontend. The GPUI app keeps the tokens, palettes and interaction rules; Slint-specific implementation notes below are historical. See the [GPUI overview](../gpui/README.md) for the current layout.

## A late-night hi-fi listening room

Use low-glare blue-slate surfaces, warm paper-white text, and restrained brass.
Brass identifies the active route, focused controls, liked tracks, and playback.
Keep content and album art prominent. Use sentence case and the system font;
do not bundle fonts, add network assets, or introduce ambient animation.

`crates/app/ui/theme.slint` exposes the visual tokens as `Theme` output properties.
Its `Appearance` input global receives the resolved Rust palette and density;
standalone previews have identical defaults. Settings exposes the live controls below.

### Appearance tokens

Settings persist an optional `[appearance]` TOML table with `theme = "midnight"`,
`accent = "steel"`, `density = "comfortable"`, `radius = "default"`,
`text_scale = 100`, `accent_source = "fixed"`, and
`motion = "system"` by default. A `sidebar` key written by older versions is
ignored (and dropped on the next save): the sidebar is always the compact rail.
Missing fields use defaults. Unknown keys are ignored, and invalid IDs or TOML value types fall back
per field without quarantining audio settings or pins. An invalid whole block
also defaults. Syntactically invalid TOML retains the existing bad-file handling.
Themes appear as Obsidian, Graphite and Midnight. All semantic colours come from
one Rust table in `src/appearance.rs`; Obsidian retains its original values.
Midnight with Steel is the default.

| Token | Obsidian | Graphite | Midnight |
| --- | --- | --- | --- |
| background | #12151C | #141414 | #0B0F1A |
| surface | #181C25 | #1B1B1C | #111628 |
| elevated | #20252F | #232325 | #181E33 |
| hover | #272D39 | #2B2B2E | #20273F |
| pressed | #2D3442 | #323236 | #272F4A |
| selected | #2E3544 | #34343A | #29324F |
| border | #2A303C | #2E2E32 | #252D47 |
| text | #ECE7DD | #EDEAE4 | #E6E8F2 |
| text-muted | #A0A5B1 | #A6A4A0 | #9DA3BD |
| text-faint | #6D7382 | #75736F | #6A718E |
| text-disabled | #4C5260 | #52514E | #4A5069 |
| danger | #E5675B | #E5675B | #EF7070 |
| unplayed | #3C4351 | #434348 | #3A4468 |

`unplayed` fills the unplayed bars of the level-bar seek strip. It is
decorative (the elapsed and total times carry the value) and sits between
`border` and `text-faint` in every theme.

Scrim and shadow are shared with Obsidian. Every theme passes text contrast of
7:1 on background/surface/elevated, muted text 4.5:1 on those surfaces, faint
text 3:1 on background/surface, and danger 4.5:1 on background. Every theme and
accent combination retains the focus and on-accent checks below.

Corner radii (sm/md/lg) are Subtle 2/4/6 px, Default 4/8/12 px, and Round
6/12/16 px. Circular artwork, swatches and the play button remain circular.
Text scale is 90, 100, 110 or 120 percent, multiplying all seven font-size tokens
and the window default used by stock Settings widgets. Numeric inputs within
85-125 snap to the nearest supported value (ties downward); other values or
wrong TOML types use 100. Invalid radius values default independently.

The sidebar is always a 72 px icon rail with no title or logo header. Items
keep accessible names, keyboard actions and selected/hover/focus treatments;
hovering an item shows its name in a small `elevated` label beside the rail
(drawn by the window above the page; decorative, not in the accessibility tree).
Pinned playlists use 32 px artwork tiles. The pin list scrolls on the shared
wheel controller and reveals keyboard focus; Settings remains at the bottom even
with 50 pins. Content, search and toast follow the sidebar token; menus remain
clamped to the window. `Appearance.rail` remains only as an inert legacy flag.

| Accent ID | Colour |
| --- | --- |
| `steel` | `#8EA6D9` |
| `brass` | `#E0A84F` |
| `sage` | `#8FBF8A` |
| `teal` | `#4FB8C4` |
| `iris` | `#9A8CF0` |
| `rose` | `#E58AA5` |

Custom accents accept exactly `#RRGGBB`, case-insensitively, and save lowercase.
Unknown presets and other hex formats use steel. Rust derives nominal hover by adding
RGB `(10, 17, 23)` and focus by adding `(18, 28, 30)`, saturating each channel
at 255. Brass thus retains `#EAB966` hover and `#F2C46D` focus exactly; steel
resolves to `#98B7F0` hover and `#A0C2F7` focus.
`on-accent` selects whichever of dark `#1A1408` and the theme's light `text`
has greater WCAG relative-luminance contrast against the accent. Custom accents
are rendered with adjusted rest and hover fills when needed to keep text contrast
at least 4.5:1, and a lighter focus ring with at least 3:1 contrast on background,
surface, elevated and hover fills (falling back to the theme text colour if needed).
These rendering adjustments leave the stored custom colour untouched.

| Token | Comfortable | Compact |
| --- | --- | --- |
| `row-height` | 48 px | 40 px |
| `thumb-small` | 36 px | 32 px |
| `card-width` | 152 px | 136 px |
| `card-height` (derived) | 200 px | 184 px |
| `control-height`, `icon-button-size` | 36 px | 32 px |
| `shelf-gap` (between shelves) | 24 px | 16 px |
| `header-height` / `header-art-size` | 176 / 144 px | 176 / 144 px |

Density does not change text sizes. The 40 px primary play target, page insets,
shelf-heading spacing, menu width, and shadow geometry stay fixed. Above 100%
text scale, title/caption line boxes gain token-derived minimum heights (24/21 px
at 120%). Rows reserve another 4 px for the top/bottom focus ring, so compact rows
grow from 40 to 49 px and comfortable rows from 48 to 49 px at 120%; cards gain the
extra line space. Default line boxes, row/card outer bounds and artwork sizes are
unchanged; the card copy inset is described below. Header title boxes also grow from their text
token, with matching extra header height above 100%. This bounds clipping without
reducing
font scale or changing icon/control/artwork sizes. The responsive
title/description/action layout remains in use. Page and queue virtualization,
card grid geometry, and suggestion scroll math derive from the same tokens;
the 600 px pagination prefetch threshold remains a behavioral constant.

Appearance commands emit one resolved update and use the existing debounced
atomic settings save. The binder sets globals without replacing page, queue,
or suggestion models. `Appearance.theme-id`, `accent-id`, `compact`,
`radius-step` and `text-scale` expose
the applied choices for the Settings controls. Menus, queue, toast and dialogs inherit live palette
changes. Startup applies appearance alongside volume/normalization after the
off-thread config load; a brief default-colour first frame is possible. Reset
changes only appearance. The geometry documented below is comfortable density.

### Settings categories

Settings shows one category at a time: Account, Appearance, Playback & Audio,
Audio Studio, Shortcuts, Integrations (including DJ prompts), History & Library,
Extensions and About (version). From a 640 px page width
(`settings-nav-breakpoint`) the categories form a 184 px (`settings-nav-width`)
column under the page title; narrower pages (for example 900 px with the queue
open) show them as a horizontally scrolling row under the title. Categories are
`tab` items with the selected one marked by an accent bar or underline. The list
is a single Tab stop (the selected category); Up/Down or Left/Right select the
neighbouring category, Home/End the first or last, and focus follows the
selection. The content pane is the matching tab panel and scrolls on the shared
`WheelArea` path, starting at the top whenever the category changes. The window remembers
the selected category while the app runs. Stats → Settings selects History &
Library and focuses the listening-history switch; a pending extension
confirmation selects Extensions, and Escape still cancels it.

### Settings › Appearance

Content is left-aligned; controls stop at 720 px. At 1100 px of available
content-pane width the 320 px preview sits beside the controls, otherwise below.
Column widths are computed inside the viewport; they never cap the window size.
Fields and long account/normalization labels fit the 280 px content column left
by a 900 px window with its queue open. Focus reveals controls while scrolling;
clipped text fields are revealed before receiving focus.

Theme choices come from the Rust theme table (Obsidian, Graphite, Midnight). Accent
swatches are Steel, Brass, Sage, Teal, Iris and Rose, with their exact resolved colours
and on-accent foregrounds. The swatches form a left-aligned group with `s4` gaps.
Each 32 px circle has a visible name. Selection uses
a 2 px paper-white ring, a 2 px gap and a check; keyboard focus uses the separate
2 px `focus` outline around the whole option. Tab visits each choice; Enter/Space
selects, and Left/Right moves between swatches. Choices and density segments
expose `accessible-checked`. Theme and Density use compact left-aligned tracks
with `surface` fill, a 1 px `border` and `radius-md`; label-sized segments have a
120 px target, shrinking theme/radius/text-size segments to fit narrow
columns. Selected segments use selected fill and weight 600. Arrow focus
stays synchronized when an option is revisited through Tab or pointer input.

The Custom colour field shows the format placeholder `#RRGGBB` and accepts strict
case-insensitive `#RRGGBB` on Enter or
Apply. Invalid input stays local and shows “Use a colour like #E0A84F” in `danger`.
External custom changes update the field and resolved-colour chip and clear
preset selection. Comfortable/Compact and the quiet Restore appearance defaults
button use the existing appearance callbacks; reset restores all seven appearance
settings (theme, accent, accent source, density, corner radius, text size and
motion) and leaves account/audio alone. After Density, Corner radius, Text size
and Motion use the same tracked segments and keyboard pattern. The quiet Use
theme defaults button adjacent to the theme track (below it to fit narrow pages)
restores brass/default/100 and fixed accent source, retaining theme, density and motion, with one debounced save.
Audio device, volume and normalization retain their stock fluent-dark controls.

The surface preview contains the actual selected Home nav item, a placeholder
TrackRow, a current row with the accent leading bar, primary Play and secondary
Shuffle buttons, and a 40% TrackSlider. It follows live palette, density, radius
and text-scale tokens; its nav item shows its label inline.
Its components opt out of input, focus, image/menu callbacks and accessible control
roles and actions; the panel has a descriptive text role. This opt-out does not change normal
navigation, rows, buttons or player sliders. Native DPI/UIA, playback, restart
persistence and live account behaviour need manual checks.

### Accent from artwork

Accent source offers Fixed colour (the default) and From artwork beneath the
swatches. Artwork mode keeps the saved preset or custom colour as its fallback;
swatches remain usable. Both appearance reset actions restore Fixed colour.
The preview follows the live accent. Artwork changes only accent, accent-hover,
on-accent and focus; the selected theme and geometry remain unchanged.

Extraction runs on the existing runtime from the now-playing decoded thumbnail,
without another fetch. A grid samples at most 4096 pixels and ignores transparent,
neutral, very dark and very light pixels. Saturation-weighted hue bins need at
least 3% qualifying samples; the winning colour is restrained to saturation at
most 0.65 and lightness 0.55–0.72, then passes through the custom-colour contrast
resolver. A 128-entry cache keyed by URL and requested pixel size includes
negative results, so a small decode cannot hide detail in a larger one. Startup
settings and later appearance updates recover unresolved artwork on the runtime,
using the accent cache first and otherwise the same `Images` cache request and
thumbnail size as the player. Competing completions apply the result once.
Window DPI changes debounce for 75 ms, then use the ordinary now-image request
at the new display size to refresh both artwork and its accent. Track and DPI
changes retain the previous accent until the current URL and size's result is
known; missing or unusable art uses the saved fallback, and stale URL or size
results are ignored. Theme changes re-resolve the current derived colour.
Accent changes apply immediately, with their matching foreground and focus colours.

For live diagnosis, enable
`YTM_LOG=info,ytm_app::ui::bind=debug,ytm_app_runtime::artwork_accent=debug`
before launching. Debug events report image availability and dimensions, cache
hits, computed Some/None results, application, stale/mode skips, DPI re-requests
and fallback; they contain no artwork URLs or track identifiers. The default
info filter does not record these diagnostics.

## Now Playing view

The compact player's artwork and adjacent chevron-up button open an in-window
Now Playing overlay. Both expose “Open Now Playing” and are disabled without a
loaded track. The overlay covers the page, its top bar and the player bar,
using the full window height; the sidebar and queue remain usable. Pages stay mounted, preserving their scroll and
navigation history. Covered controls are hidden while open, so keyboard traversal
cannot focus them. The overlay sits below suggestions, toast, menus and dialogs.

The top-left chevron-down or Escape closes it.
Escape first belongs to any open suggestion list, menu or dialog. Navigation
closes the view before dispatching the existing action. Opening focuses play/pause;
closing shows the player bar again and returns focus to its opening control, or the main shortcut scope if the
track has cleared. Clearing playback closes the view automatically, preserving
focus when a context menu or dialog is open.

At 880 px of page width, artwork sits beside the metadata and controls. Its
square size is bounded by 420 px, 45% of the page width and page height minus
200 px. Below that width, the view stacks and centres its content, fitting the
remaining height with artwork at least 160 px. The collapse button sits beside
the artwork in the narrow layout. The title uses the header typography in a
two-line wrapping/eliding box; artist and optional album each elide on one line.
Theme, text scale, radius, density and artwork-derived accent remain live.
The background is the theme canvas with a single static radial accent glow at
8% centre alpha, fading fully transparent before its bounds; missing art uses the
scaled list-music placeholder.

Transport, like and queue controls dispatch the same callbacks as the compact
player. Both TrackSliders bind the same position and feed the compact player's
single 400 ms seek controller, including held-pointer and cancellation recovery.
Because the bar is hidden, the view also has the Mini player button and a
compact volume slider bound to the same volume. Toasts and suggestions drop
their player-bar offset while it is open. Opening and closing dispatch no playback action.

Large art uses the current artwork URL through the existing Images loader/cache,
at the displayed logical size times display scale, capped at 544 physical pixels.
Pending requests are deduplicated by current URL and size. The small thumbnail
remains visible until the large image arrives; URL/size guards reject stale
completions. Current art can finish and remain cached while the view is closed.
Track, layout-size and debounced DPI changes request the appropriate size while
open. Large art is display-only and does not change accent extraction or its cache.
No new API, player or lyrics pipeline is involved.

Software-window tests cover input, focus, ordering, scroll preservation, shared
seeks, sized artwork and layout bounds. Native 175% DPI and live playback need
manual checks.

## Colour tokens

| Token | Value | Use |
| --- | --- | --- |
| `background` | `#12151C` | Window and page canvas |
| `surface` | `#181C25` | Sidebar, player, queue, quiet banner and disabled fills |
| `elevated` | `#20252F` | Dialogs, suggestions, thumbnail placeholders and secondary buttons |
| `hover` | `#272D39` | Hovered interactive surfaces |
| `pressed` | `#2D3442` | Pointer or keyboard press |
| `selected` | `#2E3544` | Current route and queue row |
| `border` | `#2A303C` | Sparse hairline separators; available for future consumers |
| `text` | `#ECE7DD` | Primary text |
| `text-muted` | `#A0A5B1` | Secondary text and metadata |
| `text-faint` | `#6D7382` | Optional tertiary metadata, at least 12 px; never essential body text |
| `text-disabled` | `#4C5260` | Disabled control labels |
| `accent` | `#E0A84F` | Brass active/liked state and primary action fill |
| `accent-hover` | `#EAB966` | Hovered primary action fill |
| `on-accent` | `#1A1408` | Text on brass fills |
| `focus` | `#F2C46D` | Keyboard focus ring |
| `danger` | `#E5675B` | Error and signed-out banner text |
| `scrim` | `#000000a0` | Modal backdrop compositing |
| `transparent` | `#00000000` | Unfilled interaction surfaces |

WCAG relative-luminance calculations for these exact sRGB values give `text`
14.82:1 on `background` and 13.84:1 on `surface`; `text-muted` gives 7.40:1
and 6.91:1 respectively. Both clear the 4.5:1 AA body-text threshold.
`danger` on `surface` is 5.21:1. Faint and disabled colours are not substitutes
for readable primary or secondary text. Keep dark mode explicit; the window
sets `Palette.color-scheme = ColorScheme.dark` for the stock controls.

## Typography

`font-family` is `Segoe UI Variable Text`. Slint uses its platform font fallback
when that family is unavailable. The window's default font family and size use
tokens; unqualified text inherits the body size.

| Size token | Weight token | Value | Use |
| --- | --- | --- | --- |
| `caption-size` | `caption-weight` | 12 px / 400 | Durations, compact subtitles, version |
| `meta-size` | `meta-weight` | 13 px / 400 | Category chips |
| `body-size` | `body-weight` | 14 px / 400 | General text and buttons |
| `row-title-size` | `row-title-weight` | 14 px / 500 | Track and queue titles |
| `section-title-size` | `section-title-weight` | 18 px / 600 | Section, queue and dialog titles |
| `page-title-size` | `page-title-weight` | 28 px / 600 | Settings/page title |
| `header-title-size` | `header-title-weight` | 32 px / 700 | Collection header title |

## Spacing, radii and density

| Token | Value | Use |
| --- | --- | --- |
| `s1` | 4 px | Half-step, tight header spacing and small insets |
| `s2` | 8 px | Standard control gaps |
| `s3` | 12 px | Sidebar/queue padding and row content gaps |
| `s4` | 16 px | Page/row insets and dialog padding |
| `s5` | 24 px | Settings padding, header gap, total button label inset |
| `s6` | 32 px | Quiet heading space and total toast inset |
| `radius-sm` | 4 px | Row thumbnails |
| `radius-md` | 8 px | Buttons, cards, inputs and interaction surfaces |
| `radius-lg` | 12 px | Dialogs |
| `focus-width` | 2 px | Focus ring, drawn inside bounds above content |
| `border-width` | 1 px | Hairline separator width; available for future consumers |
| `control-height` | 36 px | Text buttons, query choices, chips and decorated fields |
| `icon-button-size` | 36 px | Navigation and player icon hit box |
| `play-button-size` | 40 px | Primary play hit box |
| `row-height` | 48 px | Track and queue row |
| `thumb-small` | 36 px | Row artwork |
| `card-width` | 152 px | Card and square artwork width |
| `card-height` | 200 px | Square art, two fixed text lines and gaps |
| `header-height` | 176 px | Collection header |
| `header-art-size` | 144 px | Collection artwork |
| `sidebar-width` | 72 px rail | Main navigation |
| `topbar-height` | 52 px | Navigation/search bar |
| `player-height` | 72 px | Persistent player |
| `queue-width` | 340 px | Queue panel |

Artists stay circular using half the artwork width. Header copy uses `s2`
gaps and bounded detail so it fits beside 144 px art; long text still elides.
Preserve virtualization
and request thumbnails only at the existing initialization points. The binder
continues requesting its existing, slightly larger image sizes.

## Secondary layout tokens

These preserve the existing layout where the direction did not specify a new
size. They are semantic names, not a collection of generic numeric aliases.

| Token | Value | Use |
| --- | --- | --- |
| `window-width` | 1280 px | Preferred window width |
| `window-height` | 800 px | Preferred window height |
| `window-min-width` | 900 px | Minimum window width |
| `window-min-height` | 600 px | Minimum window height |
| `nav-height` | 40 px | Sidebar and playlist choices |
| `banner-height` | 40 px | Visible notice |
| `section-height` | 48 px | Section heading area |
| `status-height` | 64 px | Page status row |
| `duration-width` | 56 px | Fixed, right-aligned track duration column |
| `now-art-size` | 56 px | Player artwork |
| `volume-width` | 100 px | Player volume slider |
| `slider-track-height` | 4 px | Player rails, rounded to half their height |
| `slider-thumb-size` | 12 px | Slider thumb, visible on hover, drag and focus |
| `slider-hit-height` | 24 px | Minimum slider pointer target height |
| `player-time-width` | 52 px | Stable player time columns, including hour-long tracks |
| `search-width` | 640 px | Maximum search field width; suggestions follow actual field width |
| `suggestion-max-height` | 400 px | Suggestions height cap |
| `settings-input-width` | 420 px | Cookies path field |
| `settings-control-width` | 360 px | Device chooser and settings volume |
| `dialog-width` | 420 px | Modal width |
| `playlist-dialog-height` | 480 px | Playlist chooser height |
| `message-dialog-height` | 180 px | Message/duplicate dialog height |
| `header-detail-height` | 32 px | Two caption lines within the compact header |
| `toast-height` | 40 px | Toast body |
| `toast-gap` | 56 px | Toast offset above the player |
| `scroll-duration` | 120 ms | Existing scroll easing and settling timer |

Zero geometry, percentages, proportional calculations, the 600 px near-end
prefetch threshold, and the 400 ms seeking timer are structural/behavioral
constants, not visual theme values. Keep their meaning unchanged.

## Interaction rules and reusable controls

`components/interaction-surface.slint` draws rest, selected, hover, pressed and
disabled fills plus an overlaid 2 px focus ring. It owns a keyboard `FocusScope`
but no pointer handler: each caller retains its existing click, double-click,
right-click and menu coordinates. `components/button.slint` adds token-drawn
text and the normal enabled/clicked contract for repeated text actions.

Tab focus is visible; Enter activates the focused app-owned control. Text Buttons,
Back/Forward IconButtons and queue Clear also accept Space. Other IconButtons,
sidebar navigation items, chips, focused suggestion query choices, track rows
(including queue and suggestion rows) and cards pass Space to global play/pause.
Shared surfaces keep the original contract: Space propagates by default, with
explicit activation exceptions for Button, Back/Forward and queue Clear.
Text fields consume Space as text. Disabled text buttons reject pointer/keyboard
actions and use `text-disabled` on `surface`; focus and pressed feedback do not
appear disabled. Primary buttons use dark text on brass, switching to light text
on the slate pressed fill; both colours switch in the same frame. Card text has
an `s1` inset on the sides and bottom to clear the focus ring, using half of the
existing art/text gap for the bottom inset without changing card or artwork size.
Track and queue rows retain their horizontal inset and reserve vertical clearance
for the ring when text is enlarged. Selected navigation stays identifiable through brass
text even while hovered. Do not replace the focus ring with a colour-only label.

Use the motion vocabulary below. Keep seek timing independent of decorative motion.

### Stock-widget exception

The controller explicitly exempts stock Slint `LineEdit`, the Settings `Slider`, `ComboBox`,
`Switch`, any remaining std `Button`, and `ListView` scrollbars.
They retain fluent-dark styling and native
interaction/focus feedback. Do not fork widget internals. Where exposed, public
`has-focus` hooks can decorate an app-owned container: the cookies path and new
playlist fields have token focus rings. The search field keeps stock decoration
under the explicit follow-up below.

- Player-bar sliders use `TrackSlider`; the Settings volume slider in
  `chrome.slint` remains stock fluent-dark.
- The search field retains stock fluent-dark decoration.
- Menus use the app-drawn overlay described below.

The no-colour-literals check applies to app-owned components; stock widget
source is outside this repository. Menus use app-owned tokens.

## Adding or changing a token

Reuse the token with the matching meaning first. If a new visual role is needed,
add a commented `out property` in `theme.slint`, choose a Slint kebab-case name,
document its value and intended use here, then bind the consumers. Do not add
screen-local colour, padding, type-size or radius literals. Recheck contrast for
colour changes, compile without Slint warnings, and run the headless control,
scrolling and menu tests. Live Windows visual review remains a separate check;
software rendering does not prove DPI, real font fallback or native focus order.

## Content density

Cards are 152 px wide and 200 px tall: 152 px square art, `s2` (8 px) below
the art, a 20 px title line, a 4 px text gap and a 16 px subtitle line. Fixed
line boxes prevent the layout from spreading the title and subtitle apart.
Both lines elide without wrapping, using body 14 px and caption 12 px type.
Card art uses `radius-md` (8 px); the existing `round` flag makes artist art
circular. Cards use a restrained elevated hover backdrop and retain the shared
overlaid focus ring.
There is no play overlay because the card exposes only generic activation.

Shelf headings use section title 18 px and a transparent, muted 32 px "See all"
text button. Hover, press and focus brighten the label using the shared control
states. The heading occupies 40 px including `s2` below it. A heading that
follows another section (cards or track rows) starts with a 1 px `border`
divider and `section-divider-gap` (12 px) of space. A card shelf reserves
`s5` (24 px) after its cards before the next shelf; a heading after track rows
reserves the same gap above it.

Card shelves are wrapping grids, not horizontal carousels. The grid spans from
`s4` to `page-inset-end` (the larger of `s4` and the 14 px list
`scrollbar-gutter`) and clips there, so cards never paint under the scrollbar.
The column count is the nearest whole number of `card-width` columns with
`card-gap` (16 px) between them, so artwork grows or shrinks slightly (about
140-155 px at common window sizes) to fill the width exactly, while the copy
lines keep their fixed heights. A shelf whose heading has "See all" shows at
most `card-grid-max-rows` (2) rows; "See all" opens the full list. Shelves
without "See all" (for example Library playlists, which paginate as the page
scrolls, and playlist folders) show every card.

The page list virtualizes grid rows, not whole shelves: each list item is one
page row or one row of cards (`crates/app/src/ui/page_grid.rs` flattens the page
rows for the current column count), so only rows near the viewport have card
instances, however long a shelf is, and a single wheel or scrollbar jump reaches
the last row. Of the instantiated cards, only those intersecting the list
viewport request artwork; a card asks again when it scrolls into view without
artwork, or when its artwork size or corner shape changed while it was out of
view. A resize or the queue panel can change the column count: the cards at the
top of the view stay in place, and a focused card keeps keyboard focus (the list
brings its new row into view when needed). Wheeling down at the end of a page,
including a page too short to scroll, requests the next page. Tab order runs
left to right, then down.

### Smart DJ page

The page opens with the title, one plain-language sentence, the primary
Start/Stop button (with Play DJ now when offered) and the status line, followed
by any Open Settings, note or Retry. A **Mix** panel (`background` fill, 1 px
`border`, `radius-lg`, `s4` padding) holds the source ("Play songs from"), the
Familiar ↔ Discovery slider labelled "Songs I know" / "New discoveries", and the
natural-language prompt box when DJ prompts are on. An **Advanced** disclosure
(a button exposing `accessible-expanded`, collapsed by default and reset when
the page is rebuilt) reveals artist spacing, skipped songs, liked songs,
second-half discovery and pool/prefer tags, each with a short caption. "Up next
from the DJ" sits in its own panel with Accept all, Refresh and per-row
Lock/Reject. Every control keeps its existing action and accessible name.

Track rows stay 48 px tall with 36 px artwork and `radius-sm` (4 px). Missing
row artwork uses an elevated tile and the existing faint music icon. Title and
subtitle stay in single 20 px and 16 px line boxes. The existing `playing` flag
adds a 2 px brass leading indicator and paper-white title at weight 600. Selection
keeps the shared subtle fill. Reserve a 16 px heart column even when unliked,
then a 56 px right-aligned duration column; long text cannot displace either.
The duration column fits realistic lengths through `99:59:59` (45 px measured
at caption size), with a small margin on the 8 px grid while preserving title
space. Longer values, including `1193046:28:15`, intentionally elide within
the fixed column using `overflow: elide`.

Collection headers stay 176 px tall. Their responsive copy and action placement
is specified in Page hierarchy and states below.

| Density token | Value | Use |
| --- | --- | --- |
| `content-title-height` | 20 px | Row/card title and header subtitle line box |
| `content-caption-height` | 16 px | Row/card subtitle line box |
| `card-text-gap` | `s1` / 4 px | Card title-to-subtitle gap |
| `card-height` | Derived / 200 px | Art + `s2` + title + text gap + subtitle |
| `shelf-action-height` | 32 px | Compact text button |
| `shelf-header-gap` | `s2` / 8 px | Below shelf heading |
| `shelf-header-height` | Derived / 40 px | Heading plus gap |
| `shelf-gap` | `s5` / 24 px | Between card or track shelves |
| `card-gap` | `s4` / 16 px | Between grid columns and rows |
| `card-grid-max-rows` | 2 | Rows shown by a shelf with "See all" |
| `section-divider-gap` | `s3` / 12 px | Below a section divider |
| `scrollbar-gutter` | 14 px | Overlay list scrollbar width |
| `page-inset-end` | 16 px | Right inset of page content |
| `playing-indicator-width` | 2 px | Current-row brass indicator |
| `playing-title-weight` | 600 | Current-row foreground emphasis |
| `header-title-height` | 40 px | One clamped header title line |

No new model fields, image requests, timers or animations are needed. Keep the
existing `ListView`, initialization-time thumbnail requests, wheel routing,
activation callbacks and context-menu coordinates. Headless tests exercise
compact geometry and interaction at page widths corresponding to 900 px and
1280 px windows; release screenshots and live scroll smoothness are checked
manually.

## Icons

`crates/app/ui/icons/` contains 28 local SVGs pinned to `lucide-static` **0.468.0**:
home (`house`), search, library, settings, chevron-left/right/up/down, play, pause,
loader-circle, skip-back/forward, shuffle, repeat, repeat-1, heart, heart-filled,
volume-x/1/2, list-music, ellipsis, x, pin, wifi-off, circle-alert and trash. Navigation assets are used by the
sidebar and topbar.

Use `components/icon.slint` with `source: @image-url("icons/play.svg")` (relative
to the caller), `size` and `color`. The size tokens are `icon-small` (16 px,
metadata), `icon-medium` (20 px, default controls) and `icon-large` (24 px, primary
playback). Colour defaults to `Theme.text`; use `Theme.text-muted` for quiet
indicators and `Theme.accent` for active states.

`components/icon-button.slint` retains `InteractionSurface` focus and input
handling. Supply `source`, a meaningful `accessible-label` and `clicked`.
The default hit box is 36 px; `primary: true` uses 40 px with a 24 px icon.
`filled-primary: true` adds the brass fill and dark icon used for play/pause.
`active` marks shuffle, repeat, liked and queue states in brass. Hover, press,
disabled and focus use the shared tokens; disabled icons use `text-disabled`.
Enter activates; Space continues to the existing player shortcut. Back/forward
opt into `space-activates` to preserve their previous text-button keyboard
behavior, while using fixed 36 px icon hit boxes. The loading indicator is static,
with no ambient animation. Volume selects muted at zero, low below 50, and high otherwise.

Slint 1.18.1 renders the original rounded SVG strokes directly. `Image.colorize`
tints their alpha mask, including the filled heart; no stroke conversion or
runtime asset fetch is needed. This is a monochrome treatment: it discards
original colours, so do not use it for album art or multicolour illustrations.
Headless software-renderer tests cover every asset at all three sizes, in paper
and brass, at scale factors 1 and 1.5. Packaged Windows DPI and native-renderer
review remain separate checks. Slint's Rust compiler embeds `@image-url` assets
in the binary by default; do not build a distributable with
`SLINT_EMBED_RESOURCES=false`.

To add an icon, extract only its SVG from the exact npm archive linked in
`icons/LICENSE-lucide.txt`, use a local `@image-url`, and add it to the rendering
test's asset list in `crates/app/tests/icons.rs`. Keep the 24-unit viewBox and
rounded 2-unit strokes. The only modified asset is `heart-filled.svg`, copied
from `heart.svg` with `fill="none"` changed to `fill="currentColor"`.
The adjacent licence records the archive SHA-256, pinned version, modification
and upstream ISC text (including the Feather attribution). Retain that notice
when redistributing. Source: [Lucide static 0.468.0 archive](https://registry.npmjs.org/lucide-static/-/lucide-static-0.468.0.tgz).

## Navigation

The sidebar is a 72 px icon rail at every window size: Home, Library, Stats,
DJ, the pinned playlists, then Settings at the bottom. There is no Search item;
the topbar field (Ctrl+F / Ctrl+L, or the configured shortcut) is the way to
search, and the search results page has no highlighted rail item. Rows are 40 px
tall with centred 20 px icons. The active route uses a brass icon on the shared
selected surface; brass remains visible on hover and press. Pinned playlists
show 32 px artwork tiles. All rows retain the shared hover, pressed and keyboard
focus treatments, and hovering names the item beside the rail.

The topbar uses `s2` padding and gaps, two fixed 36 px navigation buttons, then
a 20 px search icon and stock fluent-dark search field that fills the available width up to 640 px.
The topbar spans the full area to the right of the sidebar, above both the page
column (including its banner) and the queue. The 340 px queue starts below the
topbar; opening it does not move or shrink search. At 900 px the search is 536 px
wide with the queue either closed or open. The suggestion list tracks the field's
absolute x, bottom edge and actual width, including after resizing; there is no sidebar-relative offset. Search focus, editing, submission
and suggestion behavior retain their existing contracts.

### Search

Search keeps focus in the stock text field while Up/Down moves one active
suggestion through query strings followed by media items. Down starts at the
first row; Up from that row returns to the field with no selection. Neither end
wraps. Enter chooses the active row through its existing callback, or submits
the field text when none is active. Escape closes suggestions without changing
the text or focus; a second Escape returns focus to the global shortcut scope.
Ctrl+F and Ctrl+L focus search and select all. Spaces in search and Settings
text inputs remain text; the global playback shortcut only receives unhandled
Space events. Arrows retain normal editing behavior when there are no open
suggestions.

Mouse movement and keyboard navigation share one highlight: a `hover` fill
and 2 px brass leading bar. Results replacement and editing reset selection.
Dismissed suggestions stay closed if pending results arrive, until the next edit;
this UI-only guard does not change request tickets or backend cancellation.
Query clicks, media activation (double-click for songs/videos, click for other
types), and suggestion context menus retain their original indices and behavior.
A click outside the field and list dismisses the list. Slint TouchArea grabs
that press, so dismissal consumes the first click; click again to operate the
underlying control.

The panel follows the field's absolute position and width, clamps to the right
window edge and available space above the player, and scrolls within the 400 px
maximum height. Keyboard selection scrolls into view. Use `elevated`, `radius-md`,
a 1 px `border` outline and `s2` inner padding. Query rows use the
`suggestion-query-height` token (40 px), a leading search icon and elided text;
media rows remain 48 px TrackRows. A hairline divides the two groups. There is
no separate recent-query data, prefix styling or shadow on the suggestion panel.

Search result chips keep their existing selected treatment. Empty searches use
the centred empty state with `No results for "query".` from the view-model;
any corrected-query notice stays inline above it. Empty-state placement follows
the status-only row structure rather than matching the English message.

## Player bar

The 72 px player reserves 30% for artwork, ellipsized title/artist, the like
heart and Now Playing expand control. Fixed-width volume/queue utilities leave the remaining width to transport
and progress at both 900 and 1280 px. Time labels inherit the system font at 12 px,
with tabular digits in stable 52 px columns and the existing alignment.
Empty playback shows an elevated art tile with a faint
music icon, muted "Nothing playing", and blank times. The seek control and
Now Playing open controls use `has-track` to disable input. Loading keeps the static loader icon and the
existing enabled states; shuffle, repeat, liked and queue-open retain brass.

`components/slider.slint` exports `TrackSlider`: a 4 px rounded rail, 12 px thumb
on hover/drag/focus, and at least 24 px of hit height. Progress uses brass;
volume uses `text-muted` so the progress line remains the bold element. Dragging
turns the thumb paper-white; disabled rails use `elevated` and hide the thumb.
The focus ring matches `InteractionSurface` (2 px, `focus`, `radius-md`).

The two-way `value`, `minimum`, `maximum`, `enabled`, `changed(float)` and
`released(float)` contract is preserved. External value updates are silent.
Left/Right and Up/Down step by one; Home/End go to the bounds; PageUp/PageDown
step by ten. Accessible slider value/range and increment, decrement and set-value
actions use the same clamped user-input path. Only pointer release emits
`released`; keyboard and accessibility changes commit after the 400 ms seek
timer. The slider exposes its existing `dragging` state: while a pointer is held,
the timer keeps waiting without seeking or clearing `seeking`, so Rust's existing
guard continues blocking backend position updates. Release stops the timer,
clears `seeking`, and commits exactly once with the released value. A track click
jumps immediately and also waits for release, even without movement. The two-way
position binding is unchanged. No new playback state or commands are introduced.
Settings volume remains a stock slider.

## Page hierarchy and states

Home remains a sequence of shelves, without a duplicate page heading. Routes
without a collection header show their existing page title at 28 px semibold,
above category chips. Library titles are the existing category names (for example
Playlists); no new route labels or content are invented. A data-free visibility
flag derives from the route and header presence, so a collection named Home
still follows its own route. `page-heading-height` is 48 px with `s4` side insets.

Card and track shelves share the same 18 px semibold title, 40 px header,
`s4` inset, compact right-aligned See all action and `s5` inter-shelf gap.
The virtualized row indices, lazy images and card grid wheel routing stay intact.

Category chips use muted labels on a transparent background. The selected chip
has a paper-white label, elevated fill and a 2 px brass underline inset by `s3`.
Hover, press and the shared focus ring remain visible. Enter and Space activate
the focused chip with its existing chosen index.
At narrow widths the chips scroll horizontally on the existing WheelArea path;
Tab reveals the focused category within the viewport.

Collection headers reserve 176 px regardless of artwork arrival. At page widths
of at least `header-compact-width` (560 px), artwork is 144 px, with an `s5`
gap to the copy. Below that threshold artwork uses the existing 56 px size;
the description and actions span the content below the artwork/title. This fits
the 328 px page remaining at 900 px with the 340 px queue open. Artist art uses
the existing round flag, and missing art has a faint music icon on the same tile.

Titles elide on one line in a 40 px box (32 px type, or 28 px in compact headers).
Metadata uses muted 14 px body text in a 20 px line. Descriptions use muted 12 px
caption text, word wrapping and elision within 32 px (at most two lines). Copy
uses `s1` vertical gaps, then `s2` before and between 36 px actions. The existing
Play label selects the shared brass primary button, including on artist pages;
Shuffle, Radio and pin actions remain secondary with their original indices.
The shared Button has no icon input, so these actions retain text labels.

Page freshness travels as a data-free status kind alongside the unchanged
view-model text. Loading and refreshing use a static loader-circle; offline uses
wifi-off; failures use circle-alert (Lucide's alert-circle name in 0.468.0);
saved timestamps have no icon. Uncached failures already store their message in
a status row with Failed freshness: the existing offline health flag chooses the
offline icon for that case. No display text is parsed to infer freshness.
The compact inline status uses `status-line-height` (32 px), caption type and
an `s4` inset. With no content, loading/failure/offline states are centred in the
remaining content bounds, with a 24 px icon, `s3` gap and muted body text.
The existing Nothing here yet. row uses the same centred layout and a faint
library icon. Search correction rows stay inline. Retry stays exclusively in
the existing banner, with no new callback or browse request. Icons never animate.

Software-window tests cover 328, 668 and 1048 px page widths, callback indices,
Tab/Enter, focus visibility, shared shelf geometry, centred states, status-kind
icons, and long copy staying within header bounds. Native screenshots, actual
DPI/font rendering and live account behaviour are checked manually.

## Queue and transient overlays

The queue reuses TrackRow's 48 px geometry: 36 px artwork with the music-icon
fallback, s4 side insets, s3 gaps, a reserved heart column and a fixed 56 px
right-aligned duration. The current row uses elevated fill, a 2 px brass leading
bar and paper-white weight-600 title. Radio suggestions keep the plain subtitle
and add a muted "Radio" caption chip. These are presentation flags, not model
rows; jump/move/remove indices and initialization-time image requests stay intact.
Clear is a quiet trash-icon action. Empty queues show a centred music icon and
"Queue is empty". Double-click and focused Enter jump; a single click does not.

ContextMenuHost owns one in-window menu, with no PopupWindow or stock menu.
It uses elevated, radius-md, a border outline, s1 padding and 36 px items with
s3 horizontal label insets. Separators divide non-empty play, library,
navigation and queue-order groups. A focused enabled item uses hover fill and
the shared 2 px focus ring; disabled labels use text-disabled. Accessibility
uses list/button roles, labels and default actions supported by Slint 1.18.1.

| Overlay token | Value | Use |
| --- | --- | --- |
| `menu-width` | 256 px | Menu width, bounded by the window |
| `shadow` | #00000040 | Subtle menu, toast and dialog shadow |
| `shadow-blur` | 12 px | Shared shadow blur |
| `shadow-offset` | 4 px | Downward shadow offset |

The menu flips left/up and clamps at the window edges. Up/Down select enabled
items without wrapping; Enter/Space invoke, Escape/Tab dismiss. Focus returns
to the global shortcut scope. Focused rows/cards also open with Apps or
Shift+F10. The existing winit input filter observes the scaled cursor and closes
an outside menu before propagating the original left/right press; it also closes
menus on every wheel event. It neither grabs nor replays input. This small host
hook is needed because Slint TouchArea press callbacks cannot reject a press.
Headless tests cover both the scaled native-event filter and the resulting
Slint dispatch; native UI Automation is checked manually.

Artwork-only updates leave the target intact. Identity/target changes, model
replacement, scrolling, navigation, queue/suggestion toggles, resize and dialog
opening retain their dismissal paths. Row presentation has no media IDs; the
binder remains responsible for closing before any authoritative model replacement.

Content is below suggestions, then the centred content-area toast and menu.
Dialogs block menu opening and close any existing menu, so a modal can never
be covered by a menu. Dialog panels use radius-lg, section headings and
right-aligned actions; Create, Add anyway and OK use the brass primary style.
Toast text elides to the available content width above the unchanged player bar.

## Motion and accessibility

| Token | Full motion | Use |
| --- | --- | --- |
| `motion-fast` | 80 ms | Contrast-safe hover/pressed fills and focus rings |
| `motion-medium` | 140 ms | Selected navigation, segments, swatches and queue highlight |
| `motion-popup` | 120 ms | Menu, suggestions and dialog entrance opacity |
| `scroll-duration` | 120 ms | Existing notched-wheel easing and settling |

All transitions use ease-out. Popup entrances use opacity only, with no translation;
closing is immediate. There are no loops, springs, image-loading transitions or
list-item entrance animations. Shared controls animate their interaction state
weights only when their foreground stays constant across hover/press states.
Primary text buttons, filled icon buttons (including both player play/pause
controls), and text-style buttons whose foreground changes switch fill and
foreground atomically. Secondary buttons, rows, cards and navigation retain
contrast-safe state fades. Theme and accent-derived colours (`accent`,
`accent-hover`, `on-accent`, `focus`), including artwork accents, apply instantly
in every motion mode. No palette tween or accent motion token remains.

Appearance › Motion offers System (default), Reduced and Full. System reads
Windows “Show animations in Windows” (`SPI_GETCLIENTAREAANIMATION`) on the startup
worker. The existing winit hook exposes no raw `WM_SETTINGCHANGE`, so changing the
Windows setting requires restarting the app. A failed OS query, or a non-Windows
build, uses full motion. Reduced zeros all four durations, including scrolling;
notched wheels jump, while touchpad pixels remain proportional and immediate.
Restore appearance defaults restores System; Use theme defaults preserves Motion.
Invalid persisted values default independently without discarding other settings.

No timer polls animation preferences. The wheel settling timer stops at the end of
each burst, restarts explicitly on the next burst (LF3-O1), and stays stopped for
reduced motion. Pointer/scrollbar interaction, keyboard reveal and bounds changes
cancel pending scroll targets. Motion does not animate slider values, geometry or
scroll offsets beyond the existing wheel controller. Software-window tests use an
injected clock and verify that a settled, unfocused UI requests no more redraws
through 30 seconds. This is a renderer-demand check, not a measurement of native
release-build process CPU or the text caret's stock focus blink.

Every enabled action is reachable with visible focus. Enter activates the focused
action. Space on rows, cards, ordinary IconButtons, sidebar navigation items, chips
and focused suggestion query choices toggles global play/pause; text Buttons,
Back/Forward IconButtons and queue Clear retain their existing Space activation.
Segments, swatches and menu items activate with Enter or Space. Search text input,
dialogs and stock widgets retain their own Space handling; modal shortcut
suppression remains in place. Playlist choices activate with Enter; Space neither
selects a playlist nor invokes playback. Pointer single/double-click and
context-menu contracts stay unchanged. Selected state also
uses colour, fill, outline or weight; it never depends on motion. Tab focus reveals
clipped settings, rail sidebar pins, page rows, grid cards and queue rows.
Virtual lists keep a neighbouring row visible so the next Tab can reach it.
Segment and swatch accessible names include their group, such as “Compact density”.
Preview components remain outside the control/focus tree.
Dialogs focus an action or the playlist title editor when opened, keep Tab and
Shift+Tab inside the panel, consume app shortcuts, and dismiss with Escape. The
playlist choices can be reached backwards from the title editor. Closing returns
to the main shortcut scope. Slint stock text editors retain selection and editing;
Space never invokes playback while any editor has focus.

| Keys | Action |
| --- | --- |
| Tab / Shift+Tab | Next / previous enabled control; reveal it when clipped |
| Enter | Activate the focused action, including rows and cards |
| Space on a text Button, Back/Forward IconButton or queue Clear | Activate the focused control (existing exceptions) |
| Space on any other IconButton, or a page/queue/suggestion row or card | Play/pause |
| Space on a chip, sidebar navigation item or focused suggestion query choice | Play/pause |
| Space on a segment, swatch or menu item | Activate the focused control |
| Space in a text field | Insert a space; never invoke playback |
| Ctrl+L / Ctrl+F | Focus search and select its text |
| Search Down / Up | Select/reveal suggestions; Up before first returns to query |
| Search Enter | Choose the active suggestion, or submit the query |
| Escape | Dismiss dialog, menu, suggestions, then Now Playing; a second search Escape leaves the editor |
| Alt+Left / Alt+Right | Back / Forward, including from appearance segments |
| Left / Right on segments and swatches | Move focus; Enter/Space applies |
| Apps / Shift+F10 on a row or card | Open its context menu |
| Menu Up / Down; Enter / Space; Escape / Tab | Select; invoke; dismiss |
| Slider arrows; Home / End; PageUp / PageDown | Step; bounds; ten-step changes |
| Space in the main shortcut scope | Play/pause |

Parent manual checklist (175% monitor, release build):

- Run search → suggestion → result Enter → focusable queue button Enter → queue
  row Enter → Settings → Density arrows/Space → Alt+Left, using window-targeted keys.
- Check every Settings category and control, the rail with many pins, rows, cards,
  chips, See all, player/Now Playing actions, menus and all three dialogs. Verify
  clear focus rings separated from title/subtitle text, clipping/reveal, reverse
  Tab, Enter and Escape. Space on rows/cards, ordinary IconButtons, sidebar items,
  chips and focused suggestion query choices must toggle playback without
  activating the focused control. After clicking Shuffle, Space
  must pause/resume without toggling Shuffle again. Verify Space still activates
  text Buttons, Back/Forward and queue Clear.
- Type spaces in search, cookies path, custom colour and playlist title without
  triggering playback. Check distinct accessible option names with native UIA.
- Capture a short image sequence of hover, held press and selection with Motion Full;
  repeat in Reduced and confirm immediate states and popup dismissal. Change the
  theme and artwork accent; verify immediate paired colour changes and readable text.
- Verify System after restarting with Windows animations on and off. Restore
  appearance defaults should choose System; Use theme defaults should preserve Motion.
- Scroll repeated notched bursts separated by a pause, touchpad mixed-axis input,
  wheel and scrollbar jumps over long card grids, and keyboard reveal during a
  pending notch. Repeat Reduced.
- After all transitions settle and a text editor loses focus, measure release
  process CPU time over 30 seconds idle. Software tests do not establish this metric.
