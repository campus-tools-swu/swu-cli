"""Generate release checksums and a Scoop manifest from cargo-dist's six archives."""
import hashlib
import json
from pathlib import Path
from urllib.parse import urljoin

ROOT = Path(__file__).resolve().parents[2]


def generate(distrib: Path, output: Path) -> None:
    plan = json.loads((distrib / "plan-dist-manifest.json").read_text(encoding="utf-8-sig"))
    release, = [item for item in plan["releases"] if item["app_name"] == "swu-cli"]
    hosted = release["hosting"]["github"]
    base = urljoin(hosted["artifact_base_url"], hosted["artifact_download_path"]) + "/"
    checksums = {}
    architectures = {}
    for arch, scoop_arch in [("x86_64", "64bit"), ("aarch64", "arm64")]:
        for platform in ["pc-windows-msvc", "unknown-linux-musl", "apple-darwin"]:
            windows = platform == "pc-windows-msvc"
            ext = "zip" if windows else "tar.xz"
            name = f"swu-cli-{arch}-{platform}.{ext}"
            if name not in release["artifacts"]:
                raise ValueError(f"Missing archive in release plan: {name}")
            digest = hashlib.sha256()
            with (distrib / name).open("rb") as archive:
                for chunk in iter(lambda: archive.read(1024 * 1024), b""):
                    digest.update(chunk)
            hexdigest = digest.hexdigest()
            reported = (distrib / f"{name}.sha256").read_text(encoding="utf-8").split()[0]
            if hexdigest != reported:
                raise ValueError(f"Digest mismatch: {name}")
            checksums[name] = hexdigest
            if windows:
                architectures[scoop_arch] = {"url": base + name, "hash": hexdigest}
    manifest = {
        "version": release["app_version"],
        "description": "Southwest University campus services CLI",
        "homepage": f"https://github.com/{hosted['owner']}/{hosted['repo']}",
        "license": "AGPL-3.0-only",
        "architecture": architectures,
        "bin": "swu.exe",
    }
    output.mkdir(parents=True, exist_ok=True)
    (output / "swu-cli.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    (output / "SHA256SUMS").write_text(
        "".join(f"{checksums[name]}  {name}\n" for name in sorted(checksums)), encoding="utf-8"
    )


if __name__ == "__main__":
    generate(ROOT / "target" / "distrib", ROOT / "target" / "release-metadata")
