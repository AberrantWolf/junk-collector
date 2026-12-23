import importlib.util
import pathlib
import subprocess
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent / "beta_release.py"
spec = importlib.util.spec_from_file_location("beta_release", SCRIPT)
beta_release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(beta_release)
Skip = beta_release.Skip

ALPHAS = ["v0.1.0-alpha.1", "v0.1.0-alpha.2"]


class NextVersionTest(unittest.TestCase):
    def test_one_past_the_newest_beta_tag(self):
        tags = ALPHAS + ["v0.1.0-beta.9", "v0.1.0-beta.10"]
        self.assertEqual(
            beta_release.next_version("0.1.0-beta.10", tags),
            ("0.1.0-beta.11", True, "v0.1.0-beta.10"),
        )

    def test_numbers_compare_as_numbers(self):
        tags = ["v0.1.0-beta.9", "v0.1.0-beta.42", "v0.1.0-beta.100"]
        version, _, previous = beta_release.next_version("0.1.0-beta.42", tags)
        self.assertEqual((version, previous), ("0.1.0-beta.101", "v0.1.0-beta.100"))

    def test_untagged_version_bumped_by_hand_is_released_as_is(self):
        tags = ["v0.1.0-beta.42"]
        self.assertEqual(
            beta_release.next_version("0.1.0-beta.43", tags),
            ("0.1.0-beta.43", False, "v0.1.0-beta.42"),
        )
        self.assertEqual(beta_release.next_version("0.1.0-beta.50", tags)[:2], ("0.1.0-beta.50", False))

    def test_cargo_behind_the_tags_moves_past_them(self):
        self.assertEqual(
            beta_release.next_version("0.1.0-beta.40", ["v0.1.0-beta.42"]),
            ("0.1.0-beta.43", True, "v0.1.0-beta.42"),
        )

    def test_first_beta_of_a_new_version(self):
        tags = ["v0.1.0-beta.42", "v0.1.0"]
        self.assertEqual(beta_release.next_version("0.2.0-beta.1", tags), ("0.2.0-beta.1", False, None))

    def test_stable_version_is_left_to_a_person(self):
        with self.assertRaises(Skip):
            beta_release.next_version("0.1.0", ["v0.1.0-beta.42"])

    def test_released_stable_of_the_same_version_stops_betas(self):
        with self.assertRaises(Skip):
            beta_release.next_version("0.1.0-beta.42", ["v0.1.0-beta.42", "v0.1.0"])

    def test_newer_tag_stops_betas(self):
        for newer in ("v0.2.0-beta.1", "v0.1.0-rc.1", "v1.0.0"):
            with self.subTest(newer), self.assertRaises(Skip):
                beta_release.next_version("0.1.0-beta.42", ["v0.1.0-beta.42", newer])

    def test_unrelated_tags_are_ignored(self):
        tags = ["latest", "v0.1.0-beta.42", "release-notes", "v0.0.9"]
        self.assertEqual(beta_release.next_version("0.1.0-beta.42", tags)[0], "0.1.0-beta.43")


class ShippedPathTest(unittest.TestCase):
    def test_paths_that_do_not_ship(self):
        for path in (
            "README.md",
            "AGENTS.md",
            "docs/testing.md",
            "docs/decisions/x.md",
            ".github/workflows/check.yml",
            "scripts/test_beta_release.py",
            "crates/collector-app/tests/import.rs",
            "web/tests/browse.spec.ts",
            "test-support/encoders.rs",
            ".claude/settings.json",
        ):
            with self.subTest(path):
                self.assertFalse(beta_release.is_shipped(path))

    def test_paths_that_ship(self):
        for path in (
            "Cargo.toml",
            "Cargo.lock",
            "Dockerfile",
            "crates/collector-app/src/lib.rs",
            "web/index.html",
            "web/build.mjs",
            "web/src/app.tsx",
            "deploy/container/README.md",
            "deploy/container/.env.example",
            "scripts/configure_proton_mail.py",
            "api/openapi.v1.json",
            ".github/workflows/beta-release.yml",
            ".github/workflows/container-images.yml",
            ".github/workflows/container-release.yml",
            ".dockerignore",
        ):
            with self.subTest(path):
                self.assertTrue(beta_release.is_shipped(path))


class PlanTest(unittest.TestCase):
    def plan(self, **overrides):
        values = dict(
            head="abc",
            main_tip="abc",
            checks_passed=True,
            message="Fix import\n\nDetails",
            head_tags=[],
            tags=["v0.1.0-beta.42"],
            cargo_version="0.1.0-beta.42",
            changed_paths=lambda tag: ["crates/collector-app/src/lib.rs"],
        )
        values.update(overrides)
        return beta_release.plan(**values)

    def test_releases_the_next_beta(self):
        result = self.plan()
        self.assertEqual(result["release"], "true")
        self.assertEqual(result["tag"], "v0.1.0-beta.43")
        self.assertEqual(result["bump"], "true")
        self.assertEqual(result["previous_tag"], "v0.1.0-beta.42")

    def test_compares_against_the_previous_beta_tag(self):
        seen = []
        self.plan(changed_paths=lambda tag: seen.append(tag) or ["Dockerfile"])
        self.assertEqual(seen, ["v0.1.0-beta.42"])

    def test_skips_when_main_moved(self):
        with self.assertRaisesRegex(Skip, "moved"):
            self.plan(main_tip="def")

    def test_skips_a_tip_without_passing_checks(self):
        with self.assertRaisesRegex(Skip, "Checks have not passed"):
            self.plan(checks_passed=False)

    def test_skips_version_commits(self):
        with self.assertRaisesRegex(Skip, "version commit"):
            self.plan(message="Prepare v0.1.0-beta.43\n\nCo-Authored-By: x")

    def test_skips_on_request(self):
        with self.assertRaises(Skip):
            self.plan(message="Tidy\n\n[skip release]")

    def test_skips_an_already_tagged_commit(self):
        with self.assertRaisesRegex(Skip, "already released"):
            self.plan(head_tags=["v0.1.0-beta.42"])

    def test_skips_when_only_unshipped_files_changed(self):
        with self.assertRaisesRegex(Skip, "only docs"):
            self.plan(changed_paths=lambda tag: ["docs/testing.md", "README.md", ".github/workflows/check.yml"])

    def test_skips_when_nothing_changed(self):
        with self.assertRaisesRegex(Skip, "nothing changed"):
            self.plan(changed_paths=lambda tag: [])

    def test_one_shipped_file_is_enough(self):
        result = self.plan(changed_paths=lambda tag: ["docs/testing.md", "deploy/container/compose.yaml"])
        self.assertEqual(result["release"], "true")

    def test_first_beta_without_a_previous_tag_releases(self):
        result = self.plan(tags=[], cargo_version="0.2.0-beta.1", changed_paths=lambda tag: self.fail("no diff"))
        self.assertEqual((result["tag"], result["bump"], result["previous_tag"]), ("v0.2.0-beta.1", "false", ""))


MANIFEST = """[workspace]
members = ["crates/*"]

[workspace.package]
version = "0.1.0-beta.42"
edition = "2024"

[workspace.dependencies]
serde = { version = "1" }
"""

LOCK = """# This file is automatically @generated by Cargo.
version = 4

[[package]]
name = "collector-core"
version = "0.1.0-beta.42"
dependencies = [
 "serde",
]

[[package]]
name = "other"
version = "0.1.0-beta.42"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "00"

[[package]]
name = "collector-app"
version = "0.1.0-beta.42"
"""


class BumpTest(unittest.TestCase):
    def test_manifest_changes_only_the_workspace_version(self):
        updated = beta_release.bump_manifest(MANIFEST, "0.1.0-beta.42", "0.1.0-beta.43")
        self.assertEqual(updated, MANIFEST.replace('version = "0.1.0-beta.42"', 'version = "0.1.0-beta.43"'))
        self.assertIn('serde = { version = "1" }', updated)

    def test_manifest_with_an_unexpected_version_is_refused(self):
        with self.assertRaises(ValueError):
            beta_release.bump_manifest(MANIFEST, "0.1.0-beta.41", "0.1.0-beta.43")

    def test_lock_changes_only_local_packages(self):
        updated, count = beta_release.bump_lock(LOCK, "0.1.0-beta.42", "0.1.0-beta.43")
        self.assertEqual(count, 2)
        self.assertIn('name = "other"\nversion = "0.1.0-beta.42"\nsource', updated)
        self.assertEqual(updated.count('version = "0.1.0-beta.43"'), 2)
        self.assertTrue(updated.startswith("# This file is automatically @generated by Cargo.\nversion = 4\n"))

    def test_lock_without_local_packages_is_refused(self):
        with self.assertRaises(ValueError):
            beta_release.bump_lock(LOCK, "9.9.9", "9.9.10")


class DiffTest(unittest.TestCase):
    def test_version_only_diff_passes(self):
        diff = (
            "diff --git a/Cargo.toml b/Cargo.toml\nindex 1..2 100644\n--- a/Cargo.toml\n+++ b/Cargo.toml\n"
            '@@ -7 +7 @@\n-version = "0.1.0-beta.42"\n+version = "0.1.0-beta.43"\n'
        )
        self.assertEqual(beta_release.diff_problems(diff), [])

    def test_other_changes_are_reported(self):
        diff = (
            "diff --git a/Cargo.lock b/Cargo.lock\n--- a/Cargo.lock\n+++ b/Cargo.lock\n"
            '@@ -1 +1 @@\n-checksum = "00"\n+checksum = "11"\n'
            "diff --git a/README.md b/README.md\n"
        )
        problems = beta_release.diff_problems(diff)
        self.assertEqual(len(problems), 3)  # both checksum lines and the extra file
        self.assertIn("unexpected file changed: README.md", problems)


class RepositoryTest(unittest.TestCase):
    """Runs the commands against a small throwaway repository."""

    def run_script(self, repo, *args):
        return subprocess.run(
            ["python3", str(SCRIPT), "--repo", str(repo), *args],
            check=True, capture_output=True, text=True,
        ).stdout

    def git(self, repo, *args):
        subprocess.run(
            ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false",
             "-c", "tag.gpgsign=false", *args],
            cwd=repo, check=True, capture_output=True,
        )

    def test_plan_bump_and_diff_check(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = pathlib.Path(directory)
            (repo / "Cargo.toml").write_text(MANIFEST)
            (repo / "Cargo.lock").write_text(LOCK)
            (repo / "src.rs").write_text("one\n")
            self.git(repo, "init", "-q", "-b", "main")
            self.git(repo, "add", ".")
            self.git(repo, "commit", "-q", "-m", "Start")
            self.git(repo, "tag", "v0.1.0-beta.42")
            (repo / "src.rs").write_text("two\n")
            self.git(repo, "commit", "-q", "-am", "Change code")
            head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()

            output = self.run_script(repo, "plan", "--head", head, "--main-tip", head, "--checks-passed", "true")
            self.assertIn("release=true\n", output)
            self.assertIn("tag=v0.1.0-beta.43\n", output)

            self.run_script(repo, "bump", "0.1.0-beta.43")
            self.assertIn("Only version lines changed", self.run_script(repo, "check-diff"))

            (repo / "Cargo.lock").write_text((repo / "Cargo.lock").read_text() + "\n# extra\n")
            with self.assertRaises(subprocess.CalledProcessError):
                self.run_script(repo, "check-diff")


if __name__ == "__main__":
    unittest.main()
