#!/usr/bin/env python3
"""Reject dependencies that bypass documented layer boundaries."""
import pathlib
import re
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]
ALLOWED = {
    "junk-libs-pcm": set(),
    "collector-cd-identity": set(),
    "collector-core": set(),
    "collector-api-types": {"collector-core"},
    "collector-media": {"collector-core", "collector-api-types"},
    "collector-modules": {"collector-core"},
    "collector-app": {"collector-core", "collector-modules", "collector-api-types"},
    "collector-providers": {"collector-core", "collector-api-types", "collector-app", "collector-modules"},
    "collector-store": {"collector-core", "collector-app"},
    "collector-client": {"collector-core", "collector-api-types"},
    "collector-server": {"collector-core", "collector-api-types", "collector-modules", "collector-app", "collector-providers", "collector-store", "collector-client", "collector-media"},
}
FORBIDDEN_IN_DOMAIN = {"tokio", "reqwest", "axum", "rusqlite", "sqlx", "slint", "egui", "eframe", "cpal"}
# Web shell files lay out pages for every collection type. They ask the type
# registry (web/src/collection-types.ts) and must never name a type id, or a
# new type would need edits all over the shell.
SHELL_FILES = [
    "app.tsx", "sidebar.tsx", "browse-navigation.ts", "browse-location.ts", "browse-scroll-restore.ts",
    "work-navigation.ts", "running-work.tsx", "sign-in.tsx", "lazy-management.ts",
    "album-playback.ts", "entry-page.tsx", "entry-tab.ts", "entry-parts.tsx",
    "settings-page.tsx", "settings-sections.tsx", "action-menu.tsx", "more-button.tsx",
    "info-help.tsx", "dialog.ts", "authentication-coordinator.ts", "operation-scope.ts",
    "use-operation-scope.ts", "work-progress.tsx", "collection-chooser.tsx", "selected-collection-model.ts",
    "grant-command.ts",
]
TYPE_ID = re.compile(r"org\.junk\.[a-z]")


def shell_type_id_errors(source_dir):
    """Lines in shell files that name a collection type id."""
    found = []
    for name in SHELL_FILES:
        path = pathlib.Path(source_dir) / name
        if not path.exists():
            found.append(f"web/src/{name}: listed in SHELL_FILES but missing")
            continue
        for number, line in enumerate(path.read_text().splitlines(), 1):
            if TYPE_ID.search(line):
                found.append(f"web/src/{name}:{number}: shell files ask the type registry instead of naming a type id")
    return found


def main():
    errors = []
    for manifest in (ROOT / "crates").glob("*/Cargo.toml"):
        data = tomllib.loads(manifest.read_text())
        name = data["package"]["name"]
        if name not in ALLOWED:
            errors.append(f"{name}: add the new crate to ALLOWED in scripts/check_architecture.py")
            continue
        dependencies = data.get("dependencies", {})
        for dependency in dependencies:
            if dependency.startswith("collector-") and dependency not in ALLOWED[name]:
                errors.append(f"{name} -> {dependency}: dependency bypasses the architecture")
            if name in {"collector-core", "collector-modules"} and dependency in FORBIDDEN_IN_DOMAIN:
                errors.append(f"{name} -> {dependency}: domain code cannot own infrastructure")

    for source in (ROOT / "crates/collector-server/src").rglob("*.rs"):
        if re.search(r"\bstate\.store\b", source.read_text()):
            errors.append(
                f"{source.relative_to(ROOT)}: HTTP policy must call application services, not Store"
            )

    # Check relative links in Markdown docs.
    for document in [ROOT / "README.md", ROOT / "AGENTS.md", *(ROOT / "docs").rglob("*.md")]:
        text = document.read_text()
        for target in re.findall(r"\[[^]]+\]\(([^)]+)\)", text):
            target = target.split("#", 1)[0]
            if not target or "://" in target or target.startswith(("#", "mailto:")):
                continue
            if not (document.parent / target).resolve().exists():
                errors.append(f"{document.relative_to(ROOT)}: missing link target {target}")

    errors.extend(shell_type_id_errors(ROOT / "web/src"))

    if errors:
        raise SystemExit("\n".join(errors))
    print("Architecture and documentation link checks passed.")


if __name__ == "__main__":
    main()
