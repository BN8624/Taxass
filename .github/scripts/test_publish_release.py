# 원격 서비스 대신 임시 Git 저장소에서 태그와 배포 실행 파일의 커밋이 일치하는지 검사한다.
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

# Windows에서 이름만 주면 PATH보다 System32의 WSL bash가 먼저 잡힌다.
BASH = shutil.which("bash")
PUBLISH = Path(__file__).with_name("publish-release.sh").resolve()


def run(*args, cwd, **kw):
    return subprocess.run(args, cwd=cwd, capture_output=True, text=True, **kw)


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.source = self.base / "fixture"
        self.checkout = self.base / "runner"
        self.calls = self.base / "calls"
        self.calls.touch()
        self.git("init", "-q", str(self.source), cwd=self.base)
        self.git("config", "user.name", "Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        self.git("commit", "-qm", "old", "--allow-empty")
        self.old = self.git("rev-parse", "HEAD")
        self.git("commit", "-qm", "built", "--allow-empty")
        self.built = self.git("rev-parse", "HEAD")
        self.git("clone", "-q", "--no-tags", str(self.source), str(self.checkout))
        (self.checkout / "target/release").mkdir(parents=True)
        (self.checkout / "target/release/Taxass.exe").write_bytes(b"built exe")
        self.mock_bin = self.base / "bin"
        self.mock_bin.mkdir()
        gh = self.mock_bin / "gh"
        gh.write_text("""#!/usr/bin/env bash
set -euo pipefail
printf '%s\\n' "$*" >> "$CALLS"
if [[ $1 == api ]]; then
  [[ " $* " == *" repos/fixture/taxass/git/refs "* ]]
  [[ " $* " == *" ref=refs/tags/$TAG "* && " $* " == *" sha=$BUILT "* ]]
  git -C "$SOURCE" update-ref "refs/tags/$TAG" "$BUILT" ""
else
  [[ "$1 $2" == 'release create' ]]
fi
""")
        gh.chmod(0o755)

    def git(self, *args, cwd=None):
        return run("git", *args, cwd=cwd or self.source, check=True).stdout.strip()

    def publish(self, event="workflow_dispatch", sha=None):
        env = dict(os.environ, PATH=os.pathsep.join([str(self.mock_bin), os.environ["PATH"]]), TAG="v9-beta",
                   SOURCE=str(self.source), BUILT=self.built, CALLS=str(self.calls),
                   GITHUB_EVENT_NAME=event, GITHUB_SHA=sha or self.built, GITHUB_REPOSITORY="fixture/taxass")
        return run(BASH, PUBLISH.as_posix(), cwd=self.checkout, env=env)

    def test_existing_different_commit_stops_before_release(self):
        self.git("tag", "v9-beta", self.old)
        self.assertNotEqual(self.publish().returncode, 0)
        self.assertEqual(self.calls.read_text(), "")

    def test_lightweight_and_annotated_tag_on_build_can_release(self):
        for annotated in [False, True]:
            with self.subTest(annotated=annotated):
                args = ["-a", "-m", "annotation"] if annotated else []
                self.git("tag", *args, "v9-beta", self.built)
                self.calls.write_text("")
                res = self.publish(event="push")
                self.assertEqual(res.returncode, 0, res.stderr)
                calls = self.calls.read_text()
                self.assertEqual(calls.count("release create"), 1)
                self.assertIn("--verify-tag", calls)
                self.assertIn("--prerelease", calls)
                self.assertNotIn("api ", calls)
                self.git("tag", "-d", "v9-beta")

    def test_manual_new_tag_registers_exact_commit_before_release(self):
        res = self.publish()
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(self.git("rev-parse", "refs/tags/v9-beta"), self.built)
        calls = self.calls.read_text().splitlines()
        self.assertTrue(calls[0].startswith("api "))
        self.assertIn("release create", calls[1])
        self.assertIn("target/release/Taxass.exe target/release/update.json", calls[1])
        self.assertEqual(json.loads((self.checkout / "target/release/update.json").read_text()), {
            "tag": "v9-beta", "time": int(self.git("show", "-s", "--format=%ct", self.built)),
            "size": 9, "sha256": hashlib.sha256(b"built exe").hexdigest(),
        })

    def test_deleted_push_tag_is_not_recreated(self):
        self.assertNotEqual(self.publish(event="push").returncode, 0)
        self.assertEqual(self.calls.read_text(), "")

    def test_unreadable_origin_does_not_mean_missing_tag(self):
        self.git("remote", "set-url", "origin", str(self.base / "missing"), cwd=self.checkout)
        self.assertNotEqual(self.publish().returncode, 0)
        self.assertEqual(self.calls.read_text(), "")

    def test_build_from_another_commit_does_not_register_tag(self):
        self.assertNotEqual(self.publish(sha=self.old).returncode, 0)
        self.assertEqual(self.calls.read_text(), "")


if __name__ == "__main__":
    unittest.main()
