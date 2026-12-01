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
            target = pathlib.Path(directory) / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(overrides.get(name, "export const page = 'library';\n"))

    def test_clean_shell_passes(self):
        with tempfile.TemporaryDirectory() as directory:
            self.write_shell(directory, {})
            self.assertEqual(check_architecture.shell_type_id_errors(directory), [])

    def test_type_id_in_a_shell_file_fails_with_its_line(self):
        with tempfile.TemporaryDirectory() as directory:
            self.write_shell(directory, {"entry/entry-page.tsx": "const a = 1;\nif (module === 'org.junk.music') play();\n"})
            errors = check_architecture.shell_type_id_errors(directory)
            self.assertEqual(len(errors), 1)
            self.assertIn("entry/entry-page.tsx:2", errors[0])

    def test_missing_shell_file_is_reported(self):
        with tempfile.TemporaryDirectory() as directory:
            self.write_shell(directory, {})
            (pathlib.Path(directory) / "shell/app.tsx").unlink()
            self.assertIn("shell/app.tsx", check_architecture.shell_type_id_errors(directory)[0])

    def test_real_shell_has_no_type_ids(self):
        self.assertEqual(check_architecture.shell_type_id_errors(check_architecture.ROOT / "web/src"), [])


if __name__ == "__main__":
    unittest.main()
