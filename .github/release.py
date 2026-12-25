"""Publish the two installers and, on main, the signed dev update feed."""

import base64
import hashlib
import json
import os
import re
import subprocess
from pathlib import Path


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True).strip()


def dev_version(version):
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)-dev\.(\d+)\.(\d+)", version)
    if not match:
        raise ValueError(f"Invalid dev version {version!r}")
    return tuple(map(int, match.groups()))


def manifest(version, windows, mac, url, notes, date):
    config = json.loads(Path("crates/koharu/tauri.conf.json").read_text())
    key = Path("updater.pub")
    key.write_bytes(base64.b64decode(config["plugins"]["updater"]["pubkey"], validate=True))
    platforms = {}
    for target, package in [("windows-x86_64", windows), ("darwin-aarch64", mac)]:
        signature = Path(f"{package}.sig").read_text().strip()
        decoded = Path("update.minisig")
        decoded.write_bytes(base64.b64decode(signature, validate=True))
        comment = subprocess.check_output(
            ["minisign", "-V", "-Q", "-p", key, "-m", package, "-x", decoded], text=True
        ).strip()
        if not comment.endswith(f"\tfile:{package.name}\tversion:{version}"):
            raise ValueError(f"Unexpected signed file or version for {target}")
        # Tauri always archives Koharu.app under the same name.
        if target == "darwin-aarch64":
            name = f"Koharu_{version}_aarch64.app.tar.gz"
            Path(f"{package}.sig").rename(package.with_name(f"{name}.sig"))
            package = package.rename(package.with_name(name))
        platforms[target] = {"signature": signature, "url": f"{url}/{package.name}"}

    staged = Path(f"latest-{version}.json")
    staged.write_text(json.dumps({
        "version": version, "notes": notes, "pub_date": date, "platforms": platforms
    }, indent=2))
    return staged


def publish():
    version = os.environ["VERSION"]
    sha = os.environ["GITHUB_SHA"]
    date = os.environ["RELEASE_DATE"]
    folder = Path("artifacts")
    windows = folder / f"Koharu_{version}_x64-setup.exe"
    dmg = folder / f"Koharu_{version}_aarch64.dmg"
    notes = os.environ.get("RELEASE_NOTES", "").strip() or subprocess.check_output(
        ["git", "log", "-1", "--format=%s", sha], text=True
    ).strip()
    repo = os.environ["GH_REPO"]
    dev = os.environ["GITHUB_REF"] == "refs/heads/main"
    tag = "dev-latest" if dev else os.environ["GITHUB_REF_NAME"]
    url = f"https://github.com/{repo}/releases/download/{tag}"
    body = (f"Koharu {version} · `{sha[:7]}` · {date}\n\n{notes}\n\n"
            f"[Windows x64 (NSIS)]({url}/{windows.name}) · "
            f"[macOS Apple Silicon (DMG)]({url}/{dmg.name})\n\n"
            "The macOS app is not notarized by Apple.")
    if not dev:
        gh("release", "create", tag, windows, dmg, "--verify-tag", "--title", tag, "--notes", body)
        return

    current = dev_version(version)
    staged = manifest(version, windows, folder / "Koharu.app.tar.gz", url, notes, date)
    api = f"repos/{repo}/releases"
    try:
        release_id = gh("release", "view", tag, "--json", "databaseId", "-q", ".databaseId")
    except subprocess.CalledProcessError:
        gh("release", "create", tag, "--target", sha, "--title", "Dev Latest", "--prerelease")
        release_id = gh("release", "view", tag, "--json", "databaseId", "-q", ".databaseId")

    def assets():
        pages = json.loads(gh("api", "--paginate", "--slurp", f"{api}/{release_id}/assets"))
        return {asset["name"]: asset for page in pages for asset in page}

    def rename(asset, name):
        gh("api", "-X", "PATCH", f"{api}/assets/{asset['id']}", "-f", f"name={name}")

    existing = assets()
    previous = existing.get("latest.json")
    if previous:
        old = json.loads(gh("api", f"{api}/assets/{previous['id']}", "-H", "Accept: application/octet-stream"))
        if current <= dev_version(old["version"]):
            raise ValueError("Refusing a duplicate or older dev release")

    mac = folder / f"Koharu_{version}_aarch64.app.tar.gz"
    files = [windows, dmg, mac, Path(f"{windows}.sig"), Path(f"{mac}.sig"), staged]
    # A retry can find some of its immutable assets already uploaded. Never replace
    # those bytes. Verify each digest below before switching the public feed.
    missing = [path for path in files if path.name not in existing]
    if missing:
        gh("release", "upload", tag, *missing)
    uploaded = assets()
    for path in files:
        with path.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        if uploaded[path.name]["digest"] != f"sha256:{digest}":
            raise ValueError(f"Upload digest mismatch for {path.name}")
        subprocess.run(["curl", "-fsSIL", "--retry", "3", "--retry-all-errors",
                        "-o", os.devnull, f"{url}/{path.name}"], check=True)

    # GitHub cannot replace an asset atomically. Keep the old asset available
    # by ID and restore its public name if the second rename fails.
    if previous:
        rename(previous, f"previous-{old['version']}.json")
    try:
        rename(uploaded[staged.name], "latest.json")
    except subprocess.CalledProcessError:
        if previous:
            rename(previous, "latest.json")
        raise
    gh("api", "-X", "PATCH", f"repos/{repo}/git/refs/tags/{tag}", "-f", f"sha={sha}", "-F", "force=true")
    gh("release", "edit", tag, "--prerelease", "--title", "Dev Latest", "--notes", body)


if __name__ == "__main__":
    publish()
