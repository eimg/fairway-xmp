"""Seed portindex with entries made from identical MacPorts recipes."""
import filecmp
from pathlib import Path
import shutil
import subprocess
import sys
import time

previous, current = map(Path, sys.argv[1:])
# The official tree may carry many platform indexes; never seed from another OS.
indexes = [previous / "PortIndex", previous / "PortIndex_darwin_24_i386/PortIndex"]
index = next((p for p in indexes if p.is_file()), None)
if index and subprocess.run(["diff", "-qr", current / "_resources/port1.0/group",
                             previous / "_resources/port1.0/group"], stdout=subprocess.DEVNULL).returncode == 0:
    import os
    seed_time = int(time.time()) - 2
    shutil.copyfile(index, current / "PortIndex")
    os.utime(current / "PortIndex", (seed_time, seed_time))
    changed = 0
    for recipe in current.glob("*/*/Portfile"):
        old = previous / recipe.relative_to(current)
        if not old.is_file() or not filecmp.cmp(old, recipe, shallow=False):
            os.utime(recipe, (seed_time + 1, seed_time + 1))
            changed += 1
    print(f"Seeded Intel port index. Recipes to refresh: {changed}")
