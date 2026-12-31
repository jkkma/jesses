"""Failure-injection checks for additional Windows standalone deliveries."""

import gzip
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import shutil
import sys
import tempfile
import tarfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("stager", HERE / "stage-bundled-tools.py")
stager = importlib.util.module_from_spec(spec)
spec.loader.exec_module(stager)
builder_spec = importlib.util.spec_from_file_location("builder", HERE / "build-package-extra-encoders.py")
builder = importlib.util.module_from_spec(builder_spec)
builder_spec.loader.exec_module(builder)


class AomSourceTreeTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="jesses-aom-tree-test-")
        self.addCleanup(temporary.cleanup)
        self.archive = Path(temporary.name) / "source.tar.gz"

    def write_archive(self, members, *, mtime=100, mode="w:gz"):
        with tarfile.open(self.archive, mode) as archive:
            for member, data in members:
                member.size = len(data)
                member.mtime = mtime
                archive.addfile(member, io.BytesIO(data))

    def test_shuffled_archives_keep_the_legacy_tree_digest(self):
        directory = tarfile.TarInfo("common/")
        directory.type = tarfile.DIRTYPE
        contiguous = tarfile.TarInfo("./common//data")
        contiguous.type = tarfile.CONTTYPE
        sparse = tarfile.TarInfo("common/sparse")
        sparse.pax_headers = {"GNU.sparse.map": "4,4,12,3", "GNU.sparse.size": "18"}
        large = tarfile.TarInfo("common/" + "é" * 110)
        payload = b"large source fixture\n" * 100_000
        members = [(large, payload), (directory, b""), (sparse, b"abcdxyz"),
                   (contiguous, b"contiguous"), (tarfile.TarInfo("common/data"), b"distinct name"),
                   (tarfile.TarInfo("common/empty"), b"")]
        self.write_archive(members)
        # Match the former whole-member digest, including the parser's name spelling.
        legacy = hashlib.sha256()
        with tarfile.open(self.archive) as archive:
            for member in sorted(archive.getmembers(), key=lambda item: item.name):
                if member.isdir():
                    content = b"DIR"
                else:
                    with archive.extractfile(member) as stream:
                        data = stream.read()
                    if member.name == "common/sparse":
                        self.assertEqual(data, b"\0" * 4 + b"abcd" + b"\0" * 4 + b"xyz" + b"\0" * 3)
                    content = hashlib.sha256(data).hexdigest().encode()
                legacy.update(member.name.encode() + b"\0" + content + b"\n")
        expected = legacy.hexdigest()
        self.assertEqual(stager.aom_tree_sha256(self.archive), expected)

        self.write_archive(reversed(members), mtime=101, mode="w")
        plain = self.archive.read_bytes()
        midpoint = len(plain) // 2
        # A valid tar can span concatenated gzip members, even within a large payload.
        self.archive.write_bytes(gzip.compress(plain[:midpoint]) + gzip.compress(plain[midpoint:]))
        self.assertEqual(stager.aom_tree_sha256(self.archive), expected)

        self.write_archive([*members[1:], (large, payload[:-1] + b"!")])
        self.assertNotEqual(stager.aom_tree_sha256(self.archive), expected)

    def test_rejects_unsafe_types_paths_and_duplicates(self):
        for name, kind, copies in [("/absolute", tarfile.REGTYPE, 1), ("common/../escape", tarfile.REGTYPE, 1),
                                   ("common\\escape", tarfile.REGTYPE, 1), ("common/link", tarfile.SYMTYPE, 1),
                                   ("common/link", tarfile.LNKTYPE, 1), ("common/pipe", tarfile.FIFOTYPE, 1),
                                   ("common/repeated", tarfile.REGTYPE, 2), ("common/repeated", tarfile.DIRTYPE, 2)]:
            with self.subTest(name=name, kind=kind, copies=copies):
                entry = tarfile.TarInfo(name)
                entry.type = kind
                self.write_archive([(entry, b"")] * copies)
                with self.assertRaisesRegex(ValueError, "Unsafe AOM source member"):
                    stager.aom_tree_sha256(self.archive)

    def test_rejects_truncated_and_oversized_members(self):
        entry = tarfile.TarInfo("common/source.c")
        entry.size = 1024
        self.archive.write_bytes(gzip.compress(entry.tobuf() + b"short payload"))
        with self.assertRaises(tarfile.ReadError):
            stager.aom_tree_sha256(self.archive)

        entry.size = 512 * 1024 * 1024 + 1
        self.archive.write_bytes(gzip.compress(entry.tobuf()))
        with self.assertRaisesRegex(ValueError, "AOM source archive exceeds bounds"):
            stager.aom_tree_sha256(self.archive)

    def test_builder_uses_the_stager_from_the_verified_media_delivery(self):
        media = self.archive.parent / "media"
        recipes = media / "build/scripts"
        recipes.mkdir(parents=True)
        retained_stager = recipes / "stage-bundled-tools.py"
        shutil.copy2(stager.__file__, retained_stager)
        retained_builder = recipes / "build-package-ffmpeg.py"
        retained_builder.write_text("def verify_compiler(compiler):\n    pass\n", encoding="utf-8")
        (media / "build-provenance.json").write_text(json.dumps({
            "schemaVersion": 1, "target": "x86_64-pc-windows-msvc",
            "additionalSources": [{"base": "mingw-w64-" + name} for name in ("gcc", "crt", "headers", "winpthreads")],
            "buildInputs": [{"path": item.relative_to(media).as_posix(), "sha256": builder.digest(item)}
                            for item in (retained_stager, retained_builder)],
        }), encoding="utf-8")
        builder.pinned_media(media, self.archive.parent / "compiler")
        isolated_stager = builder.module("isolated_media_stager", retained_stager)

        self.write_archive([(tarfile.TarInfo("common/source.c"), b"original source")])
        pin = {"url": "https://example.test/aom.tar.gz", "treeSha256": stager.aom_tree_sha256(self.archive)}
        with patch.object(builder, "urlopen", return_value=io.BytesIO(self.archive.read_bytes())) as fetch:
            cached = builder.download_aom(pin, self.archive.parent, isolated_stager.aom_tree_sha256)
            self.assertEqual(cached.read_bytes(), self.archive.read_bytes())
            self.assertEqual(builder.download_aom(pin, self.archive.parent, isolated_stager.aom_tree_sha256), cached)
            fetch.assert_called_once()

        self.write_archive([(tarfile.TarInfo("common/source.c"), b"tampered source")])
        cached.write_bytes(self.archive.read_bytes())
        with self.assertRaisesRegex(ValueError, "cached AOM source tree changed"):
            builder.download_aom(pin, self.archive.parent, isolated_stager.aom_tree_sha256)
        retained_stager.write_bytes(retained_stager.read_bytes() + b"\n")
        with self.assertRaisesRegex(ValueError, "shared media build inputs changed"):
            builder.pinned_media(media, self.archive.parent / "compiler")


class ExtraEncoderStageTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="jesses-extra-encoder-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.tools = self.root / "tools"
        media = self.tools / "ffmpeg"
        media.mkdir(parents=True)
        (media / "build/scripts").mkdir(parents=True)
        self.delivery = self.root / "delivery"
        self.delivery.mkdir()
        runtime = [{"base": "mingw-w64-" + base, "path": f"sources/{base}.tar.zst", "sha256": "a" * 64}
                   for base in ("gcc", "crt", "headers", "winpthreads")]
        source = {"base": "mingw-w64-x265", "version": "4.3-1", "path": "sources/x265.src.tar.zst", "sha256": "b" * 64}
        license_record = {"path": "licenses/mingw-w64-x265/COPYING", "sha256": "c" * 64}
        self.media_receipt = media / "build-provenance.json"
        self.media_receipt.write_text(json.dumps({"additionalSources": [*runtime, source],
                                                  "licenses": [license_record], "buildInputs": []}), encoding="utf-8")
        for name, contents in (("x265.exe", b"encoder"), ("libstdc++-6.dll", b"runtime"),
                               ("binary-package.pkg.tar.zst", b"public package"),
                               ("build-package-extra-encoders.py", b"recipe")):
            (self.delivery / name).write_bytes(contents)
        shutil.copy2(HERE / "standalone-tool-sources.json", self.delivery / "standalone-tool-sources.json")
        def record(name):
            return {"path": name, "sha256": stager.digest(self.delivery / name)}
        binary = {"name": "mingw-w64-ucrt-x86_64-x265", "version": "4.3-1",
                  "sha256": stager.digest(self.delivery / "binary-package.pkg.tar.zst")}
        (media / "build/scripts/package-ffmpeg-windows-lock.json").write_text(
            json.dumps({"packages": [binary]}), encoding="utf-8")
        self.receipt = {"schemaVersion": 1, "target": "x86_64-pc-windows-msvc", "id": "x265",
                        "tool": {"id": "x265", "version": "x265 [info]: HEVC encoder version 4.3", **record("x265.exe")},
                        "sharedMediaProvenanceSha256": stager.digest(self.media_receipt),
                        "source": source, "runtimeSources": runtime, "licenses": [license_record],
                        "supportFiles": [record("libstdc++-6.dll")],
                        "binaryPackage": {**binary, "path": "binary-package.pkg.tar.zst"},
                        "buildInputs": [record("build-package-extra-encoders.py"),
                                        record("standalone-tool-sources.json")]}
        self.write_receipt()

    def write_receipt(self):
        (self.delivery / "build-provenance.json").write_text(json.dumps(self.receipt), encoding="utf-8")

    def stage(self):
        # The subprocess is mocked: provide its Windows-only environment input
        # explicitly so receipt tests are also reproducible on Linux.
        with patch.dict(stager.os.environ, {"SystemRoot": str(self.root / "Windows")}), patch.object(stager.subprocess, "run") as run:
            run.return_value.stdout = self.receipt["tool"]["version"]
            run.return_value.stderr = ""
            return stager.stage_extra_encoder(self.delivery, self.tools, "x86_64-pc-windows-msvc", "x265")

    def test_retains_public_binary_package_and_shared_source(self):
        result = self.stage()
        self.assertEqual(result["path"], "x265/x265.exe")
        self.assertEqual(result["source"]["path"], "ffmpeg/sources/x265.src.tar.zst")
        self.assertEqual(result["supportFiles"][0]["path"], "x265/libstdc++-6.dll")

    def test_rejects_changed_runtime_dll_before_execution(self):
        (self.delivery / "libstdc++-6.dll").write_bytes(b"changed")
        with patch.object(stager.subprocess, "run") as run, self.assertRaisesRegex(ValueError, "payload"):
            stager.stage_extra_encoder(self.delivery, self.tools, "x86_64-pc-windows-msvc", "x265")
        run.assert_not_called()

    def test_rejects_changed_shared_media_receipt(self):
        self.media_receipt.write_text("{}", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "exact shared"):
            self.stage()

    def test_rejects_missing_runtime_source(self):
        self.receipt["runtimeSources"].pop()
        self.write_receipt()
        with self.assertRaisesRegex(ValueError, "incomplete"):
            self.stage()

    def test_rejects_wrong_target(self):
        with self.assertRaisesRegex(ValueError, "Windows x64"):
            stager.stage_extra_encoder(self.delivery, self.tools, "x86_64-unknown-linux-gnu", "x265")


if __name__ == "__main__":
    unittest.main()
