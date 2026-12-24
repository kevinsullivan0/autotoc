"""Exercise the real macOS bootstrap offline, in a disposable checkout."""

import os
import shutil
import subprocess
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]


@unittest.skipUnless(sys.platform == "darwin", "macOS bootstrap only")
class BootstrapTests(unittest.TestCase):
    def setUp(self):
        arch = {"x86_64": "x64", "arm64": "arm64"}.get(os.uname().machine)
        archive = ROOT / f"vendor/pdfium/download/pdfium-mac-{arch}-7763.tgz"
        if not archive.is_file():
            self.skipTest("run scripts/bootstrap_pdfium_macos.sh to cache PDFium")
        tmp = TemporaryDirectory(prefix="autotoc bootstrap ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.vendor = self.root / "vendor/pdfium"
        self.library = self.vendor / "lib/libpdfium.dylib"
        self.archive = self.vendor / "download" / archive.name
        self.archive.parent.mkdir(parents=True)
        shutil.copyfile(archive, self.archive)
        self.script = self.root / "scripts/bootstrap_pdfium_macos.sh"
        self.script.parent.mkdir()
        shutil.copy2(ROOT / "scripts" / self.script.name, self.script)
        # Fail closed even if the script starts expecting a new archive.
        curl = self.root / "curl"
        curl.write_text("#!/bin/sh\nexit 99\n")
        curl.chmod(0o755)

    def bootstrap(self, expected=0):
        result = subprocess.run(
            [self.script],
            env={**os.environ, "PATH": f"{self.root}:{os.environ['PATH']}"},
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, expected, result.stderr)
        self.assertFalse(list(self.vendor.glob(".unpack-*")))
        return result.stderr

    def test_repeated_bootstraps_preserve_live_library_and_repair_a_bad_copy(self):
        self.bootstrap()
        expected = self.library.read_bytes()
        with self.library.open("rb") as reader:
            self.bootstrap()
            self.assertEqual(
                os.fstat(reader.fileno()).st_ino, self.library.stat().st_ino
            )
            self.assertEqual(reader.read(), expected)
        self.library.write_bytes(b"incomplete")
        with self.library.open("rb") as reader:
            self.bootstrap()
            self.assertEqual(reader.read(), b"incomplete")
            self.assertEqual(self.library.read_bytes(), expected)

    def test_refuse_a_link_and_a_corrupt_download(self):
        self.library.parent.mkdir()
        sentinel = self.root / "sentinel"
        sentinel.write_bytes(b"unchanged")
        self.library.symlink_to(sentinel)
        self.assertIn("symlink", self.bootstrap(expected=1))
        self.assertTrue(self.library.is_symlink())
        self.assertEqual(sentinel.read_bytes(), b"unchanged")
        self.archive.write_bytes(b"incomplete")
        self.assertIn("checksum mismatch", self.bootstrap(expected=1))
