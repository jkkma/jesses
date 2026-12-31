"""Input boundaries for the source-pinned Linux reader/scorer builder."""

import argparse
from contextlib import redirect_stderr, redirect_stdout
import importlib.util
import io
import json
from pathlib import Path, PurePosixPath
import subprocess
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("linux_vs_builder", Path(__file__).with_name("build-vapoursynth-linux-scorers.py"))
BUILD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(BUILD)


class PluginBuilderTests(unittest.TestCase):
    def arguments(self, root):
        return [
            str(Path(BUILD.__file__)), "--destination", str(root / "output"),
            "--media-build", str(root), "--vapoursynth-root", str(root),
        ]

    def run_build(self, root, options, run):
        def prepare(build):
            for name in build.rows:
                source = build.root / name
                source.mkdir()
                build.sources[name] = source
            (build.sources["vszip"] / "build.zig.zon").write_text(
                ".vapoursynth = .{\n        },\n.zigimg = .{\n        },\n"
            )

        with (
            patch.object(BUILD.sys, "argv", [*self.arguments(root), *options]),
            patch.object(BUILD.sys, "platform", "linux"),
            patch.object(BUILD.platform, "machine", return_value="x86_64"),
            patch.object(BUILD, "module", return_value=SimpleNamespace(verify_media=lambda path: None)),
            patch.object(BUILD.Build, "prepare", prepare),
            patch.object(BUILD.shutil, "copy2"),
            patch.object(BUILD.subprocess, "run", side_effect=run),
            redirect_stdout(io.StringIO()),
        ):
            BUILD.main()

    def test_component_builds_run_sequentially_with_the_full_budget(self):
        for options, jobs in (([], 2), (["--jobs", "1"], 1), (["--jobs", "2"], 2)):
            with self.subTest(options=options), tempfile.TemporaryDirectory() as temporary:
                calls = []
                owner = threading.get_ident()

                def run(command, **kwargs):
                    # Subprocess calls from a worker thread would permit sibling
                    # builds to overlap. The CLI must wait on this thread.
                    self.assertEqual(threading.get_ident(), owner)
                    if "stdout" in kwargs:
                        calls.append((Path(kwargs["stdout"].name).stem, command))

                with (
                    patch.object(BUILD.Build, "finish", return_value={}) as finish,
                    patch.object(BUILD, "qualify", return_value={}) as qualify,
                ):
                    self.run_build(Path(temporary), options, run)
                finish.assert_called_once_with()
                qualify.assert_called_once()
                self.assertEqual([name for name, _ in calls], ["vszip"] + ["julek"] * 5 + ["lsmash"] * 5)
                self.assertIn(f"-j{jobs}", calls[0][1])
                self.assertEqual([command for _, command in calls if command[0] == "make"], [
                    ["make", f"-j{jobs}"],
                    ["make", f"-j{jobs}", "install-libs", "install-headers"],
                ])
                cmake_builds = [command for _, command in calls if command[:2] == ["cmake", "--build"]]
                self.assertEqual([Path(command[2]).name for command in cmake_builds], ["jxl-build", "julek-build", "lsmash-build"])
                for command in cmake_builds:
                    self.assertEqual(command[-2:], ["--parallel", str(jobs)])
                self.assertEqual(calls[3][1][:2], ["cmake", "--install"])

    def test_build_failure_skips_later_plugins_receipt_and_qualification(self):
        def run(command, **kwargs):
            if command[:2] == ["cmake", "--build"]:
                raise subprocess.CalledProcessError(1, command)

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with (
                patch.object(BUILD.Build, "finish") as finish,
                patch.object(BUILD, "qualify") as qualify,
                self.assertRaises(subprocess.CalledProcessError),
            ):
                self.run_build(root, ["--jobs", "1"], run)
            finish.assert_not_called()
            qualify.assert_not_called()
            output = root / "output"
            self.assertTrue((output / "vszip.log").is_file())
            self.assertIn("jxl-build", (output / "julek.log").read_text())
            self.assertFalse((output / "lsmash.log").exists())
            self.assertFalse((output / "build-provenance.json").exists())

    def test_invalid_cli_budgets_exit_before_build(self):
        for value in ("0", "-1", "17", "invalid"):
            with self.subTest(value=value), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                    self.run_build(root, ["--jobs", value], None)
                self.assertFalse((root / "output").exists())

    def fixture(self, root):
        plugins = root / "plugins"
        plugins.mkdir()
        records = []
        for name, filename in BUILD.PLUGIN_FILES.items():
            path = plugins / filename
            path.write_bytes(name.encode())
            records.append({"name": name, "path": str(path), "sha256": BUILD.digest(path)})
        return {"plugins": records}

    def test_inventory_checks_exact_bytes_and_all_three_identities(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            receipt = self.fixture(root)
            self.assertEqual(set(BUILD.plugin_inventory(root, receipt)), set(BUILD.PLUGIN_FILES))
            (root / "plugins/libjulek.so").write_bytes(b"different plugin")
            with self.assertRaisesRegex(ValueError, "differs"):
                BUILD.plugin_inventory(root, receipt)
            with self.assertRaises(ValueError):
                BUILD.plugin_inventory(root, {"plugins": receipt["plugins"][:2]})

    def test_redirected_and_foreign_plugin_paths_are_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            receipt = self.fixture(root)
            path = root / "plugins/libvszip.so"
            target = root / "other.so"
            path.rename(target)
            path.symlink_to(target)
            with self.assertRaisesRegex(ValueError, "redirected"):
                BUILD.plugin_inventory(root, receipt)
            receipt["plugins"][1]["path"] = str(target)
            with self.assertRaises(ValueError):
                BUILD.plugin_inventory(root, receipt)

    def test_changed_retained_source_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            receipt = self.fixture(root)
            source = root / "source.tar"
            source.write_bytes(b"pinned complete source")
            receipt["files"] = [{"path": "source.tar", "sha256": BUILD.digest(source)}]
            BUILD.plugin_inventory(root, receipt)
            source.write_bytes(b"changed source")
            with self.assertRaisesRegex(ValueError, "provenance"):
                BUILD.plugin_inventory(root, receipt)

    def test_existing_output_is_preserved_before_any_build(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "existing"
            output.mkdir()
            keep = output / "keep"
            keep.write_bytes(b"unrelated")
            with self.assertRaises(FileExistsError):
                BUILD.Build(argparse.Namespace(destination=output))
            self.assertEqual(keep.read_bytes(), b"unrelated")

    def test_shared_codec_sources_must_match_exact_pins_once(self):
        lock = json.loads((BUILD.SCRIPTS / "package-ffmpeg-linux-lock.json").read_text())
        records = [{"path": "sources/" + row["filename"], "sha256": row["sha256"]} for row in lock["libraries"] if row["id"] in {"dav1d", "libvpx", "zlib"}]
        self.assertEqual(len(BUILD.linked_codec_sources({"additionalSources": records})), 3)
        for changed in (records[:2], records + [records[0]], [{**row, "sha256": "0" * 64} for row in records]):
            with self.assertRaises(ValueError):
                BUILD.linked_codec_sources({"additionalSources": changed})

    def test_runtime_uses_task_config_without_inherited_loader_hooks(self):
        with patch.dict(BUILD.os.environ, {"HOME": "/user/home", "PYTHONHOME": "injected", "LD_PRELOAD": "injected"}):
            env = BUILD.runtime_environment(PurePosixPath("/tools/venv/bin/python"), PurePosixPath("/tools/vapoursynth"), PurePosixPath("/task/config"), PurePosixPath("/task/plugins"))
        self.assertEqual(env["HOME"], "/user/home")
        self.assertEqual(env["XDG_CONFIG_HOME"], "/task/config")
        self.assertNotIn("PYTHONHOME", env)
        self.assertNotIn("LD_PRELOAD", env)
        self.assertTrue(env["PATH"].startswith("/tools/venv/bin:"))


if __name__ == "__main__":
    unittest.main()
