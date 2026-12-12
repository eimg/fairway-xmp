"""Archive matching sources for the Intel-only libraries; shared sources ship with v0.2.1."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

from stage import DEST, ROOT, WORK, rt

PORT = "/opt/local/bin/port"
port_sources = ROOT / ".runtime-work/intel-port-sources"
port_sources.mkdir(exist_ok=True)
ports = set()
for line in (WORK / "port-libraries.txt").read_text().splitlines():
    owner = subprocess.check_output([PORT, "-q", "provides", line], text=True).strip()
    if not owner or len(owner.split()) != 1:
        sys.exit(f"Unknown source port for {line}: {owner}")
    ports.add(owner)
inventory = {}
for owner in sorted(ports):
    inventory[owner] = subprocess.check_output([PORT, "-q", "installed", owner], text=True).strip()
    files = subprocess.check_output([PORT, "-q", "contents", owner], text=True).splitlines()
    for entry in files:
        file = Path(entry.strip())
        if file.name.upper().startswith(("COPYING", "LICENSE", "COPYRIGHT", "NOTICE")) and file.is_file():
            rt.copy(file, DEST / "licenses" / owner / file.relative_to("/opt/local"))
    subprocess.run(["sudo", PORT, "-N", "checksum", owner], check=True)
(port_sources / "installed.json").write_text(json.dumps(inventory, indent=2) + "\n")
rt.copy(WORK / "port-libraries.txt", port_sources / "linked-libraries.txt")
rt.copy(Path("/opt/local/var/macports/distfiles"), port_sources / "distfiles")
rt.copy(Path(os.environ["RUNNER_TEMP"]) / "classroom-ports/ports.tar.gz", port_sources / "port-recipes.tar.gz")
ssl, _ = rt.download("https://github.com/openssl/openssl/releases/download/openssl-3.5.9/openssl-3.5.9.tar.gz",
                     "603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a")
rt.copy(ssl, port_sources / "oracle-openssl-3.5.9.tar.gz")
artifacts = ROOT / "artifacts"
artifacts.mkdir(exist_ok=True)
subprocess.run(["tar", "-czf", artifacts / "fairway-xmp-0.2.1-intel-additional-sources.tar.gz",
                "-C", port_sources.parent, port_sources.name], check=True)
