"""Search font sites, install and remove fonts for all users and refresh open editors."""

import base64
import fcntl
import gzip
import hashlib
import html
import json
import os
import re
import subprocess
import sys
import time
import unicodedata
from concurrent.futures import ThreadPoolExecutor
from difflib import SequenceMatcher
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import parse_qs, quote, quote_plus, unquote, unquote_plus, urljoin, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener
from zipfile import BadZipFile, ZipFile

ROOT = Path("/usr/local/share/fonts/nuxapps")
GOOGLE = "https://raw.githubusercontent.com/google/fonts/main"
SOURCES = ("Google Fonts", "1001 Fonts", "DaFont", "Font.Download", "FontSpace")
EXTENSIONS = (".ttf", ".otf", ".ttc")
FONT_STARTS = (b"\x00\x01\x00\x00", b"OTTO", b"ttcf", b"true")
MAX_FILE = 64 * 1024 * 1024
MAX_TOTAL = 256 * 1024 * 1024


class FontRedirects(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if urlsplit(newurl).scheme != "https":
            raise ValueError("The link leads to an address without encryption.")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def read_limited(stream, limit):
    data = stream.read(limit + 1)
    if len(data) > limit:
        raise ValueError("Font download exceeds the size limit.")
    return data


def download(url, limit, page=None, timeout=30):
    request = Request(url, headers={"User-Agent": "NuxApps/0.2", "Accept-Encoding": "gzip"})
    if page:
        request.add_header("Referer", page)
    with build_opener(FontRedirects()).open(request, timeout=timeout) as response:
        if response.headers.get("Content-Encoding") == "gzip":
            return read_limited(gzip.GzipFile(fileobj=response), limit)
        return read_limited(response, limit)


def slug_for(family):
    name = unicodedata.normalize("NFKD", family).encode("ascii", "ignore").decode()
    slug = re.sub("[^a-z0-9]+", "-", name.lower()).strip("-")
    if not slug or len(slug) > 100:
        raise ValueError("That link has no font name.")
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
    if data[:4] not in FONT_STARTS:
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


# ---- search ----

def plain(text):
    """Letters and digits only, so "LEMON-MILK" and "Lemon Milk" are the same name."""
    text = unicodedata.normalize("NFKD", text.replace("ı", "i")).casefold()
    return "".join(c for c in text if c.isalnum())


def clean(markup):
    return " ".join(html.unescape(re.sub(r"<[^>]*>", " ", markup)).split())


def first(pattern, text):
    match = re.search(pattern, text, re.DOTALL)
    return match[1] if match else ""


def google_list():
    """All families with their popularity, kept for a day: the list is large."""
    cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "nuxapps/google-fonts.json"
    try:
        if 0 <= time.time() - cache.stat().st_mtime < 86400:
            return json.loads(cache.read_text())
    except (OSError, ValueError):
        pass
    data = json.loads(download("https://fonts.google.com/metadata/fonts", 32 * 1024 * 1024, timeout=12))
    families = [[f["family"], ", ".join(f.get("designers", [])[:2]), f.get("popularity", 99999)]
                for f in data["familyMetadataList"] if f.get("isOpenSource", True)]
    try:
        cache.parent.mkdir(parents=True, exist_ok=True)
        part = cache.with_suffix(f".{os.getpid()}")
        part.write_text(json.dumps(families))
        part.replace(cache)
    except OSError:
        pass
    return families


def search_google(query):
    words = [plain(w) for w in query.split()]
    found = sorted((f for f in google_list() if plain(query) in plain(f[0]) or all(w in plain(f[0]) for w in words)),
                   key=lambda f: f[2])
    return [(name, author, "Free", "https://fonts.google.com/specimen/" + quote_plus(name), "")
            for name, author, _ in found]


def search_1001(query):
    page = download("https://www.1001fonts.com/search.html?search=" + quote_plus(query), 4 * 1024 * 1024, timeout=12)
    found = []
    for item in page.decode("utf-8", "replace").split('class="font-list-item')[1:]:
        slug = first(r'href="?/download/([a-z0-9-]+)\.zip', item)
        name = clean(first(r'class="font-title[^>]*>(.*?)<small', item))
        if slug and name:
            found.append((name, clean(first(r"rel=\"?author\"?>(.*?)</a>", item)),
                          clean(html.unescape(first(r'title="This font is ([^"]*)"', item))).capitalize(),
                          f"https://www.1001fonts.com/{slug}-font.html",
                          urljoin("https://www.1001fonts.com/", first(r'<img src="?([^ ">]+\.png)', item))))
    return found


def search_dafont(query):
    page = download("https://www.dafont.com/search.php?q=" + quote_plus(query, encoding="cp1252", errors="replace"),
                    4 * 1024 * 1024, timeout=12)
    found = []
    for item in page.decode("cp1252", "replace").split('class="lv1left dfbg"')[1:]:
        title = re.sub(r'<span[^>]*class="contain".*?</span>', "", first(r">(.*?)</div>", item), flags=re.DOTALL)
        name, _, author = title.partition(' by <a')
        link = first(r'href="([a-z0-9-]+\.font)', item)
        if link and "dl.dafont.com" in item:
            # Letters of the query are marked inside the name, so tags must not become spaces.
            name = " ".join(html.unescape(re.sub(r"<[^>]*>", "", name)).split())
            found.append((name, clean(first(r">(.*?)</a>", author)), clean(first(r"#copyright\">(.*?)</a>", item)),
                          "https://www.dafont.com/" + link,
                          urljoin("https://www.dafont.com/", first(r"background-image:url\(([^)]+\.png)\)", item))))
    return found


def search_font_download(query):
    page = download("https://font.download/search?q=" + quote_plus(query), 4 * 1024 * 1024, timeout=12)
    found = []
    for item in page.decode("utf-8", "replace").split('class="font-list-item')[1:]:
        slug = first(r"/dl/font/([a-z0-9-]+)\.zip", item)
        # The site names who uploaded a font, not who made it, and no license.
        if slug:
            found.append((clean(first(r"<h5>(.*?)</h5>", item)), "", "", "https://font.download/font/" + slug,
                          urljoin("https://font.download/", first(r'<img class="font-image.*?src="([^"]+)"', item))))
    return found


def search_fontspace(query):
    page = download("https://www.fontspace.com/search?q=" + quote_plus(query), 4 * 1024 * 1024, timeout=12)
    found = []
    for item in page.decode("utf-8", "replace").split('class="font-container"')[1:]:
        link = first(r'href="(/[^"]+-font-f[0-9]+)"', item)
        if link and "/get/family/" in item:
            found.append((clean(first(r'class="font-name"[^>]*>(.*?)</a>', item)),
                          clean(first(r'rel="author"[^>]*>(.*?)</a>', item)),
                          clean(first(r'class="text-bold[^>]*>(.*?)</span>', item)),
                          "https://www.fontspace.com" + link,
                          html.unescape(first(r'<img src="(https://see\.fontimg\.com/[^"]+)"', item))))
    return found


SEARCH = dict(zip(SOURCES, (search_google, search_1001, search_dafont, search_font_download, search_fontspace)))


def rank(query, name):
    query, name = plain(query), plain(name)
    return 0 if name == query else 1 if name.startswith(query) else 2 if query in name else 3


def preview(url):
    try:
        data = download(url, 512 * 1024, timeout=6) if url else b""
        return base64.b64encode(data).decode() if data.startswith((b"\x89PNG", b"\xff\xd8\xff")) else ""
    except (OSError, ValueError):
        return ""


def likeness(query, name):
    return SequenceMatcher(None, plain(query), plain(name)).ratio()


def search(source, query):
    """Prints a line for each font: name, author, license, site, link, picture."""
    sites = [s for s in SOURCES if source in ("Auto", s)]

    def ask(site, near=False):
        try:
            if not near:
                # Some sites also search descriptions, which brings fonts with unrelated names.
                words = [plain(w) for w in query.split()]
                return [f for f in SEARCH[site](query) if any(w in plain(f[0]) for w in words)][:30], None
            # Nothing has that name. Keep the similar ones of all Google fonts and, on
            # the other sites, of the fonts that start alike.
            fonts = SEARCH[site]("" if site == "Google Fonts" else plain(query)[:4 if len(query) < 8 else 5])
            return [f for f in fonts if likeness(query, f[0]) > 0.7], None
        except (OSError, ValueError, KeyError) as error:
            return [], error

    with ThreadPoolExecutor(12) as pool:
        found, silent = [], []
        answers = list(pool.map(ask, sites))
        near = len(plain(query)) > 4 and not any(fonts for fonts, _ in answers)
        if near:
            answers = list(pool.map(lambda site: ask(site, True), sites))
        for site, (fonts, error) in zip(sites, answers):
            if error:
                silent.append(site)
                print(f"{site}: {error}", file=sys.stderr)
            # The best of each site come first, in place of one site after the other.
            score = (lambda f: -likeness(query, f[0])) if near else (lambda f: rank(query, f[0]))
            fonts.sort(key=score)
            found += [(score(f), place, site, f) for place, f in enumerate(fonts)]
        found = sorted(found, key=lambda f: f[:2])[:30]
        pictures = pool.map(preview, [f[3][4] for f in found])
        for (_, _, site, (name, author, license_name, link, _)), picture in zip(found, pictures):
            fields = (name, author, license_name, site, link, picture)
            print("\t".join(" ".join(f.split()) for f in fields))
    if silent:
        print("!" + " and ".join(silent))


# ---- links ----

def archive_files(site, slug, url, page, stage):
    print(f"Check the font license at {page}")
    data = download(url, MAX_FILE, page)
    if not data.startswith(b"PK"):
        raise ValueError(f"{site} does not give this font to programs. Download it in your browser, then drop the ZIP here.")
    unpack(data, stage, MAX_TOTAL)
    (stage / "source.txt").write_text(page + "\n")
    return ROOT / slug_for(site) / slug_for(slug)


def google_link(url, stage):
    fields = parse_qs(url.query)
    names = [n for key in ("family", "selection.family") for value in fields.get(key, []) for n in value.split("|")]
    path = re.search(r"/specimen/([^/]+)", url.path)
    if path:
        names = [unquote_plus(path[1])]
    names = sorted({n.split(":")[0].strip() for n in names} - {""})
    if len(names) != 1:
        raise ValueError("Open one font on Google Fonts and copy the link of its page.")
    print(f"Looking for {names[0]} on Google Fonts")
    dest = google_files(slug_for(names[0]), stage)
    if not dest:
        raise ValueError(f"Google Fonts does not have {names[0]}.")
    return dest


def only_download(site, page, pattern):
    """The one download on the page of a font. Lists and searches have more."""
    found = set(re.findall(pattern, download(page, 4 * 1024 * 1024).decode("cp1252", "replace")))
    if len(found) != 1:
        raise ValueError(f"Open one font on {site} and copy the link of its page.")
    return unquote(found.pop())


def dafont_link(url, stage):
    if url.hostname == "dl.dafont.com":
        slug, page = (parse_qs(url.query).get("f") or [""])[0], url.geturl()
    else:
        page = url.geturl()
        slug = only_download("DaFont", page, r"dl\.dafont\.com/dl/\?f=([^\"&]+)")
    return archive_files("DaFont", slug, "https://dl.dafont.com/dl/?f=" + quote(slug), page, stage)


def link_1001(url, stage):
    slug = re.search(r"/(?:download/([a-z0-9-]+)\.zip|([a-z0-9-]+)-font\.html)$", url.path)
    if not slug:
        raise ValueError("Open one font on 1001 Fonts and copy the link of its page.")
    slug = slug[1] or slug[2]
    return archive_files("1001 Fonts", slug, f"https://www.1001fonts.com/download/{slug}.zip",
                         f"https://www.1001fonts.com/{slug}-font.html", stage)


def font_download_link(url, stage):
    slug = re.match(r"/(?:dl/)?font/([a-z0-9-]+)(?:\.zip)?/?$", url.path)
    if not slug:
        raise ValueError("Open one font on Font.Download and copy the link of its page.")
    return archive_files("Font.Download", slug[1], f"https://font.download/dl/font/{slug[1]}.zip",
                         f"https://font.download/font/{slug[1]}", stage)


def fontspace_link(url, stage):
    page = url.geturl()
    family = re.match(r"/get/family/([a-z0-9]+)$", url.path)
    family = family[1] if family else only_download("FontSpace", page, r"/get/family/([a-z0-9]+)")
    name = re.match(r"/(.+)-font-f[0-9]+$", url.path)
    return archive_files("FontSpace", name[1] if name else family, "https://www.fontspace.com/get/family/" + family, page, stage)


def file_link(url, stage):
    """Any other link must lead to the font or ZIP itself."""
    if url.hostname == "github.com":
        url = url._replace(path=url.path.replace("/blob/", "/raw/", 1))
    print(f"Downloading {url.geturl()}")
    data = download(url.geturl(), MAX_FILE)
    if data.startswith(b"PK"):
        unpack(data, stage, MAX_TOTAL)
    elif data[:4] in FONT_STARTS:
        stage_font(stage, data, {b"OTTO": ".otf", b"ttcf": ".ttc"}.get(data[:4], ".ttf"))
    elif data[:4] in (b"wOFF", b"wOF2"):
        raise ValueError("That is a web font (WOFF). Look for a TTF or OTF of it.")
    else:
        raise ValueError("There is no font at that link. Use the page of a font on one of the listed sites, "
                         "or a link to a TTF, OTF or ZIP file.")
    (stage / "source.txt").write_text(url.geturl() + "\n")
    return ROOT / "web" / slug_for(unquote(Path(url.path).stem) or url.hostname)[:100]


def link_files(link, stage):
    url = urlsplit(link if "://" in link else "https://" + link)
    if url.scheme not in ("http", "https") or not url.hostname:
        raise ValueError("That is not a web link.")
    url = url._replace(scheme="https")
    host = url.hostname.removeprefix("www.")
    handler = {"fonts.google.com": google_link, "fonts.googleapis.com": google_link, "dafont.com": dafont_link,
               "dl.dafont.com": dafont_link, "1001fonts.com": link_1001, "font.download": font_download_link,
               "fontspace.com": fontspace_link}.get(host, file_link)
    try:
        return handler(url, stage)
    except HTTPError as error:
        raise ValueError("That font is not there any more." if error.code in (404, 410)
                         else f"{host} answered with error {error.code}. Try again later.") from error


# ---- installation ----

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
                mode = os.environ.get(f"NUX_FONT_MODE_{index}", "online")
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


def drop_links(folder):
    """Takes away the links to fonts that are not on Linux any more."""
    for link in folder.glob("NuxApps-*"):
        if link.is_symlink() and not link.exists():
            link.unlink(missing_ok=True)


def notify_prefix(prefix, wine, mode, files, editors):
    # Expose the files to applications watching the Windows system font directory.
    # Keep one copy on Linux and never replace an existing Wine font.
    folder = prefix / "drive_c/windows/Fonts"
    if folder.resolve(strict=True) != folder or not (prefix / "system.reg").is_file():
        raise ValueError("Missing or redirected Windows Fonts directory")
    drop_links(folder)
    paths = []
    for font in files:
        name = link_font(folder, font)
        paths.append("C:\\windows\\Fonts\\" + name)

    env = dict(os.environ, WINEPREFIX=str(prefix), WINE_BIN_DIR=str(wine.parent),
               PATH=str(wine.parent) + os.pathsep + os.environ["PATH"], WINEDEBUG="-all")
    mask = sum(1 << i for i, name in enumerate(EDITORS) if name in editors)
    # nux-fonts already runs in the editor's network mode and needs no runner.
    runner = [os.environ["NUX_FONT_RUN"], mode, wine] if "NUX_FONT_RUN" in os.environ else [wine]
    command = [*runner, os.environ["NUX_FONT_NOTIFY"], str(mask)]
    # Bound both the Windows command line and waits for an unresponsive Wine session.
    for start in range(0, len(paths), 256):
        try:
            subprocess.run([*command, *paths[start:start + 256]], env=env, timeout=12,
                           stdin=subprocess.DEVNULL, check=True)
        except subprocess.CalledProcessError as error:
            reasons = {3: "Can't open the Wine font registry", 4: "Windows rejected a font",
                       5: "Can't register a font in Wine", 9: "Premiere Pro did not reload its fonts",
                       10: "After Effects did not reload its fonts", 11: "Neither editor reloaded its fonts"}
            raise ValueError(reasons.get(error.returncode, f"Wine helper exited with {error.returncode}")) from error


def refresh_editors(files, proc=Path("/proc")):
    if not os.environ.get("NUX_FONT_NOTIFY"):
        print("[Fonts] Installed. Restart Premiere Pro or After Effects to see it.")
        return False
    failed, ready = [], set()
    for prefix, (wine, mode, editors) in open_editors(proc).items():
        label = " and ".join(sorted(editors))
        try:
            # NuxApps and nux-fonts can see the same new font. One at a time in an editor.
            turn = os.open(prefix / "drive_c/windows/Fonts", os.O_RDONLY)
            try:
                fcntl.flock(turn, fcntl.LOCK_EX)
                notify_prefix(prefix, wine, mode, files, editors)
            finally:
                os.close(turn)
            ready |= editors
            print(f"Refreshed the font list of {label}.")
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
            print(f"[WARN] Could not refresh {label}: {error}")
            failed.append(label)
    if failed:
        print(f"[Fonts] Installed. Save your project and restart {' and '.join(failed)} to see it.")
        return False
    if ready:
        print(f"[Fonts] Ready in {' and '.join(sorted(ready))}. Open the font menu again to see it.")
    else:
        print("[Fonts] Ready. You will see it when you open Premiere Pro or After Effects.")
    return True


def family_of(path):
    scan = subprocess.run(["fc-scan", "--format", "%{family[0]}\n", path],
                          capture_output=True, text=True, timeout=15)
    return scan.stdout.splitlines()[0].strip() if not scan.returncode and scan.stdout.strip() else None


def installed():
    """What NuxApps installed: {(folder, family): files}. A download is one entry, whatever its files are
    called inside. Files of the user all share one folder and go by family."""
    if not ROOT.is_dir():
        return {}
    scan = subprocess.run(["fc-scan", "--format", "%{file}\t%{family[0]}\n", ROOT],
                          capture_output=True, text=True, timeout=60)
    fonts = {}
    for line in scan.stdout.splitlines():
        file, _, family = line.partition("\t")
        path = Path(file)
        # A TTC has one line for each font in it.
        fonts.setdefault(path, family.strip() or path.stem)
    found = {}
    for path, family in fonts.items():
        folder = path.parent.relative_to(ROOT)
        if len(folder.parts) in (1, 2):
            found.setdefault((str(folder), family if len(folder.parts) == 1 else ""), []).append((path, family))
    return {(folder, family or min((f for _, f in files), key=lambda f: (len(f), f))): [p for p, _ in files]
            for (folder, family), files in found.items()}


def list_installed():
    sites = {slug_for(site): site for site in SOURCES}
    for (folder, family), files in sorted(installed().items(), key=lambda i: (i[0][1].casefold(), i[0][0])):
        print(folder, family, len(files), sites.get(folder.split("/")[0], ""), sep="\t")


def remove(folder, family):
    files = installed().get((folder, family))
    if not files:
        raise ValueError(f"{family} is not installed any more.")
    path = ROOT / folder
    if path.resolve(strict=True) != path or ROOT not in path.parents:
        raise ValueError("Redirected font folder. Nothing removed.")
    # A download, or the last of the user's own files, takes its folder along with the license texts.
    whole = "/" in folder or not any(p.is_file() and p not in files and p.suffix.lower() in EXTENSIONS for p in path.iterdir())
    print(f"Removing {family}. Approve the system prompt to continue.")
    subprocess.run(["pkexec", "/usr/bin/rm", "-rf" if whole else "-f", "--", *([path] if whole else files)], check=True)
    subprocess.run(["fc-cache", ROOT], check=False)
    for index in range(len(EDITORS)):
        windows = os.environ.get(f"NUX_FONT_PREFIX_{index}")
        if windows:
            drop_links(Path(windows) / "drive_c/windows/Fonts")
    print(f"{family} is removed. An editor that is open shows it until you restart it.")


def install(args):
    if args[0] == "search":
        return search(args[1], args[2])
    if args[0] == "list":
        return list_installed()
    if args[0] == "remove":
        return remove(args[1], args[2])
    if args[0] == "added":
        # nux-fonts saw these appear in the system's font folders.
        fonts = [Path(p) for p in args[1:] if family_of(p)]
        if fonts:
            print(f"New: {', '.join(map(str, fonts))}")
            refresh_editors(fonts)
        return
    if args == ["refresh"]:
        fonts = sorted(p for p in ROOT.rglob("*") if p.suffix.lower() in EXTENSIONS
                       and p.is_file() and not p.is_symlink())
        if not fonts:
            raise ValueError("No NuxApps fonts installed yet.")
        if not refresh_editors(fonts):
            raise ValueError("Could not refresh the open editors. Save your project and restart them.")
        return
    with TemporaryDirectory(prefix="nuxapps-fonts-") as folder:
        stage = Path(folder)
        dest = local_files(args[1:], stage) if args[0] == "files" else link_files(args[1], stage)
        files = sorted(stage.iterdir())
        for path in files:
            if path.suffix == ".txt":
                continue
            family = family_of(path)
            if not family:
                raise ValueError("Invalid font. No files installed.")
            print(f"Font: {family}")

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
            print("[Fonts] Installed. Restart Premiere Pro or After Effects to see it.")


if __name__ == "__main__":
    try:
        install(sys.argv[1:])
    except subprocess.CalledProcessError as error:
        if error.cmd[0] == "fc-cache":
            sys.exit("Fonts copied, but the font list could not be refreshed.")
        removal = sys.argv[1] == "remove"
        if error.returncode in (126, 127):
            sys.exit("Font removal cancelled or denied." if removal else "Font installation cancelled or denied.")
        sys.exit("Could not remove the font." if removal else "Could not copy the fonts.")
    except (OSError, ValueError, BadZipFile, RuntimeError, subprocess.TimeoutExpired) as error:
        sys.exit(str(error))
