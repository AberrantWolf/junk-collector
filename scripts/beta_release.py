#!/usr/bin/env python3
"""Decide and prepare the automatic beta release for the tip of main.

Used by .github/workflows/beta-release.yml. Commands:

  plan --head SHA      decide whether SHA is released, and as which version
  bump VERSION         set the workspace version in Cargo.toml and Cargo.lock
  check-diff           fail unless the working tree only changes version lines

`plan` never fails just because there is nothing to release: it prints
`release=false` with the reason. Results are also appended to $GITHUB_OUTPUT
when that variable is set.
"""
import argparse
import os
import pathlib
import re
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]

# Changes under these paths never reach the server binary, the container image
# or the installation bundle, so on their own they don't start a release.
# Anything not listed here counts as shippable.
NOT_SHIPPED_PREFIXES = (
    "docs/",
    ".claude/",
    ".github/",
    "web/tests/",
    "test-support/",
)
# Release workflows decide what gets published, so a change to them is released.
RELEASE_WORKFLOWS = {
    ".github/workflows/beta-release.yml",
    ".github/workflows/container-release.yml",
    ".github/workflows/container-images.yml",
}
SKIP_MARKER = "[skip release]"
PREPARE_PREFIX = "Prepare v"

BETA_VERSION = re.compile(r"^(\d+)\.(\d+)\.(\d+)-beta\.(\d+)$")
TAG = re.compile(r"^v(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z-]+)\.(\d+))?$")


class Skip(Exception):
    """Nothing should be released; the message says why."""


def tag_key(tag):
    """Order tags the way semantic versioning orders them (for the forms used here).

    Returns None for tags that aren't plain vX.Y.Z or vX.Y.Z-label.N.
    """
    match = TAG.match(tag)
    if not match:
        return None
    major, minor, patch, label, number = match.groups()
    base = (int(major), int(minor), int(patch))
    if label is None:
        return base + (1, "", 0)  # a stable release sorts after its prereleases
    return base + (0, label, int(number))


def next_version(cargo_version, tags):
    """Return (version, needs_bump, previous_beta_tag) for the next beta.

    The next number is one past the newest beta tag of the same X.Y.Z, unless
    Cargo.toml already names a higher, untagged beta (bumped by hand), in which
    case that version is released as it is. Never returns an existing tag.
    """
    match = BETA_VERSION.match(cargo_version)
    if not match:
        raise Skip(
            f"workspace version {cargo_version} is not an X.Y.Z-beta.N version; "
            "set the next beta version by hand to restart automatic betas"
        )
    base = tuple(int(part) for part in match.groups()[:3])
    cargo_number = int(match.group(4))
    base_text = ".".join(str(part) for part in base)

    numbers = []
    for tag in tags:
        key = tag_key(tag)
        if key is not None and key[:3] == base and key[3] == 0 and key[4] == "beta":
            numbers.append(key[5])
    previous = max(numbers) if numbers else None
    number = cargo_number if previous is None else max(cargo_number, previous + 1)
    version = f"{base_text}-beta.{number}"

    candidate = base + (0, "beta", number)
    newer = sorted(
        (tag for tag in tags if (key := tag_key(tag)) is not None and key >= candidate),
        key=tag_key,
    )
    if newer:
        raise Skip(
            f"tag {newer[-1]} is at or after v{version}; set the next version by hand"
        )
    previous_tag = None if previous is None else f"v{base_text}-beta.{previous}"
    return version, version != cargo_version, previous_tag


def is_shipped(path):
    """True when a change to this repository path can change what users install."""
    if path in RELEASE_WORKFLOWS:
        return True
    if "/" not in path and path.endswith(".md"):
        return False  # README.md, AGENTS.md and other top-level notes
    if path.startswith(NOT_SHIPPED_PREFIXES):
        return False
    if re.fullmatch(r"scripts/test_[^/]*\.py", path):
        return False
    if re.fullmatch(r"crates/[^/]+/tests/.*", path):
        return False
    return True


def plan(*, head, main_tip, checks_passed, message, head_tags, tags, cargo_version, changed_paths):
    """Decide what to release. `head` is the tip of main as checked out, whichever
    Checks run started this, so runs may arrive in any order. `changed_paths` is
    called with the previous tag and returns the paths changed since it."""
    if head != main_tip:
        raise Skip(f"main has moved on to {main_tip}; the run for that commit will release it")
    subject = message.splitlines()[0] if message else ""
    if subject.startswith(PREPARE_PREFIX):
        raise Skip(f"{head} is a version commit ({subject})")
    if SKIP_MARKER in message:
        raise Skip(f"the commit message contains {SKIP_MARKER}")
    released = [tag for tag in head_tags if tag_key(tag) is not None]
    if released:
        raise Skip(f"{head} is already released as {', '.join(sorted(released))}")
    if not checks_passed:
        raise Skip(f"Checks have not passed on {head} yet; its own Checks run will release it")
    version, bump, previous_tag = next_version(cargo_version, tags)
    if previous_tag is not None:
        changed = changed_paths(previous_tag)
        if not changed:
            raise Skip(f"nothing changed since {previous_tag}")
        if not any(is_shipped(path) for path in changed):
            raise Skip(f"only docs, tests or CI files changed since {previous_tag}")
    return {
        "release": "true",
        "version": version,
        "tag": f"v{version}",
        "bump": "true" if bump else "false",
        "previous_tag": previous_tag or "",
        "reason": f"releasing {head} as v{version}",
    }


def bump_manifest(text, old, new):
    """Change the [workspace.package] version line of Cargo.toml."""
    lines = text.splitlines(keepends=True)
    section = None
    changed = 0
    for index, line in enumerate(lines):
        header = re.match(r"^\s*\[([^\]]+)\]\s*$", line)
        if header:
            section = header.group(1).strip()
            continue
        if section == "workspace.package" and re.match(r'^version\s*=\s*"', line):
            if line.strip() != f'version = "{old}"':
                raise ValueError(f"unexpected workspace version line: {line.strip()}")
            lines[index] = line.replace(f'"{old}"', f'"{new}"')
            changed += 1
    if changed != 1:
        raise ValueError("Cargo.toml has no [workspace.package] version line")
    return "".join(lines)


def bump_lock(text, old, new):
    """Change the version of every local (workspace) package in Cargo.lock.

    Local packages are the [[package]] entries without a `source` line.
    """
    blocks = re.split(r"(?m)^(?=\[\[package\]\]\n)", text)
    changed = 0
    for index, block in enumerate(blocks):
        if not block.startswith("[[package]]") or re.search(r"(?m)^source = ", block):
            continue
        updated, count = re.subn(
            rf'(?m)^version = "{re.escape(old)}"$', f'version = "{new}"', block
        )
        blocks[index] = updated
        changed += count
    if changed == 0:
        raise ValueError(f"Cargo.lock has no local package at version {old}")
    return "".join(blocks), changed


def diff_problems(diff):
    """List what in a `git diff -U0` output is more than a version-line change."""
    problems = []
    current = None
    for line in diff.splitlines():
        if line.startswith("diff --git "):
            current = line.split(" b/", 1)[-1]
            if current not in ("Cargo.toml", "Cargo.lock"):
                problems.append(f"unexpected file changed: {current}")
        elif line.startswith(("+++", "---", "index ", "@@", "new file", "deleted file")):
            continue
        elif line.startswith(("+", "-")):
            if not re.fullmatch(r'[+-]version = "[^"]+"', line):
                problems.append(f"{current}: unexpected change: {line}")
    return problems


def git(*args):
    return subprocess.run(
        ["git", *args], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout


def workspace_version():
    with open(ROOT / "Cargo.toml", "rb") as handle:
        return tomllib.load(handle)["workspace"]["package"]["version"]


def write_outputs(values):
    for key, value in values.items():
        print(f"{key}={value}")
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            for key, value in values.items():
                handle.write(f"{key}={value}\n")


def command_plan(args):
    main_tip = args.main_tip or git("ls-remote", "origin", "refs/heads/main").split()[0]
    try:
        result = plan(
            head=args.head,
            main_tip=main_tip,
            checks_passed=args.checks_passed == "true",
            message=git("log", "-1", "--format=%B", args.head) if args.head == main_tip else "",
            head_tags=git("tag", "--points-at", args.head).split() if args.head == main_tip else [],
            tags=git("tag", "--list", "v*").split(),
            cargo_version=workspace_version(),
            changed_paths=lambda tag: git("diff", "--name-only", tag, args.head).split(),
        )
    except Skip as skip:
        result = {"release": "false", "reason": f"Not releasing: {skip}"}
    write_outputs(result)


def command_bump(args):
    old = workspace_version()
    if old == args.version:
        raise SystemExit(f"the workspace version is already {old}")
    manifest = ROOT / "Cargo.toml"
    lock = ROOT / "Cargo.lock"
    manifest.write_text(bump_manifest(manifest.read_text(), old, args.version))
    text, count = bump_lock(lock.read_text(), old, args.version)
    lock.write_text(text)
    print(f"Changed {old} to {args.version} in Cargo.toml and {count} Cargo.lock entries")


def command_check_diff(_args):
    problems = diff_problems(git("diff", "-U0", "HEAD"))
    untracked = git("ls-files", "--others", "--exclude-standard").split()
    problems += [f"unexpected new file: {path}" for path in untracked]
    if problems:
        print("\n".join(problems), file=sys.stderr)
        raise SystemExit(1)
    print("Only version lines changed")


def main():
    global ROOT
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--repo", type=pathlib.Path, default=ROOT, help="repository checkout to work on")
    commands = parser.add_subparsers(dest="command", required=True)
    plan_parser = commands.add_parser("plan")
    plan_parser.add_argument("--head", required=True)
    plan_parser.add_argument("--main-tip", help="defaults to origin's current main")
    plan_parser.add_argument(
        "--checks-passed", required=True, choices=["true", "false"],
        help="whether a Checks run for a push of --head succeeded",
    )
    plan_parser.set_defaults(run=command_plan)
    bump_parser = commands.add_parser("bump")
    bump_parser.add_argument("version")
    bump_parser.set_defaults(run=command_bump)
    commands.add_parser("check-diff").set_defaults(run=command_check_diff)
    args = parser.parse_args()
    ROOT = args.repo.resolve()
    args.run(args)


if __name__ == "__main__":
    main()
