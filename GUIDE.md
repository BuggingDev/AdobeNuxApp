# NuxApps

A small desktop manager for the Nux applications on Linux:

- **PremiereNux** — Adobe Premiere Pro under Wine
- **NuxFX** — Adobe After Effects under Wine

It runs the same steps as the terminal helpers: pull the latest source from Git, run the installer, edit the app settings, launch the app, run its diagnostics, and restore custom shortcuts.

![The first page of NuxApps](assets/readme/nuxapps.png)

## Build and run

```sh
cargo build --release
./target/release/nuxapps
```

Or run directly during development:

```sh
cargo run
```

The build needs a C compiler and the libseccomp headers. The window needs a Vulkan driver.
Fonts and icons are built in.

## Pages

| Page | What it does |
|---|---|
| **Apps** | Both editors: open, update or force close. **More** has the check, the menu entry repair, the last log and the program folder. Below, for the selected one: live memory and processor use, new changes, internet access |
| **Plug-ins** | Install by dropping files or choosing them, open plug-in apps, remove a plug-in with the icon beside it |
| **Fonts** | Search font sites, install fonts from links and files, remove installed ones |
| **NuxLink** | Connect the editors, sent clips and their renders, shared effects, Blender, Influx |
| **Activity** | Output of every job with filters and search, and a command line in the repository folder |
| **Options** | Every setting of the editor's own config file. Changes wait for **Save**. A changed setting has an icon beside it that resets it to its default. |
| **Setup** | Install, set up both editors, folders, storage and earlier versions |
| **Settings** | Color, light and dark, contrast, motion, text size, shortcuts |

The switch at the top of a page selects the editor. Fonts apply to both editors regardless of this selection.

| Keys | Action |
|---|---|
| Ctrl+K | All commands |
| Alt+1 to Alt+7 | Editor and settings pages |
| Alt+8 | Fonts |
| Ctrl+Enter | Launch the editor |
| Ctrl+E | Switch the editor |
| Ctrl+U | Update |
| Ctrl+D | Check the installation |

**Update** runs `git pull --ff-only` in the repository, runs `install.sh` with the installer options
and repairs the menu entries. A running job can be stopped from the bar at the bottom.

## Linux fonts

Open **Fonts** (Alt+8 or `nuxapps --page=fonts`), type a name and press Enter. NuxApps searches Google Fonts,
1001 Fonts, DaFont, Font.Download and FontSpace and shows what it found, with a preview where the site has one. Press **Install** next to
the font you want. Choose a site below the field to search only there. If nothing has that name, similar
names are shown.

You can also paste a link. The page of a font on one of these sites, or a direct link to a TTF, OTF or TTC file, starts the installation by itself. For other links, such as a ZIP file, press Enter.
If a site blocks direct downloads, download the ZIP in your browser and drop it on **Fonts**.

On X11 or XWayland, drop one or more TTF, OTF or TTC files anywhere in NuxApps to start installation immediately.
On a Wayland desktop, NuxApps uses a reachable local XWayland display for file drops. Editors keep the
desktop's original display settings. Without XWayland, use **Choose files** or paste the full path into
**Font name or link** and press Enter. Local paths stay offline.
For ZIP files, use **Fonts** or its **Choose files** button. Other pages handle ZIP files as plug-ins.
Drop plug-ins and fonts separately. Check the font license before using it in a project.
**Activity** shows the source page of a download, except for Google Fonts.

This feature needs Python 3, Fontconfig (`fc-scan` and `fc-cache`), GNU `install` and a working
Polkit authentication agent with `pkexec`. NuxApps checks the files, asks for your password and copies
them into `/usr/local/share/fonts/nuxapps/`. Every user and program of this computer can use them.

An open editor gets the fonts right away. Open its font menu again to see them. For this NuxApps links
the files into the Windows Fonts folder of the editor's Wine prefix, registers them there, and has the
editor's text engine load them and refresh its list. Editors that share a prefix use the same files.

Fonts that you install in another way, for example with your desktop's font viewer, a package or a copy
into `~/.local/share/fonts`, reach an open editor too, a few seconds later. PremiereNux and NuxFX start a
small watcher, `nux-fonts`, next to the editor for this. NuxApps does not have to be open.

**Installed with NuxApps** at the end of the page lists these fonts. The bin icon removes one for all users, after your
password. An open editor shows it until you restart it. Fonts installed in another way are not listed.

If a font is missing, click **Fonts > Refresh editors**, which repeats this for all fonts installed with
NuxApps. If that does not help, save your project and restart the editor. **Activity** shows the reason.
Building live refresh requires an x86-64 compiler and GNU `ld` with `i386pep` support.

## Setup fields

NuxApps keeps its settings in `~/.config/nuxapps/nuxapps.conf`, separately for each editor.

| Field | Meaning |
|---|---|
| Source | Premiere Pro folder, ZIP or `Set-up.exe`; After Effects `Support Files` folder or ZIP |
| Installer options | Options passed to `install.sh` |
| Install folder | Per-app files and logs. PremiereNux manages the shared prefix and Wine runner. |
| Repository | Local checkout that updates pull and the installer runs from |
| Plug-in folder | PremiereNux: folder linked with `--ext-location`. NuxFX: optional folder passed as `--plugins` |
| Menu icon | Icon written into the app's desktop entries |

**Options** edits `~/.config/premierenux/premierenux.conf` or `~/.config/aegnux/aegnux.conf`. Lines it does not know stay as they are.

## Install the binary and menu entry

GitHub builds each change of the program on Ubuntu 22.04 and publishes it as the newest
[release](https://github.com/BuggingDev/AdobeNuxApp/releases). `get.sh` downloads it, checks its SHA-256 sum, puts it at
`~/.local/bin/nuxapps` and writes the menu entry `~/.local/share/applications/nuxapps.desktop`. A downloaded
`nuxapps` does the same when you open it, and the downloaded file is not needed afterwards.
This NuxApps updates itself from the releases in a few seconds.

From a checkout, `./install.sh` takes the same program when it matches the folder and builds it otherwise.
`./install.sh --build` always builds. A NuxApps that you built keeps looking for updates in that folder, so keep it. **Update NuxApps** on the
first page installs the new version and offers a restart. Changes to documents, pictures and tests alone
are not shown as an update, for NuxApps and for both editors. To update by hand, run `get.sh` again, or `git pull` and `./install.sh` in a checkout.
`~/.local/bin/nuxapps --remove` takes the program, its icon and the menu entry away and keeps the editors and the settings.

## Uninstall an editor

Choose **Uninstall** in the **More** menu of the editor on the **Apps** page. It runs `scripts/uninstall.sh` of PremiereNux or NuxFX,
which removes the editor with its plug-ins, settings and cache. Projects and media stay. Files that were saved inside its Wine
are moved to your home folder first; **Activity** names the new folder.

When After Effects shares the Wine of Premiere Pro, it is removed along with Premiere Pro, and NuxApps says so before it starts.
After Effects can be removed alone. Clips sent with NuxLink and their renders in `~/.local/share/nuxlink` stay in both cases.

## Set up both

1. Install the [PremiereNux prerequisites](https://github.com/BuggingDev/PremiereNux/blob/main/GUIDE.md#requirements)
   and [NuxFX prerequisites](https://github.com/BuggingDev/NuxFX/blob/main/GUIDE.md#quick-start).
   Use a licensed Windows installation of each editor.
2. Choose the Premiere Pro folder, a ZIP of it or `Set-up.exe`. For After Effects choose its `Support Files`
   folder or a trusted ZIP containing it. Zenity provides the file and folder pickers.
   You can also drop the ZIP of either editor anywhere in the window: NuxApps recognizes it and offers to install it.
   A ZIP of Adobe's setup opens Adobe's own installer, and that way to Premiere Pro is less tested than its installed folder.
   Without Premiere Pro, NuxApps offers to install After Effects on its own and takes `--shared` out of its options.
   Leave the per-app install folders distinct and keep `--shared` in the
   NuxFX install options. PremiereNux supplies the Wine prefix and runner.
3. Close both editors and click **Set up shared** on the **Setup** page. NuxApps reuses working installations,
   installs PremiereNux first if needed and pairs the NuxLink panels. Retry to resume after a failure.
   Existing standalone installations retain their settings. Only standalone pairs need the optional
   **Share .aex effects** links.
4. For a shared After Effects 2027 ZIP installation, launch After Effects once with Premiere closed.
   If Microsoft UCRT is missing, NuxFX downloads and verifies it. For offline installation use
   `--windows "/path/to/Windows drive"` in NuxFX install options. See the
   [runtime guide](https://github.com/BuggingDev/NuxFX/blob/main/GUIDE.md#share-premierenux).
5. Open **Window > Extensions > NuxLink** in Premiere and **Window > NuxLink.jsx** in
   After Effects. The [panel guide](https://github.com/BuggingDev/PremiereNux/tree/main/nuxlink)
   covers script permissions, sending clips and returning renders.

## NuxLink

NuxLink replaces a selection in Premiere Pro with a live After Effects composition, or sends it to After Effects or Blender and returns the render. All read the same files, and nothing leaves the computer.

1. Close both editors and press **Connect** on the **NuxLink** page. **Set up shared** and **Set up separate** do this too.
2. In Premiere Pro save the project and select clips. In **Window > Extensions > NuxLink** press **Replace with a live After Effects composition**.
   The composition appears in After Effects by itself, with motion, speed and most effects. Each change shows in Premiere without a render.
   This needs both editors in one installation (**Set up shared**).

To render instead, press **Send to After Effects or Blender**, and then:

3. In After Effects open **Window > NuxLink.jsx**, pick the job and press **Open as composition**. Then press **Render back to Premiere**.
4. In Premiere Pro press **Import finished renders**.

**Blender** 4.2 or newer: close it and press **Add to Blender**. In Blender press **N** in the 3D view, open the **NuxLink** tab and pick the clips.
They show behind a 3D scene; **Render back to Premiere** there returns both together. If the button asks for an update, update PremiereNux first.

**Sent clips** lists the last 20 selections and whether each has a render, and opens them in Blender. **Repair** appears when a repository moved or a panel is gone.
**Share effects** is for editors in separate Wine prefixes; a shared prefix has one effects folder already.
**Disconnect** keeps projects and renders, but Premiere Pro finds the renders only while connected.
Formats, permissions and older versions: [NuxLink guide](https://github.com/BuggingDev/PremiereNux/blob/main/nuxlink/README.md).

## Internet access

**Apps** has an internet switch for the selected editor and a separate one for standalone
plug-in tools. Changes are saved as flag files in the Wine prefix and
apply to the next launch. Desktop entries read the same flags. Close other Wine apps before
you switch the mode of a shared prefix: an online and an offline editor cannot share one
wineserver. In-editor `.aex` effects use the editor's connection.

Offline programs run in their own network namespace, which has a private loopback and no other
connection. The editors in one prefix share it, so Dynamic Link (127.0.0.1) works between them.
Outside addresses and services on your own `localhost` cannot be reached; local files, display and
audio keep working. A seccomp filter also blocks packet and vsock sockets and io_uring. On systems
that do not allow unprivileged user namespaces, the filter blocks every internet socket instead, and
After Effects can then fail in Dynamic Link. When the X server's socket file (`/tmp/.X11-unix/X0` for
display `:0`) is missing, the helper connects the programs to the screen itself, which needs Linux 5.9
or later. Offline mode does not replace Adobe's sign-in: when Adobe
cannot verify the subscription, turn internet access on and start the editor once. Premiere Pro then ends with
exit code 5 a few seconds after its start, and NuxApps offers to turn its internet on.

Plug-in and disk lists load when you open **Plug-ins** or **Setup**. Startup
does not scan them.

Close both editors before changing plug-ins. **Plug-ins** lists shared MediaCore effects,
CEP panels and After Effects scripts. Removing a shared effect affects both editors.
For PremiereNux installers, Xvfb is optional. Without it, Windows setup uses the local X11 or XWayland
display, including installers passed through by a shared NuxFX setup. Only run trusted packages because
interactive setup can access your desktop. With Xvfb installed, supported unattended setups still use a private display.

Each host still checks compatibility and licensing. The NuxFX options include the native
launcher and experimental CUDA buffer reuse and OpenGL uploads.

To undo pairing, close both editors and press **Disconnect** on the **NuxLink** page.
The shared MediaCore files and rendered media stay in place.

To add Influx to both editors, choose its official Windows ZIP on the **NuxLink** page, which also removes it.
To add it to one editor, install the ZIP in **Plug-ins**. Both editors use the PremiereNux checkout's
importer helper. See [Influx for both hosts](https://github.com/BuggingDev/NuxFX/blob/main/INFLUX.md)
for paired installation and limitations.
