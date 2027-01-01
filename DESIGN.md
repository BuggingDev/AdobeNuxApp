# NuxApps design

Material Design 3 with Material You color. The interface takes its color from the desktop, shows one main action per page and moves with purpose.

## Color

One source color makes the whole theme. All colors in the code are roles (`ColorRole::Primary`, `FillRole::ContainerLow`), never fixed values.

| Source | Color comes from |
|---|---|
| Wallpaper (default) | The strongest colors of the desktop picture |
| Desktop accent | GNOME's accent color |
| Editor | The selected editor's own color |
| My color | A swatch, or any color typed or picked |

Six styles change how strongly the source is used: Tonal, Vibrant, Expressive, Faithful, Quiet and Mono. Light and dark follow the desktop unless set. High contrast strengthens text and outlines.

| Part | Role |
|---|---|
| Window | Surface |
| Cards | Container low |
| Main action | Primary |
| Other actions | Tonal, then text buttons |
| Unsaved changes | Tertiary container |
| Force close, delete | Error |

The app tiles keep the editors' own colors.

## Type and shape

Geist, bundled. Page titles use Headline, card titles Title Medium, text Body Medium, notes Body Small. Sentence case everywhere. Text size can be set from 90 to 150 %.

Cards have extra-large corners, the banner 32 dp, chips small corners, main buttons are pills. Depth comes from tone, not shadows. Spacing steps are 4, 8, 12, 16, 20 and 28 dp.

## Layout

- **Title bar**: icon and name, search and commands in the middle, light or dark, window buttons.
- **Side menu**: Apps, Plug-ins, Fonts, NuxLink, Activity, Options, Setup, Settings, with names beside the icons. Its button leaves the small rail; the choice is kept. A badge on Apps counts the editors with an update.
- **Apps**: a banner with the state of everything, then one row per editor with its state, **Open** (or what comes first: Update, Set up, Get) and **More**. Details of the selected editor follow.
- **Buttons**: only what can be done now. One without its input is off; one with nothing to act on is not there.
- **Editor switch**: at the top of every page that is about one editor.
- **Page**: cards in a wrapping grid, at most 1180 dp wide. Below about 760 dp of page they stack.
- **Job bar**: at the bottom of every page while something runs, with its last line, **Output** and **Stop**.
- **Messages**: toasts at the bottom right. Only choices that lose something ask first.

Default window 1080 x 740, minimum 720 x 600.

## Motion

| Moment | Motion |
|---|---|
| Opening a page or switching editors | Parts rise and fade in, one shortly after the other |
| Selecting | Material shape and state changes, springs |
| Pointer over an app tile | Slight tilt |
| Job or start in progress | Shape-shifting indicator, wavy progress, drifting banner gradient |
| Job finished | One burst of confetti |
| Numbers | Roll to the new value |

Nothing moves at rest, so an idle window uses no processor time. **Less motion** replaces movement with short fades.

## Memory and speed

- Vulkan only, and only the driver of a card that exists. The defaults also load OpenGL and the software renderer, which doubles the memory.
- One heap for all threads; freed pages return to the system after two idle seconds.
- Lists draw only the lines in view. The log keeps 5000 lines.
- Disks, plug-ins and folder sizes are read when their page opens.
