# Agent Instructions

NuxApps is a Rust desktop application that manages PremiereNux and NuxFX. Its interface uses
[iron-engine-ui](https://github.com/lsilv4souz4/iron-engine-ui), a native GPU library with Material Design 3 components.
Do not add a web view.

## Build and run

```sh
cargo run
cargo build --release
install -Dm755 target/release/nuxapps ~/.local/bin/nuxapps
```

`nuxapps --page=plugins` opens a page directly (`home`, `plugins`, `nuxlink`, `activity`, `config`, `setup`, `settings`).

`get.sh` installs the program that `.github/workflows/release.yml` built. Each push to `main` that changes the program publishes
a release, and every installed NuxApps offers it, so `main` has to work. `NUXAPPS_URL=file:///folder sh get.sh` tries it offline.

## Tests

```sh
cargo test
python3 -B -m unittest tests.test_fonts
```

Test the internet switch's helper (nothing is sent to the internet):

```sh
cc -std=c11 -O2 -Wall -Wextra src/nux-run.c -lseccomp -o /tmp/nux-run
cc -std=c11 -O2 -Wall -Wextra tests/nux-run-test.c -o /tmp/nux-run-test && /tmp/nux-run-test /tmp/nux-run
```

## Code

| File | Holds |
|---|---|
| `src/main.rs` | Window, graphics driver choice, allocator settings |
| `src/app.rs` | State (`Ui`, all signals), jobs, log, launching |
| `src/backend.rs` | Settings, Git and install commands, config files, desktop entries. No interface code. |
| `src/clipboard.rs` | Copy and paste on X11 and XWayland |
| `src/nuxlink.rs` | State of the NuxLink panels, sent clips, and the calls of NuxFX's `scripts/nuxlink.py` and PremiereNux's `scripts/nuxlink_blender.py` |
| `src/system.rs` | Process monitor, hardware, folder sizes, desktop colors, notifications |
| `src/theme.rs` | Material You colors |
| `src/view/` | Shell and one file per page |
| `src/icons.rs` | Generated icon paths |

## Rules

- Slow work (disk, Git, processes) runs in `app::background`; results come back through `app::on_ui`. Nothing blocks a frame.
- Start programs with `backend::command`, not `Command::new`. NuxApps narrows Vulkan for itself, and children need the user's own environment.
- Nothing repaints at rest. Continuous motion runs only while a job or a start is in progress.
- The library's symbol font is not built in, so widgets with `with_icon(name)` draw nothing. Use a path from `icons::`.
- After using a new `icons::NAME` or `icons::NAME_FILL`, run `python3 tools/icons.py <MaterialSymbolsRounded.ttf>`.
- The app icon is `assets/nuxapps.svg`. After changing it, write the PNGs again: `for n in 28 56 160; do rsvg-convert -w $n -h $n assets/nuxapps.svg -o assets/nuxapps-$n.png; done`.
- `cell(w)` is for the outer part of a `grid()`. Inside a column the same basis would be a height; use `inside()` there.
- Look at every page in light and dark, and at 720 x 600, before calling interface work done. See [DESIGN.md](DESIGN.md).
