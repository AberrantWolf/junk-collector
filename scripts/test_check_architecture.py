import importlib.util
import pathlib
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent / "check_architecture.py"
spec = importlib.util.spec_from_file_location("check_architecture", SCRIPT)
check_architecture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check_architecture)


class ShellTypeIdTest(unittest.TestCase):
    def write_shell(self, directory, overrides):
        for name in check_architecture.SHELL_FILES:
            (pathlib.Path(directory) / name).write_text(overrides.get(name, "export const page = 'library';\n"))

    def test_clean_shell_passes(self):
        with tempfile.TemporaryDirectory() as directory:
            self.write_shell(directory, {})
            self.assertEqual(check_architecture.shell_type_id_errors(directory), [])

    def test_type_id_in_a_shell_file_fails_with_its_line(self):
        with tempfile.TemporaryDirectory() as directory:
            self.write_shell(directory, {"entry-page.tsx": "const a = 1;\nif (module === 'org.junk.music') play();\n"})
            errors = check_architecture.shell_type_id_errors(directory)
            self.assertEqual(len(errors), 1)
            self.assertIn("entry-page.tsx:2", errors[0])

    def test_missing_shell_file_is_reported(self):
        with tempfile.TemporaryDirectory() as directory:
            self.write_shell(directory, {})
            (pathlib.Path(directory) / "app.tsx").unlink()
            self.assertIn("app.tsx", check_architecture.shell_type_id_errors(directory)[0])

    def test_real_shell_has_no_type_ids(self):
        self.assertEqual(check_architecture.shell_type_id_errors(check_architecture.ROOT / "web/src"), [])



class OwnershipTableTest(unittest.TestCase):
    def table(self, rows):
        lines = ["### File ownership", "", "| Chunk | Files | Notes |", "| --- | --- | --- |"]
        lines += [f"| {chunk} | {', '.join(f'`{name}`' for name in files)} | |" for chunk, files in rows]
        return "\n".join(lines + ["", "### Next"])

    def check(self, rows, present):
        with tempfile.TemporaryDirectory() as directory:
            for name in present:
                (pathlib.Path(directory) / name).write_text("")
            return check_architecture.ownership_errors(self.table(rows), directory)

    def test_every_file_in_one_row_passes(self):
        shell = list(check_architecture.SHELL_FILES)
        self.assertEqual(self.check([("Shell", shell), ("E1 Overview", ["entry-overview.tsx", "music.css"])], shell + ["entry-overview.tsx", "music.css"]), [])

    def test_unlisted_and_doubly_listed_files_fail(self):
        shell = list(check_architecture.SHELL_FILES)
        errors = self.check([("Shell", shell), ("E1", ["a.tsx"]), ("E4", ["a.tsx"])], shell + ["a.tsx", "b.css"])
        self.assertTrue(any("b.css" in error and "no row" in error for error in errors))
        self.assertTrue(any("a.tsx" in error and "several rows" in error for error in errors))

    def test_shell_row_must_match_shell_files(self):
        shell = list(check_architecture.SHELL_FILES)
        errors = self.check([("Shell", shell[1:]), ("L4", shell[:1])], shell)
        self.assertTrue(any("SHELL_FILES" in error for error in errors))

    def test_sequenced_edits_must_name_known_files_and_chunks(self):
        shell = list(check_architecture.SHELL_FILES)
        rows = [("Shell", shell), ("L1 Album rows", ["rows.tsx"]), ("L4 Page shell", ["page.tsx"])]
        table = self.table(rows).replace("### Next", "- `page.tsx`: L1 → L4\n- `gone.tsx`: L1 → L9\n\n### Next")
        with tempfile.TemporaryDirectory() as directory:
            for name in shell + ["rows.tsx", "page.tsx"]:
                (pathlib.Path(directory) / name).write_text("")
            errors = check_architecture.ownership_errors(table, directory)
        self.assertEqual(check_architecture.sequenced_edits(table)[0], ("page.tsx", ["L1", "L4"]))
        self.assertTrue(any("gone.tsx" in error and "no row" in error for error in errors))
        self.assertTrue(any("unknown chunk L9" in error for error in errors))
        self.assertFalse(any("page.tsx" in error for error in errors))

    def test_real_table_is_complete(self):
        text = (check_architecture.ROOT / "docs/architecture.md").read_text()
        self.assertEqual(check_architecture.ownership_errors(text, check_architecture.ROOT / "web/src"), [])
        self.assertIn(("app.tsx", ["L1", "L4", "R3"]), check_architecture.sequenced_edits(text))


if __name__ == "__main__":
    unittest.main()
