"""Offline checks for the embedded font installer. No privilege prompt or network."""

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
                patch.dict("os.environ", {"XDG_CACHE_HOME": str(self.stage / "cache")}):
            fonts.install(["files", sample])
        self.assertEqual(commands, ["fc-scan", "pkexec", "fc-cache"])
        self.assertEqual(next((dest / "local").iterdir()).read_bytes(), Path(sample).read_bytes())

    def test_invalid_sfnt_rejected_by_fontconfig(self):
        source = self.stage / "fake.otf"
        source.write_bytes(b"OTTOgarbage")
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 1)) as run:
            with self.assertRaisesRegex(ValueError, "Invalid font"):
                fonts.install(["files", str(source)])
            self.assertEqual(run.call_count, 1)
            self.assertEqual(run.call_args.args[0][0], "fc-scan")
