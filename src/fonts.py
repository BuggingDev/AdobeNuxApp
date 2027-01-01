"""Fetch fonts by family name or stage local files for a system-wide Linux install."""

import hashlib
import os
import re
import subprocess
import sys
import unicodedata
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import quote, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener
from zipfile import BadZipFile, ZipFile

ROOT = Path("/usr/local/share/fonts/nuxapps")
GOOGLE = "https://raw.githubusercontent.com/google/fonts/main"
SOURCES = ("Google Fonts", "1001 Fonts", "DaFont")
EXTENSIONS = (".ttf", ".otf", ".ttc")
MAX_FILE = 64 * 1024 * 1024
MAX_TOTAL = 256 * 1024 * 1024


class FontRedirects(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        url = urlsplit(newurl)
        if url.scheme != "https" or url.netloc not in (
            "raw.githubusercontent.com", "1001fonts.com", "www.1001fonts.com",
            "dl.1001fonts.com", "dl.dafont.com", "www.dafont.com"
        ):
            raise ValueError("Unexpected font download redirect.")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def read_limited(stream, limit):
    data = stream.read(limit + 1)
    if len(data) > limit:
        raise ValueError("Font download exceeds the size limit.")
    return data


def download(url, limit, page=None):
    request = Request(url, headers={"User-Agent": "NuxApps/0.2"})
    if page:
        request.add_header("Referer", page)
    with build_opener(FontRedirects()).open(request, timeout=30) as response:
        return read_limited(response, limit)


def slug_for(family):
    name = unicodedata.normalize("NFKD", family).encode("ascii", "ignore").decode()
    slug = re.sub("[^a-z0-9]+", "-", name.lower()).strip("-")
    if not slug or len(slug) > 100:
        raise ValueError("Enter a font family name, for example Open Sans.")
    return slug


def google_files(slug, stage):
    slug = slug.replace("-", "")
    for kind, license_name in (("ofl", "OFL.txt"), ("apache", "LICENSE.txt"), ("ufl", "UFL.txt")):
        base = f"{GOOGLE}/{kind}/{slug}/"
        try:
            metadata = download(base + "METADATA.pb", 512 * 1024).decode()
            break
        except HTTPError as error:
            if error.code != 404:
                raise
    else:
        return None

    names = re.findall(r'^\s*filename:\s*"([^"]+)"', metadata, re.MULTILINE)
    if not names or len(names) > 100:
        raise ValueError("Unexpected Google Fonts family metadata.")
    remaining = MAX_TOTAL
    for name in names:
        if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.,\[\] -]*\.(ttf|otf)", name):
            raise ValueError("Invalid font filename in Google Fonts metadata.")
        print(f"Downloading {name}")
        data = download(base + quote(name), min(MAX_FILE, remaining))
        remaining -= len(data)
        (stage / name).write_bytes(data)
    (stage / license_name).write_bytes(download(base + license_name, 128 * 1024))
    return ROOT / "google" / slug


def stage_font(stage, data, suffix):
    # Never use paths supplied by a ZIP. Identical copies share one file.
    if data[:4] not in (b"\x00\x01\x00\x00", b"OTTO", b"ttcf", b"true"):
        raise ValueError("Invalid font file. Nothing installed.")
    (stage / (hashlib.sha256(data).hexdigest() + suffix)).write_bytes(data)


def unpack(data, stage, remaining):
    count = 0
    with ZipFile(BytesIO(data)) as archive:
        if len(archive.infolist()) > 512:
            raise ValueError("Too many files in font archive.")
        for item in archive.infolist():
            path = Path(item.filename)
            suffix = path.suffix.lower()
            if item.is_dir() or "__MACOSX" in path.parts or path.name.startswith("."):
                continue
            if suffix not in EXTENSIONS and suffix != ".txt":
                continue
            limit = min(remaining, 256 * 1024 if suffix == ".txt" else MAX_FILE)
            if item.file_size > limit or item.flag_bits & 1:
                raise ValueError("Oversized or encrypted font archive entry.")
            with archive.open(item) as stream:
                contents = read_limited(stream, limit)
            remaining -= len(contents)
            if suffix == ".txt":
                (stage / f"notice-{hashlib.sha256(contents).hexdigest()}.txt").write_bytes(contents)
            else:
                stage_font(stage, contents, suffix)
                count += 1
    if not count:
        raise ValueError("No TTF, OTF or TTC files in the archive.")
    return remaining


def archive_files(source, slug, stage):
    if source == "1001 Fonts":
        page = f"https://www.1001fonts.com/{slug}-font.html"
        url = f"https://www.1001fonts.com/download/{slug}.zip"
    else:
        page = f"https://www.dafont.com/{slug}.font"
        url = "https://dl.dafont.com/dl/?f=" + slug.replace("-", "_")
    print(f"Check the font license at {page}")
    try:
        data = download(url, MAX_FILE, page)
    except HTTPError as error:
        if error.code == 404:
            return None
        raise
    if not data.startswith(b"PK"):
        return None
    unpack(data, stage, MAX_TOTAL)
    (stage / "source.txt").write_text(page + "\n")
    return ROOT / slug_for(source) / slug


def family_files(source, family, stage):
    slug = slug_for(family)
    for site in SOURCES:
        if source not in ("Auto", site):
            continue
        print(f"Looking for {family} on {site}")
        try:
            dest = google_files(slug, stage) if site == "Google Fonts" else archive_files(site, slug, stage)
        except OSError as error:
            # Never mix a partially downloaded family with another site's files.
            if source != "Auto" or any(stage.iterdir()):
                raise
            print(f"{site}: {error}")
            continue
        if dest:
            return dest
    raise ValueError(f"Could not download {family}. Check the name or choose another source.")


def local_files(paths, stage):
    remaining = MAX_TOTAL
    for path in paths:
        source = Path(path)
        suffix = source.suffix.lower()
        if suffix not in (*EXTENSIONS, ".zip") or not source.is_file():
            raise ValueError(f"Choose a TTF, OTF, TTC or ZIP file: {source}")
        with source.open("rb") as stream:
            data = read_limited(stream, MAX_FILE)
        if suffix == ".zip":
            remaining = unpack(data, stage, remaining)
        else:
            remaining -= len(data)
            if remaining < 0:
                raise ValueError("Font files exceed the size limit.")
            stage_font(stage, data, suffix)
    return ROOT / "local"


EDITORS = ("Premiere Pro", "After Effects")


def open_editors(proc):
    """Match the editor and its actual prefix. A shared Wine desktop needs one broadcast."""
    names = ("Adobe Premiere", "AfterFX.exe")
    targets = {}
    for pid in proc.iterdir():
        if not pid.name.isdecimal():
            continue
        try:
            if pid.stat().st_uid != os.getuid():
                continue
            name = (pid / "comm").read_text().strip()
            if name not in names:
                continue
            index = names.index(name)
            fields = (pid / "environ").read_bytes().split(b"\0")
            current = {k: os.fsdecode(v) for k, _, v in (s.partition(b"=") for s in fields)
                       if k in (b"WINEPREFIX", b"NUX_NETWORK_MODE")}
            configured = os.environ.get(f"NUX_FONT_PREFIX_{index}")
            if not configured or not current.get(b"WINEPREFIX"):
                continue
            prefix = Path(configured).resolve(strict=True)
            if not prefix.samefile(current[b"WINEPREFIX"]):
                continue
            mode = current.get(b"NUX_NETWORK_MODE")
            if mode not in ("online", "offline"):
                mode = os.environ[f"NUX_FONT_MODE_{index}"]
            wine = Path(os.environ[f"NUX_FONT_WINE_{index}"])
            targets.setdefault(prefix, (wine, mode, set()))[2].add(EDITORS[index])
        except (OSError, UnicodeError, RuntimeError):
            # The process may have exited between reading its name and its environment.
            continue
    return targets


def link_font(folder, font):
    key = hashlib.sha256(os.fsencode(font)).hexdigest()[:24]
    link = folder / f"NuxApps-{key}{font.suffix}"
    try:
        link.symlink_to(font)
    except FileExistsError:
        if not link.is_symlink() or link.readlink() != font:
            raise ValueError(f"Existing font name conflict: {link.name}")
        # A manual refresh should also wake directory watchers on a retry.
        with TemporaryDirectory(dir=folder) as staging:
            replacement = Path(staging) / link.name
            replacement.symlink_to(font)
            replacement.replace(link)
    return link.name


def notify_prefix(prefix, wine, mode, files, editors):
    # Expose the files to applications watching the Windows system font directory.
    # Keep one copy on Linux and never replace an existing Wine font.
    folder = prefix / "drive_c/windows/Fonts"
    if folder.resolve(strict=True) != folder or not (prefix / "system.reg").is_file():
        raise ValueError("Missing or redirected Windows Fonts directory")
    paths = []
    for font in files:
        name = link_font(folder, font)
        paths.append("C:\\windows\\Fonts\\" + name)

    env = dict(os.environ, WINEPREFIX=str(prefix), WINE_BIN_DIR=str(wine.parent),
               PATH=str(wine.parent) + os.pathsep + os.environ["PATH"], WINEDEBUG="-all")
    mask = sum(1 << i for i, name in enumerate(EDITORS) if name in editors)
    runner = [os.environ["NUX_FONT_RUN"], mode, wine]
    command = [*runner, os.environ["NUX_FONT_NOTIFY"], str(mask)]
    # Bound both the Windows command line and waits for an unresponsive Wine session.
    for start in range(0, len(paths), 256):
        try:
            subprocess.run([*command, *paths[start:start + 256]], env=env, timeout=12,
                           stdin=subprocess.DEVNULL, check=True)
        except subprocess.CalledProcessError as error:
            reasons = {3: "Can't open the Wine font registry", 4: "Windows rejected a font",
                       5: "Can't register a font in Wine", 9: "Premiere Pro didn't respond",
                       10: "After Effects didn't respond", 11: "Neither editor responded"}
            raise ValueError(reasons.get(error.returncode, f"Wine helper exited with {error.returncode}")) from error

    # AE 24.6+ can explicitly poll its shared Adobe Fonts directory. Only
    # dispatch the fixed script after a running AfterFX window has replied.
    if "After Effects" in editors and os.environ.get("NUX_FONT_AE"):
        ae = Path(os.environ["NUX_FONT_AE"])
        adobe = prefix / "drive_c/Program Files/Common Files/Adobe/Fonts"
        if adobe.resolve() != adobe or not ae.is_file():
            raise ValueError("Check the configured After Effects and Adobe Fonts paths")
        adobe.mkdir(parents=True, exist_ok=True)
        for font in files:
            link_font(adobe, font)
        script = "if (app.fonts && app.fonts.pollForAndPushNonSystemFontFoldersChanges) " \
                 "{ app.fonts.pollForAndPushNonSystemFontFoldersChanges(); }"
        subprocess.run([*runner, ae, "-s", script], env=env, cwd=ae.parent, timeout=12,
                       stdin=subprocess.DEVNULL, check=True)
        print("Requested an After Effects scan of the Adobe Fonts folder.")


def refresh_editors(files, proc=Path("/proc")):
    if not os.environ.get("NUX_FONT_NOTIFY"):
        print("[Fonts] Live refresh unavailable. See Activity.")
        return False
    targets = open_editors(proc)
    if not targets:
        print("[Fonts] No open editor found. Open Premiere Pro or After Effects and try again.")
        return True
    errors = []
    for prefix, (wine, mode, editors) in targets.items():
        label = " and ".join(sorted(editors))
        try:
            notify_prefix(prefix, wine, mode, files, editors)
            print(f"{label} responded to WM_FONTCHANGE.")
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            print(f"[WARN] Could not refresh {label}: {error}. Restart the editor if needed.")
            errors.append(str(error) if isinstance(error, ValueError) else f"Couldn't refresh {label}")
    if errors:
        print(f"[Fonts] {errors[0]}. See Activity.")
        return False
    names = " and ".join(sorted(name for _, _, editors in targets.values() for name in editors))
    count = "1 font file" if len(files) == 1 else f"{len(files)} font files"
    print(f"[Fonts] {count} registered. {names} responded. Reopen the font menu.")
    return True


def install(args):
    if args == ["refresh"]:
        fonts = sorted(p for p in ROOT.rglob("*") if p.suffix.lower() in EXTENSIONS
                       and p.is_file() and not p.is_symlink())
        if not fonts:
            raise ValueError("No NuxApps fonts installed yet.")
        if not refresh_editors(fonts):
            raise ValueError("Live font refresh unavailable. See Activity for details.")
        return
    with TemporaryDirectory(prefix="nuxapps-fonts-") as folder:
        stage = Path(folder)
        dest = local_files(args[1:], stage) if args[0] == "files" else family_files(*args, stage)
        files = sorted(stage.iterdir())
        for path in files:
            if path.suffix == ".txt":
                continue
            scan = subprocess.run(["fc-scan", "--format", "%{family[0]}\n", path],
                                  capture_output=True, text=True, timeout=15)
            if scan.returncode or not scan.stdout.strip():
                raise ValueError("Invalid font. No files installed.")
            print(f"Font: {scan.stdout.splitlines()[0]}")

        # Only the copy needs administrative privileges. Never run the downloader as root.
        print(f"Installing in {dest}. Approve the system prompt to continue.")
        subprocess.run(["pkexec", "/usr/bin/install", "-D", "-m", "0644", "-t", dest, "--", *files],
                       check=True)
        subprocess.run(["fc-cache", "-f", dest], check=True)
        print("Fonts installed for all users.")
        installed = [dest / p.name for p in files if p.suffix in EXTENSIONS]
        try:
            refresh_editors(installed)
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            print(f"[WARN] Could not check open editors: {error}")
            print("[Fonts] Installed. Could not check open editors. See Activity.")


if __name__ == "__main__":
    try:
        install(sys.argv[1:])
    except subprocess.CalledProcessError as error:
        if error.cmd[0] == "fc-cache":
            sys.exit("Fonts copied, but the font cache could not be refreshed.")
        sys.exit("Font installation cancelled or denied." if error.returncode in (126, 127)
                 else "Could not copy the fonts.")
    except (OSError, ValueError, BadZipFile, RuntimeError, subprocess.TimeoutExpired) as error:
        sys.exit(str(error))
