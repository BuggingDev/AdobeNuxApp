<div align="center">

<a href="#install"><img src="assets/readme/hero.png" alt="NuxApps: After Effects and Premiere Pro on Linux, from one window" width="100%"></a>

<br>

[![Discord](https://img.shields.io/badge/Discord-Join_us-5865F2?logo=discord&logoColor=white)](https://discord.gg/AuFs3x7EZC)
[![License](https://img.shields.io/badge/license-MIT-9999ff)](LICENSE)
![Linux x86-64](https://img.shields.io/badge/Linux-x86--64-9999ff?logo=linux&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-native_GPU_interface-9999ff?logo=rust&logoColor=white)

<a href="#install"><img src="assets/readme/install.svg" alt="" width="16"> Install</a> &nbsp;&nbsp; <a href="#your-first-editor"><img src="assets/readme/link.svg" alt="" width="16"> First editor</a> &nbsp;&nbsp; <a href="GUIDE.md"><img src="assets/readme/guide.svg" alt="" width="16"> Guide</a>

</div>

NuxApps installs, updates and opens Adobe After Effects and Premiere Pro on Linux.
It does the terminal work of [NuxFX](https://github.com/BuggingDev/NuxFX) and
[PremiereNux](https://github.com/BuggingDev/PremiereNux) for you and shows every step it runs.

## Install

Paste this into a terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/BuggingDev/AdobeNuxApp/main/get.sh | sh
```

NuxApps is in your applications menu a few seconds later. Nothing is built and `sudo` is not used.

**Without a terminal:** download [nuxapps](https://github.com/BuggingDev/AdobeNuxApp/releases/latest/download/nuxapps), open the
file's **Properties**, allow it to run as a program, and open it. It adds itself to the menu.

It runs on 64-bit distributions from 2022 or later, such as Ubuntu 22.04, Debian 12 and current Fedora, Arch or openSUSE.
NuxApps uses Git, Python 3 and Zenity, and the window needs a Vulkan driver.

<details>
<summary><b>Build it yourself</b></summary>

<br>

```sh
git clone https://github.com/BuggingDev/AdobeNuxApp.git
cd AdobeNuxApp
./install.sh --build
```

Without `--build` it takes the ready-made program when that matches the folder. The build needs Rust 1.90 or newer, a C compiler, Git and the libseccomp headers.

| System | Command |
| --- | --- |
| Arch, CachyOS | `sudo pacman -S --needed base-devel git rust libseccomp zenity` |
| Fedora | `sudo dnf install gcc git cargo libseccomp-devel zenity` |
| Debian, Ubuntu | `sudo apt install build-essential git libseccomp-dev zenity`, and Rust from [rustup.rs](https://rustup.rs) |
| openSUSE | `sudo zypper install gcc git cargo libseccomp-devel zenity` |

</details>

**Update:** press **Update NuxApps** on the first page. &nbsp; **Remove:** `~/.local/bin/nuxapps --remove`. Your editors stay installed.

## Your first editor

<img src="assets/readme/get.png" alt="NuxApps before the first installation, with the buttons Get PremiereNux and Get NuxFX" width="100%">

1. Press **Get PremiereNux** or **Get NuxFX**. NuxApps downloads the project.
2. Press **Set up** and choose the editor's folder or ZIP from your licensed Windows installation. You can also drop the ZIP on the window.
3. Press **Install**. When it is done, **Open** starts the editor.

| Editor | Versions | Project | Free space |
| --- | --- | --- | --- |
| **After Effects** | 2024, 2026, 2027 | [NuxFX](https://github.com/BuggingDev/NuxFX) | about 10 GB |
| **Premiere Pro** | 2024, 2026, 2027 | [PremiereNux](https://github.com/BuggingDev/PremiereNux) | about 15 GB |

Want both? **Set up shared** on the **Setup** page installs them into one Wine prefix, which saves space and shares MediaCore effects.
Premiere Pro also needs Vulkan 1.3 and PipeWire or PulseAudio. [Setting up both](GUIDE.md#set-up-both)

## What you can do

<img src="assets/readme/nuxlink.png" alt="The NuxLink page: both editors connected, with the clips that were sent and Blender" width="100%">

### Move clips between the editors

**NuxLink** turns the clips you select in Premiere Pro into a live After Effects composition: each change shows on the timeline without a render.
It also sends clips to Blender and brings the finished renders back.
Connect both editors with one press, see what was sent and what is rendered, and share effects between them.
[How NuxLink works](GUIDE.md#nuxlink)

<table>
<tr>
<td width="50%" valign="top">
<img src="assets/readme/plugins.png" alt="The plug-ins page">
<h3>Drop in plug-ins</h3>
Drop a package on the window to install it. Effects, extension panels and scripts are listed and removed in one place. Windows installers can open on your desktop without Xvfb.
<h3>Install Linux fonts</h3>
Drop fonts anywhere in the window on X11 or XWayland, or paste a file path in <b>Fonts</b> to install it for all users. In <b>Fonts</b>, search Google Fonts, 1001 Fonts, DaFont, Font.Download and FontSpace together, or paste the link of a font and it installs by itself. Font ZIPs work too. The page lists the fonts you installed and removes them.
New fonts appear in Premiere Pro and After Effects right away, even while they are open. So do fonts that you install without NuxApps.
<a href="GUIDE.md#linux-fonts">Font setup and local files</a>
</td>
<td width="50%" valign="top">
<img src="assets/readme/options.png" alt="The options page">
<h3>Change any option</h3>
Every setting of both projects, with a short explanation. A changed one gets an icon that takes it back to its default.
</td>
</tr>
</table>

- **Update** both editors and NuxApps itself from the first page. It looks for new versions when it opens.
- **Take an editor offline** with one switch. It also counts when you start the editor from your applications menu.
- **Find problems** with **Check the installation** under **More**, and follow the output of every job on the **Activity** page.
- **Reach everything** with <kbd>Ctrl</kbd> + <kbd>K</kbd>.

[All pages and shortcuts](GUIDE.md#pages) · [How offline mode works](GUIDE.md#internet-access)

## Community

<a href="https://discord.gg/AuFs3x7EZC"><img src="assets/readme/discord.png" alt="Join us on Discord" width="100%"></a>

Found a bug? [Open an issue](https://github.com/BuggingDev/AdobeNuxApp/issues) or ask on [Discord](https://discord.gg/AuFs3x7EZC).
The editors have their own guides: [NuxFX](https://github.com/BuggingDev/NuxFX/blob/main/GUIDE.md) and
[PremiereNux](https://github.com/BuggingDev/PremiereNux/blob/main/GUIDE.md).

---

<sub>NuxApps is under the [MIT license](LICENSE). It contains no Adobe software and no licenses.
Adobe, After Effects and Premiere Pro are trademarks of Adobe. This is an independent project, not affiliated with or endorsed by Adobe.</sub>
