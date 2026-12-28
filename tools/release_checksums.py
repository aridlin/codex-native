"""Build SHA256SUMS from the two locally tested files and GitHub's uploaded assets.

Run in the asset directory. Pipe the GitHub REST release JSON to stdin
after uploading both files to the draft and before publishing the release.
"""

import hashlib
import json
from pathlib import Path
import re
import sys

ASSET = "codex-native-linux-x86_64"


def checksums(tag, release):
    part = r"(?:0|[1-9][0-9]*)"
    if not re.fullmatch(rf"v{part}\.{part}\.{part}", tag):
        raise ValueError("Expected a stable vX.Y.Z tag")
    if release["tag_name"] != tag or release["prerelease"] is not False:
        raise ValueError("Release tag mismatch or prerelease")
    lines = []
    for name in (ASSET, ASSET + ".tar.gz"):
        asset, = [a for a in release["assets"] if a["name"] == name]
        path = Path(name)
        size = path.stat().st_size
        if asset["state"] != "uploaded" or asset["size"] != size:
            raise ValueError(f"{name} upload is incomplete")
        if name == ASSET:
            if not 64 <= size <= 64 * 1024 * 1024:
                raise ValueError("Binary size is outside updater limits")
            executable_size = size
        with path.open("rb") as stream:
            sha = hashlib.file_digest(stream, "sha256").hexdigest()
        if asset["digest"] != f"sha256:{sha}":
            raise ValueError(f"{name} GitHub digest mismatch")
        lines.append(f"{sha}  {name}")
    lines.append(f"# codex-native {tag} {executable_size}")
    return "\n".join(lines)


if __name__ == "__main__":
    print(checksums(sys.argv[1], json.load(sys.stdin)))
