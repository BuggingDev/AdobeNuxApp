"""Offline checks for the embedded font installer. No privilege prompt or network."""

import os
import subprocess
import tempfile
import unittest
from io import BytesIO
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

    def test_google_family_includes_styles_and_license(self):
        metadata = b'  filename: "Inter[wght].ttf"\n  filename: "Inter-Italic[wght].ttf"\n'
        with patch.object(fonts, "download", side_effect=[metadata, b"first", b"second", b"license"]) as get:
            dest = fonts.family_files("Auto", "Inter", self.stage)
        self.assertEqual(dest, fonts.ROOT / "google/inter")
        self.assertIn("Inter%5Bwght%5D.ttf", get.call_args_list[1].args[0])
        self.assertEqual((self.stage / "OFL.txt").read_bytes(), b"license")

    def test_explicit_1001_fonts_skips_other_sources(self):
        data = archive({"a/font.TTF": b"\0\1\0\0test", "license.txt": b"license", "run.exe": b"skip"})
        with patch.object(fonts, "download", return_value=data) as get:
            fonts.family_files("1001 Fonts", "Open Sans", self.stage)
        get.assert_called_once_with("https://www.1001fonts.com/download/open-sans.zip",
                                    fonts.MAX_FILE, "https://www.1001fonts.com/open-sans-font.html")
        self.assertEqual(sorted(p.suffix for p in self.stage.iterdir()), [".ttf", ".txt", ".txt"])

    def test_auto_reaches_dafont_after_missing_families(self):
        missing = HTTPError("https://example.org", 404, "missing", {}, None)
        data = archive({"../../escape.otf": b"OTTOtest", "__MACOSX/._junk.otf": b"ignore"})
        with patch.object(fonts, "download", side_effect=[missing] * 3 + [b"<html>", data]) as get:
            dest = fonts.family_files("Auto", "LEMON   Milk", self.stage)
        self.assertEqual(dest, fonts.ROOT / "dafont/lemon-milk")
        self.assertEqual(get.call_args.args[0], "https://dl.dafont.com/dl/?f=lemon_milk")
        self.assertEqual(len(list(self.stage.glob("*.otf"))), 1)
        self.assertFalse((self.stage / "escape.otf").exists())

    def test_invalid_or_large_packages_never_prompt(self):
        for contents in ({"setup.exe": b"x"}, {"fake.ttf": b"html"}, {"large.ttf": b"OTTO" * 5}):
            with patch.object(fonts, "download", return_value=archive(contents)), \
                    patch.object(fonts, "MAX_TOTAL", 10), patch.object(subprocess, "run") as run:
                with self.assertRaises(ValueError):
                    fonts.install(["DaFont", "Sample"])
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

    def test_after_effects_scans_shared_adobe_fonts_after_reply(self):
        prefix = self.editor(1, "AE")
        ae = prefix / "AfterFX.exe"
        ae.touch()
        os.environ["NUX_FONT_AE"] = str(ae)
        with patch.object(subprocess, "run") as run:
            self.assertTrue(fonts.refresh_editors([self.font], self.proc))
            register, poll = run.call_args_list
            self.assertEqual(register.args[0][4], "2")
            self.assertEqual(poll.args[0][:3], register.args[0][:3])
            self.assertEqual(poll.args[0][3:5], [ae, "-s"])
            self.assertIn("app.fonts.pollForAndPushNonSystemFontFoldersChanges()", poll.args[0][5])
            adobe = prefix / "drive_c/Program Files/Common Files/Adobe/Fonts"
            self.assertTrue(next(adobe.iterdir()).samefile(self.font))

    def test_no_script_or_success_if_an_editor_did_not_respond(self):
        self.editor(0, "shared")
        self.editor(1, "shared")
        os.environ["NUX_FONT_AE"] = "AfterFX.exe"
        with patch.object(subprocess, "run", side_effect=subprocess.CalledProcessError(10, ["wine"])) as run, \
                patch("builtins.print") as log:
            self.assertFalse(fonts.refresh_editors([self.font], self.proc))
            run.assert_called_once()
            self.assertIn("After Effects didn't respond", log.call_args.args[0])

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

    def test_manual_refresh_uses_installed_fonts_without_admin_prompt(self):
        managed = self.root / "nuxapps"
        managed.mkdir()
        installed = managed / "Salomon.ttf"
        installed.touch()
        (managed / "OFL.txt").touch()
        with patch.object(fonts, "ROOT", managed), patch.object(fonts, "refresh_editors") as refresh, \
                patch.object(subprocess, "run") as run:
            fonts.install(["refresh"])
            refresh.assert_called_once_with([installed])
            run.assert_not_called()
