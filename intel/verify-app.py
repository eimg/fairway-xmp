"""Check the app, helper and every native runtime file for an Intel-specific distribution."""
import json
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from prepare_runtime import macho

app = Path(sys.argv[1]).resolve()
info = json.loads(subprocess.check_output([app / "Contents/MacOS/fairway", "--build-info"]))
if (info["commit"] != sys.argv[2] or info["modifiedSources"] or info["debug"]
        or info["architecture"] != "x86_64" or info["version"] != "0.2.1"):
    raise ValueError(f"Unexpected app identity: {info}")
runtime = app / "Contents/Resources/runtime"
manifest = json.loads((runtime / "manifest.json").read_text())
if manifest["phpVersions"] != {"8.5": "8.5.13"} or manifest["php"] != "8.5.13":
    raise ValueError("Unexpected classroom PHP manifest")
checked = 0
for file in app.rglob("*"):
    if file.is_symlink() or not macho(file):
        continue
    subprocess.run(["lipo", file, "-verify_arch", "x86_64"], check=True)
    loads = subprocess.check_output(["otool", "-arch", "x86_64", "-L", file], text=True)
    # otool prints the filename in the header, including the runner's checkout path.
    for line in loads.splitlines():
        if not line.startswith("\t"):
            continue
        dependency = line.strip().split(" (")[0]
        if dependency.startswith(("/opt/local/", "/opt/homebrew/", "/usr/local/", "@@HOMEBREW_", "/Users/runner/")):
            raise ValueError(f"{file} links to the build-machine path {dependency}")
    checked += 1
print(f"Verified x86_64 architecture and build-machine library paths in {checked} native files.")
