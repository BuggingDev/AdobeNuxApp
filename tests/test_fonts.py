"""Offline checks for the embedded font installer. No privilege prompt or network."""

import os
import shutil
import subprocess
import tempfile
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import BytesIO, StringIO
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError
from zipfile import ZipFile

from src import fonts


def archive(entries):
    data = BytesIO()
    with ZipFile(data, "w") as z:
        for name, content in entries.items():
            z.writestr(name, content)
    return data.getvalue()


class Fonts(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.stage = Path(tmp.name)

    def test_google_link_includes_styles_and_license(self):
        metadata = b'  filename: "Inter[wght].ttf"\n  filename: "Inter-Italic[wght].ttf"\n'
        for link in ("https://fonts.google.com/specimen/Inter?query=int", "fonts.google.com/specimen/Inter",
                     "https://fonts.googleapis.com/css2?family=Inter:wght@400;700&display=swap"):
            with patch.object(fonts, "download", side_effect=[metadata, b"first", b"second", b"license"]) as get:
                dest = fonts.link_files(link, self.stage)
            self.assertEqual(dest, fonts.ROOT / "google/inter")
            self.assertIn("Inter%5Bwght%5D.ttf", get.call_args_list[1].args[0])
            self.assertEqual((self.stage / "OFL.txt").read_bytes(), b"license")

    def test_1001_link(self):
        data = archive({"a/font.TTF": b"\0\1\0\0test", "license.txt": b"license", "run.exe": b"skip"})
        with patch.object(fonts, "download", return_value=data) as get:
            dest = fonts.link_files("http://www.1001fonts.com/open-sans-font.html#license", self.stage)
        self.assertEqual(dest, fonts.ROOT / "1001-fonts/open-sans")
        get.assert_called_once_with("https://www.1001fonts.com/download/open-sans.zip",
                                    fonts.MAX_FILE, "https://www.1001fonts.com/open-sans-font.html")
        self.assertEqual(sorted(p.suffix for p in self.stage.iterdir()), [".ttf", ".txt", ".txt"])

    def test_dafont_link_takes_the_name_from_the_page(self):
        page = b'<a class="dl" href="//dl.dafont.com/dl/?f=lemon_milk" rel="nofollow">'
        data = archive({"../../escape.otf": b"OTTOtest", "__MACOSX/._junk.otf": b"ignore"})
        with patch.object(fonts, "download", side_effect=[page, data]) as get:
            dest = fonts.link_files("https://www.dafont.com/fr/lemon-milk.font?text=a", self.stage)
        self.assertEqual(dest, fonts.ROOT / "dafont/lemon-milk")
        self.assertEqual(get.call_args.args[0], "https://dl.dafont.com/dl/?f=lemon_milk")
        self.assertEqual(len(list(self.stage.glob("*.otf"))), 1)
        self.assertFalse((self.stage / "escape.otf").exists())

    def test_font_download_and_fontspace_links(self):
        data = archive({"a.ttf": b"\0\1\0\0test"})
        with patch.object(fonts, "download", return_value=data) as get:
            self.assertEqual(fonts.link_files("font.download/font/lemon-milk", self.stage), fonts.ROOT / "font-download/lemon-milk")
        self.assertEqual(get.call_args.args[0], "https://font.download/dl/font/lemon-milk.zip")
        with patch.object(fonts, "download", side_effect=[b'<a href="/get/family/3w797" download="">', data]) as get:
            dest = fonts.link_files("https://www.fontspace.com/lemon-milk-font-f44669", self.stage)
        self.assertEqual(dest, fonts.ROOT / "fontspace/lemon-milk")
        self.assertEqual(get.call_args.args[0], "https://www.fontspace.com/get/family/3w797")

    def test_links_without_one_font_explain_themselves(self):
        two = b'dl.dafont.com/dl/?f=a" dl.dafont.com/dl/?f=b"'
        for link, answer, words in (("https://www.dafont.com/search.php?q=milk", two, "Open one font"),
                                    ("https://fonts.google.com/", b"", "Open one font"),
                                    ("https://font.download/search?q=milk", b"", "Open one font"),
                                    ("https://www.fontspace.com/search?q=milk", b'/get/family/a" /get/family/b"', "Open one font"),
                                    ("https://www.1001fonts.com/a-font.html", b"<html>", "browser"),
                                    ("https://example.org/page", b"<html>", "no font at that link"),
                                    ("https://example.org/a.woff2", b"wOF2....", "web font"),
                                    ("https://example.org/gone.ttf", HTTPError("", 404, "", {}, None), "not there any more"),
                                    ("ftp://example.org/a.ttf", b"", "not a web link")):
            with self.subTest(link), patch.object(fonts, "download", side_effect=[answer]):
                with self.assertRaisesRegex(ValueError, words):
                    fonts.link_files(link, self.stage)
        self.assertEqual(list(self.stage.iterdir()), [])

    def test_direct_links(self):
        with patch.object(fonts, "download", return_value=b"OTTOdata") as get:
            dest = fonts.link_files("https://github.com/a/b/blob/main/My%20Font.otf", self.stage)
        self.assertEqual(get.call_args.args[0], "https://github.com/a/b/raw/main/My%20Font.otf")
        self.assertEqual(dest, fonts.ROOT / "web/my-font")
        self.assertEqual(len(list(self.stage.glob("*.otf"))), 1)

    def search(self, query, pages, source="Auto"):
        def download(url, *args, **kwargs):
            answer = next((v for k, v in pages.items() if k in url), b"")
            if isinstance(answer, Exception):
                raise answer
            return answer
        out = StringIO()
        with patch.object(fonts, "download", download), redirect_stdout(out), redirect_stderr(StringIO()), \
                patch.dict("os.environ", {"XDG_CACHE_HOME": str(self.stage)}):
            fonts.install(["search", source, query])
        return [line.split("\t") for line in out.getvalue().splitlines()]

    GOOGLE = b'{"familyMetadataList": [{"family": "Lemon", "designers": ["A"], "popularity": 5}]}'
    DAFONT = ('<div class="lv1left dfbg"><span class="highlight">Milk</span>y&nbsp;<span title="Euro" class="contain">&euro;</span>'
              '  by <a href="x.d1">J\xf6</a></div><a target="_blank" href="./faq.php#copyright">100% Free</a>'
              '<a class="dl" href="//dl.dafont.com/dl/?f=milky">D</a><div style="background-image:url(/img/p.png)">'
              '<a href="milky.font"></a></div>').encode("cp1252")
    FONTS_1001 = (b'<li class="font-list-item font-preview"><span class="font-title muted-label" id=a>Lemon Milk<small><a rel=author>B</a></small>'
                  b'<a title="This font is free for&lt;br&gt;personal use"></a><a href=/download/lemon-milk.zip></a><img src=//st.test/a.png>'
                  b'<li class="font-list-item font-preview"><span class="font-title">Swamp<small></small><a href=/download/swamp.zip></a>')

    FONT_DOWNLOAD = (b'<div class="font-list-item mb-4"><h5><a href="https://font.download/font/milk-tea">\n Milk Tea </a></h5>'
                     b'<img class="font-image " width="825"\n src="https://font.download/images/1/p.jpg"/>'
                     b'<a href="https://font.download/dl/font/milk-tea.zip">')
    FONTSPACE = (b'<div class="font-container" style=""><a href="/milk-font-f12" title="" class="font-name">MILK</a>'
                 b'<a href="/m" itemprop="author" rel="author">marsnev</a><span title="x" class="text-bold buffer1-right"> Personal Use Free </span>'
                 b'<img src="https://see.fontimg.com/api/a.png?r=fs&amp;h=65"><a href="/get/family/3w"></a></div>'
                 b'<div class="font-container"><a href="/food-font-f1" class="font-name">Food</a><a href="/get/family/4x"></a></div>')

    def test_search_reads_font_download_and_fontspace(self):
        pages = {"font.download/search": self.FONT_DOWNLOAD, "p.jpg": b"\xff\xd8\xffx",
                 "fontspace.com/search": self.FONTSPACE, "a.png?r=fs&h=65": b"\x89PNGx"}
        self.assertEqual(self.search("milk", pages, "Font.Download"),
                         [["Milk Tea", "", "", "Font.Download", "https://font.download/font/milk-tea", "/9j/eA=="]])
        self.assertEqual(self.search("milk", pages, "FontSpace"),
                         [["MILK", "marsnev", "Personal Use Free", "FontSpace", "https://www.fontspace.com/milk-font-f12", "iVBOR3g="]])

    def test_search_lists_all_sites_with_the_best_name_first(self):
        found = self.search("Lemon MILK", {"metadata": self.GOOGLE, "1001fonts.com/search": self.FONTS_1001,
                                           "dafont.com/search": self.DAFONT, ".png": b"\x89PNGx"})
        self.assertEqual(found, [
            ["Lemon Milk", "B", "Free for personal use", "1001 Fonts", "https://www.1001fonts.com/lemon-milk-font.html", "iVBOR3g="],
            ["Milky", "J\xf6", "100% Free", "DaFont", "https://www.dafont.com/milky.font", "iVBOR3g="]])

    def test_search_survives_a_silent_site_and_a_misspelled_name(self):
        pages = {"metadata": self.GOOGLE, "1001fonts.com": OSError("down"), "dafont.com": b""}
        self.assertEqual(self.search("lemmon", pages), [
            ["Lemon", "A", "Free", "Google Fonts", "https://fonts.google.com/specimen/Lemon", ""], ["!1001 Fonts"]])
        self.assertEqual(self.search("zzqq", pages, "DaFont"), [])

    def test_invalid_or_large_packages_never_prompt(self):
        for contents in ({"setup.exe": b"x"}, {"fake.ttf": b"html"}, {"large.ttf": b"OTTO" * 5}):
            with patch.object(fonts, "download", return_value=archive(contents)), \
                    patch.object(fonts, "MAX_TOTAL", 10), patch.object(subprocess, "run") as run:
                with self.assertRaises(ValueError):
                    fonts.install(["link", "https://example.org/a.zip"])
                run.assert_not_called()

    def test_local_zip_and_font_share_one_size_limit(self):
        local = self.stage / "one.TTF"
        local.write_bytes(b"\0\1\0\0example")
        package = self.stage / "two.ZIP"
        package.write_bytes(archive({"dir/two.otf": b"OTTOdata", "ignored.exe": b"program"}))
        stage = self.stage / "batch"
        stage.mkdir()
        paths = [local, package]
        self.assertEqual(fonts.local_files(paths, stage), fonts.ROOT / "local")
        self.assertEqual(sorted(p.suffix for p in stage.iterdir()), [".otf", ".ttf"])
        with patch.object(fonts, "MAX_TOTAL", 14), patch.object(subprocess, "run") as run:
            with self.assertRaises(ValueError):
                fonts.install(["files", *paths])
            run.assert_not_called()

    def test_real_font_and_cache_in_private_directory(self):
        sample = subprocess.check_output(["fc-match", "--format=%{file}", "sans"], text=True)
        run = subprocess.run
        dest = self.stage / "fonts"
        commands = []

        def unprivileged(args, **kwargs):
            commands.append(args[0])
            if args[0] == "pkexec":
                self.assertEqual(args[1:7], ["/usr/bin/install", "-D", "-m", "0644", "-t", dest / "local"])
                args = args[1:]
            return run(args, **kwargs)

        with patch.object(fonts, "ROOT", dest), patch.object(subprocess, "run", unprivileged), \
                patch.dict("os.environ", {"XDG_CACHE_HOME": str(self.stage / "cache")}), \
                patch.object(fonts, "refresh_editors", return_value=False) as refresh:
            fonts.install(["files", sample])
            refresh.assert_called_once_with([next((dest / "local").iterdir())])
        self.assertEqual(commands, ["fc-scan", "pkexec", "fc-cache"])
        self.assertEqual(next((dest / "local").iterdir()).read_bytes(), Path(sample).read_bytes())

    def test_cancelled_install_does_not_refresh_editors(self):
        source = self.stage / "Example.otf"
        source.write_bytes(b"OTTOdata")
        scan = subprocess.CompletedProcess(["fc-scan"], 0, stdout="Example\n")
        denied = subprocess.CalledProcessError(126, ["pkexec"])
        with patch.object(subprocess, "run", side_effect=[scan, denied]), \
                patch.object(fonts, "refresh_editors") as refresh:
            with self.assertRaises(subprocess.CalledProcessError):
                fonts.install(["files", str(source)])
            refresh.assert_not_called()

    def test_invalid_sfnt_rejected_by_fontconfig(self):
        source = self.stage / "fake.otf"
        source.write_bytes(b"OTTOgarbage")
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 1)) as run:
            with self.assertRaisesRegex(ValueError, "Invalid font"):
                fonts.install(["files", str(source)])
            self.assertEqual(run.call_count, 1)
            self.assertEqual(run.call_args.args[0][0], "fc-scan")


class InstalledFonts(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve() / "nuxapps"
        for name in ("local/a.ttf", "local/b.otf", "local/c.ttf", "local/notice-1.txt", "dafont/milk/x.ttf",
                     "dafont/milk/y.ttf", "dafont/milk/source.txt"):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("x")
        families = {"a.ttf": "Mine", "b.otf": "Mine", "c.ttf": "Other", "x.ttf": "Milk Bold", "y.ttf": "Milk"}
        self.commands = []

        def run(command, **_):
            command = [str(c) for c in command]
            self.commands.append(command)
            if command[0] == "fc-scan":
                lines = [f"{p}\t{families[p.name]}\n" for p in sorted(self.root.rglob("*")) if p.name in families]
                return subprocess.CompletedProcess(command, 0, "".join(lines + lines[:1]), "")
            if command[0] == "pkexec":
                self.assertEqual(command[1], "/usr/bin/rm")
                for path in command[4:]:
                    self.delete(Path(path))
            return subprocess.CompletedProcess(command, 0, "", "")

        for target in (patch.object(fonts, "ROOT", self.root), patch.object(fonts.subprocess, "run", side_effect=run)):
            target.start()
            self.addCleanup(target.stop)

    def delete(self, path):
        self.assertIn(self.root, path.parents)
        shutil.rmtree(path) if path.is_dir() else path.unlink()

    def call(self, *args):
        with redirect_stdout(StringIO()) as out:
            fonts.install(list(args))
        return out.getvalue()

    def test_a_download_is_one_entry_and_own_files_go_by_family(self):
        self.assertEqual(self.call("list"), "dafont/milk\tMilk\t2\tDaFont\nlocal\tMine\t2\t\nlocal\tOther\t1\t\n")

    def test_removal_takes_only_that_font(self):
        self.call("remove", "local", "Mine")
        self.assertEqual(sorted(p.name for p in (self.root / "local").iterdir()), ["c.ttf", "notice-1.txt"])
        self.call("remove", "dafont/milk", "Milk")
        self.assertFalse((self.root / "dafont/milk").exists())
        self.call("remove", "local", "Other")
        self.assertFalse((self.root / "local").exists())
        with self.assertRaisesRegex(ValueError, "not installed any more"):
            self.call("remove", "local", "Other")

    def test_nothing_outside_the_font_folder_can_be_removed(self):
        for folder in ("..", "../..", "/etc", "dafont", ""):
            with self.assertRaisesRegex(ValueError, "not installed any more"):
                self.call("remove", folder, "Milk")
        outside = self.root.parent / "outside"
        (self.root / "dafont/milk").rename(outside)
        (self.root / "dafont/milk").symlink_to(outside)
        with patch.object(fonts, "installed", return_value={("dafont/milk", "Milk"): [outside / "x.ttf"]}), \
                self.assertRaisesRegex(ValueError, "Redirected"):
            self.call("remove", "dafont/milk", "Milk")
        self.assertFalse([c for c in self.commands if c[0] == "pkexec"])

    def test_wine_links_of_a_removed_font_go_too(self):
        folder = self.root.parent / "prefix/drive_c/windows/Fonts"
        folder.mkdir(parents=True)
        (folder / "NuxApps-1.ttf").symlink_to(self.root / "dafont/milk/x.ttf")
        (folder / "NuxApps-2.ttf").symlink_to(self.root / "local/a.ttf")
        with patch.dict(os.environ, {"NUX_FONT_PREFIX_0": str(self.root.parent / "prefix")}):
            self.call("remove", "dafont/milk", "Milk")
        self.assertEqual([p.name for p in folder.iterdir()], ["NuxApps-2.ttf"])


class LiveFontRefresh(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.proc = self.root / "proc"
        self.proc.mkdir()
        self.font = self.root / "New Font.ttf"
        self.font.write_bytes(b"font")
        self.env = patch.dict("os.environ", {"NUX_FONT_RUN": "nux-run", "NUX_FONT_NOTIFY": "font-change.exe"})
        self.env.start()
        self.addCleanup(self.env.stop)

    def editor(self, index, name, running=True, mode="offline"):
        prefix = self.root / name
        (prefix / "drive_c/windows/Fonts").mkdir(parents=True, exist_ok=True)
        (prefix / "system.reg").touch()
        os.environ[f"NUX_FONT_PREFIX_{index}"] = str(prefix)
        os.environ[f"NUX_FONT_WINE_{index}"] = str(prefix / "runner/bin/wine")
        os.environ[f"NUX_FONT_MODE_{index}"] = "online"
        if running:
            pid = self.proc / str(101 + index)
            pid.mkdir()
            (pid / "comm").write_text(("Adobe Premiere \n", "AfterFX.exe\n")[index])
            (pid / "environ").write_bytes(f"WINEPREFIX={prefix}\0NUX_NETWORK_MODE={mode}\0".encode())
        return prefix

    def test_shared_editors_get_one_refresh_and_keep_the_session_mode(self):
        prefix = self.editor(0, "shared")
        self.editor(1, "shared")
        with patch.object(subprocess, "run") as run:
            self.assertTrue(fonts.refresh_editors([self.font], self.proc))
            run.assert_called_once()
            cmd = run.call_args.args[0]
            self.assertEqual(cmd[:4], ["nux-run", "offline", prefix / "runner/bin/wine", "font-change.exe"])
            self.assertEqual(run.call_args.kwargs["env"]["WINEPREFIX"], str(prefix))
            link = next((prefix / "drive_c/windows/Fonts").iterdir())
            self.assertEqual(cmd[4], "3")
            self.assertEqual(cmd[5], "C:\\windows\\Fonts\\" + link.name)
            self.assertTrue(link.samefile(self.font))
            inode = link.lstat().st_ino
            self.assertTrue(fonts.refresh_editors([self.font], self.proc))
            self.assertEqual(list(link.parent.iterdir()), [link])
            self.assertNotEqual(inode, link.lstat().st_ino)

    def test_no_success_if_an_editor_did_not_reload(self):
        self.editor(0, "shared")
        self.editor(1, "shared")
        with patch.object(subprocess, "run", side_effect=subprocess.CalledProcessError(10, ["wine"])) as run, \
                patch("builtins.print") as log:
            self.assertFalse(fonts.refresh_editors([self.font], self.proc))
            run.assert_called_once()
            self.assertIn("After Effects did not reload its fonts", log.call_args_list[0].args[0])
            self.assertIn("restart After Effects and Premiere Pro", log.call_args.args[0])

    def test_separate_prefixes_are_independent_after_a_timeout(self):
        premiere = self.editor(0, "premiere")
        ae = self.editor(1, "after effects")
        with patch.object(subprocess, "run", side_effect=[subprocess.TimeoutExpired("wine", 12), None]) as run:
            self.assertFalse(fonts.refresh_editors([self.font], self.proc))
            self.assertEqual({call.kwargs["env"]["WINEPREFIX"] for call in run.call_args_list},
                             {str(premiere), str(ae)})

    def test_other_prefix_and_closed_editor_are_not_started(self):
        self.editor(0, "other")
        self.editor(0, "configured", running=False)
        self.editor(1, "closed", running=False)
        with patch.object(subprocess, "run") as run:
            self.assertTrue(fonts.refresh_editors([self.font], self.proc))
            run.assert_not_called()
        self.assertFalse(list(self.root.rglob("NuxApps-*")))

    def test_existing_windows_fonts_are_not_replaced(self):
        prefix = self.editor(1, "ae")
        with patch.object(subprocess, "run") as run:
            fonts.refresh_editors([self.font], self.proc)
            link = next((prefix / "drive_c/windows/Fonts").iterdir())
            link.unlink()
            link.write_bytes(b"existing")
            self.assertFalse(fonts.refresh_editors([self.font], self.proc))
            run.assert_called_once()
            self.assertEqual(link.read_bytes(), b"existing")

    def test_manual_refresh_uses_installed_fonts(self):
        managed = self.root / "nuxapps"
        managed.mkdir()
        installed = managed / "Salomon.ttf"
        installed.touch()
        (managed / "OFL.txt").touch()
        with patch.object(fonts, "ROOT", managed), \
                patch.object(fonts, "refresh_editors") as refresh, \
                patch.object(subprocess, "run") as run:
            fonts.install(["refresh"])
            refresh.assert_called_once_with([installed])
            run.assert_not_called()

    def test_fonts_from_elsewhere_reach_the_editor_without_a_runner(self):
        prefix = self.editor(0, "premiere")
        del os.environ["NUX_FONT_RUN"], os.environ["NUX_FONT_MODE_0"]
        gone = prefix / "drive_c/windows/Fonts/NuxApps-gone.ttf"
        gone.symlink_to(self.root / "removed.ttf")
        fake = self.root / "fake.ttf"
        fake.write_bytes(b"html")
        families = {self.font: "New Font", fake: None}
        with patch.object(fonts, "family_of", lambda p: families[Path(p)]), patch.object(subprocess, "run") as run, \
                patch.object(fonts, "open_editors", lambda proc, real=fonts.open_editors: real(self.proc)):
            fonts.install(["added", str(fake)])
            run.assert_not_called()
            fonts.install(["added", str(self.font), str(fake)])
        run.assert_called_once()
        command = run.call_args.args[0]
        self.assertEqual(command[:3], [prefix / "runner/bin/wine", "font-change.exe", "1"])
        self.assertEqual(len(command), 4)
        self.assertFalse(gone.is_symlink())


class Watcher(unittest.TestCase):
    """The real nux-fonts with a stand-in for fonts.py."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        source = Path(__file__).parent.parent / "src/nux-fonts.c"
        subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", source, "-o", self.root / "nux-fonts"], check=True)
        self.log = self.root / "log"
        (self.root / "fonts.py").write_text(
            "import os, sys\n"
            f"print(*sys.argv[1:], os.environ['NUX_FONT_PREFIX_1'], os.environ['NUX_FONT_WINE_1'], sep='|', "
            f"file=open({str(self.log)!r}, 'a'))\n")
        self.fonts = self.root / "data/fonts"
        self.editor = subprocess.Popen(["sleep", "60"])
        self.addCleanup(self.editor.wait)
        self.addCleanup(self.editor.kill)

    def start(self):
        env = dict(os.environ, HOME=str(self.root), XDG_DATA_HOME=str(self.root / "data"), WINEPREFIX="/prefix")
        (self.root / "data").mkdir(exist_ok=True)
        watcher = subprocess.Popen([self.root / "nux-fonts", "1", str(self.editor.pid), "/wine"], env=env)
        self.addCleanup(watcher.wait)
        self.addCleanup(watcher.kill)
        time.sleep(0.5)
        return watcher

    def lines(self, count):
        end = time.monotonic() + 6
        while time.monotonic() < end:
            if self.log.exists() and len(self.log.read_text().splitlines()) >= count:
                break
            time.sleep(0.05)
        return self.log.read_text().splitlines() if self.log.exists() else []

    def test_new_fonts_once_and_only_new_ones(self):
        self.fonts.mkdir(parents=True)
        (self.fonts / "old.ttf").write_bytes(b"old")
        watcher = self.start()
        (self.fonts / "old.ttf").write_bytes(b"changed")
        (self.fonts / "notes.txt").write_bytes(b"text")
        (self.fonts / ".hidden.ttf").write_bytes(b"half")
        folder = self.root / "data/family"
        folder.mkdir()
        (folder / "moved.OTF").write_bytes(b"font")
        shutil.move(folder, self.fonts / "family")
        self.assertEqual(self.lines(1), [f"added|{self.fonts}/family/moved.OTF|/prefix|/wine"])
        # The folder that just appeared is watched as well.
        (self.fonts / "family/later.ttc").write_bytes(b"font")
        self.assertEqual(self.lines(2)[1:], [f"added|{self.fonts}/family/later.ttc|/prefix|/wine"])
        self.editor.kill()
        self.assertEqual(watcher.wait(3), 0)

    def test_first_font_of_a_user_without_a_font_folder(self):
        self.start()
        (self.fonts / "first.ttf").write_bytes(b"font")
        self.assertEqual(self.lines(1), [f"added|{self.fonts}/first.ttf|/prefix|/wine"])
