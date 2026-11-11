#!/usr/bin/env python3
"""Reject dependencies that bypass documented layer boundaries."""
import pathlib
import re
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]
ALLOWED = {
    "junk-libs-pcm": set(),
    "junk-libs-dvd": set(),
    "junk-libs-process": set(),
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
    "app.tsx", "sidebar.tsx", "browse-navigation.ts", "browse-scroll-restore.ts",
    "work-navigation.ts", "running-work.tsx", "sign-in.tsx", "lazy-management.tsx",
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


# The file ownership table in docs/architecture.md: every web/src file in
# exactly one row, and the Shell row equal to SHELL_FILES.
OWNERSHIP_HEADING = "### File ownership"
UNOWNED = {"generated/api.ts"}


def ownership_rows(document_text):
    """Rows of the ownership table as (chunk, [files])."""
    section = document_text.split(OWNERSHIP_HEADING, 1)[1].split("\n### ", 1)[0]
    rows = []
    for line in section.splitlines():
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if len(cells) < 2 or not line.startswith("|") or cells[0] in ("Chunk", "---"):
            continue
        rows.append((cells[0], re.findall(r"`([^`]+\.(?:tsx|ts|css))`", cells[1])))
    return rows


def sequenced_edits(document_text):
    """The "Sequenced edits" list: (file, [chunk ids in order])."""
    section = document_text.split(OWNERSHIP_HEADING, 1)[1].split("\n### ", 1)[0]
    found = []
    for line in section.splitlines():
        match = re.match(r"- `([^`]+)`: (.+)$", line.strip())
        if match and "→" in match.group(2):
            found.append((match.group(1), [chunk.strip() for chunk in match.group(2).split("→")]))
    return found


def ownership_errors(document_text, source_dir):
    """Files in no row or several rows, rows naming missing files, and Shell drift."""
    found = []
    rows = ownership_rows(document_text)
    owners = {}
    for chunk, files in rows:
        for name in files:
            owners.setdefault(name, []).append(chunk)
    source_dir = pathlib.Path(source_dir)
    present = {str(path.relative_to(source_dir)) for path in source_dir.rglob("*") if path.is_file() and path.suffix in (".ts", ".tsx", ".css")} - UNOWNED
    for name in sorted(present - owners.keys()):
        found.append(f"web/src/{name}: in no row of the file ownership table (docs/architecture.md)")
    for name, chunks in sorted(owners.items()):
        if len(chunks) > 1:
            found.append(f"web/src/{name}: in several rows of the file ownership table ({', '.join(chunks)})")
        if name not in present:
            found.append(f"web/src/{name}: listed in the file ownership table but missing")
    chunk_ids = {chunk.split()[0] for chunk, _ in rows}
    for name, chunks in sequenced_edits(document_text):
        if name not in owners:
            found.append(f"web/src/{name}: in the sequenced edits but in no row of the file ownership table")
        for chunk in chunks:
            if chunk not in chunk_ids:
                found.append(f"web/src/{name}: sequenced edits name unknown chunk {chunk}")
        if len(set(chunks)) != len(chunks):
            found.append(f"web/src/{name}: sequenced edits repeat a chunk")
    shell = next((files for chunk, files in rows if chunk == "Shell"), [])
    if sorted(shell) != sorted(SHELL_FILES):
        found.append("SHELL_FILES in scripts/check_architecture.py differs from the Shell row of the file ownership table")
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
    errors.extend(ownership_errors((ROOT / "docs/architecture.md").read_text(), ROOT / "web/src"))

    if errors:
        raise SystemExit("\n".join(errors))
    print("Architecture and documentation link checks passed.")


if __name__ == "__main__":
    main()
