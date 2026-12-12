"""Build the 0.2.1 classroom runtime on a disposable macOS 15 Intel runner."""
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import prepare_runtime as rt

WORK = ROOT / ".runtime-work/intel"
DEST = rt.DEST
PORTS = Path("/opt/local")
SOURCES = {item["name"]: item for item in json.loads((ROOT / "runtime-sources.lock.json").read_text())}
LOCK = json.loads(rt.LOCK_PATH.read_text())


def compile_source(name, options):
    source = SOURCES[name]
    archive, _ = rt.download(source["url"], source["sha256"])
    directory = WORK / name
    rt.safe_extract(archive, directory, "tar")
    tree, = directory.iterdir()
    subprocess.run(["./configure", *options], cwd=tree, check=True)
    subprocess.run(["make", "-j", str(os.cpu_count() or 2)], cwd=tree, check=True)
    return tree


def compile_php_nginx():
    pg = PORTS / "lib/postgresql17"
    ssl = PORTS / "libexec/openssl3"
    os.environ.update({
        "PATH": f"{PORTS}/bin:{pg}/bin:" + os.environ["PATH"],
        "PKG_CONFIG_PATH": f"{ssl}/lib/pkgconfig:{PORTS}/lib/pkgconfig:{pg}/lib/pkgconfig:{PORTS}/share/pkgconfig",
        "CPPFLAGS": f"-I{ssl}/include -I{PORTS}/include",
        "LDFLAGS": f"-Wl,-headerpad_max_install_names -L{ssl}/lib -L{PORTS}/lib",
    })
    tree = compile_source("php@8.5", [
        "--without-pear", "--enable-fpm", "--enable-bcmath", "--enable-mbstring", "--enable-gd",
        "--with-jpeg", "--with-freetype", "--enable-intl", "--with-ldap=/opt/local", "--with-curl",
        "--with-openssl", "--with-zlib", "--with-zip", "--with-sodium", "--with-iconv=/opt/local",
        "--with-mysqli=mysqlnd", "--with-pdo-mysql=mysqlnd", f"--with-pdo-pgsql={pg}",
        f"--with-pgsql={pg}", "--enable-sockets", "--enable-pcntl", "--enable-soap",
    ])
    for sapi, name in [("cli", "php"), ("cgi", "php-cgi"), ("fpm", "php-fpm")]:
        rt.copy(tree / "sapi" / sapi / name, DEST / "php/bin" / name)
    (DEST / "php/ext").mkdir()
    for notice in ("LICENSE", "README.REDIST.BINS"):
        if (tree / notice).exists():
            rt.copy(tree / notice, DEST / "licenses/php" / notice)
    tree = compile_source("nginx", [
        "--prefix=.", "--sbin-path=bin/nginx", "--with-http_ssl_module", "--with-http_v2_module",
        "--with-http_gzip_static_module", "--with-http_stub_status_module", "--with-pcre-jit",
        "--with-compat", f"--with-cc-opt={os.environ['CPPFLAGS']}",
        f"--with-ld-opt={os.environ['LDFLAGS']}",
    ])
    for source, dest in [("objs/nginx", "nginx/bin/nginx"), ("conf/mime.types", "nginx/conf/mime.types"),
                         ("LICENSE", "licenses/nginx/LICENSE")]:
        rt.copy(tree / source, DEST / dest)


def relocate_ports():
    # Keep Oracle's own private libraries in its vendor layout. Only PHP and
    # Nginx link against MacPorts. Resolve aliases before copying each library.
    libraries = DEST / "lib"
    libraries.mkdir()
    pending = [(file, file) for part in ("php/bin", "nginx/bin") for file in (DEST / part).iterdir()]
    copied = {}
    while pending:
        binary, origin = pending.pop()
        lines = subprocess.check_output(["otool", "-L", binary], text=True).splitlines()[1:]
        for line in lines:
            original = line.strip().split(" (")[0]
            if original.startswith(("/usr/lib/", "/System/Library/")):
                continue
            dep = Path(original.replace("@loader_path/", str(origin.parent) + "/"))
            if not dep.is_absolute() or not dep.resolve().is_relative_to(PORTS):
                raise RuntimeError(f"Unexpected dependency of {origin}: {original}")
            dep = dep.resolve(strict=True)
            if dep == origin:
                continue
            target = libraries / dep.name
            if target in copied and copied[target] != dep:
                raise RuntimeError(f"Two MacPorts libraries have the same name: {dep}, {copied[target]}")
            if target not in copied:
                rt.copy(dep, target)
                target.chmod(0o755)
                copied[target] = dep
                pending.append((target, dep))
            relative = os.path.relpath(target, binary.parent)
            subprocess.run(["install_name_tool", "-change", original, "@loader_path/" + relative, binary], check=True)
        if binary.parent == libraries:
            subprocess.run(["install_name_tool", "-id", "@loader_path/" + binary.name, binary], check=True)
        subprocess.run(["codesign", "--force", "--sign", "-", binary], check=True)
    (WORK / "port-libraries.txt").write_text("".join(str(p) + "\n" for p in sorted(copied.values())))


def stage_vendor():
    url = "https://cdn.mysql.com/Downloads/MySQL-9.7/mysql-9.7.4-macos15-x86_64.tar.gz"
    archive, _ = rt.download(url, "4d5e110fe4e8fc87d6a4c30355096914be2606687cb5818a353190764302c26a")
    rt.safe_extract(archive, WORK / "oracle", "tar")
    tree, = (WORK / "oracle").iterdir()
    for name in ("mysqld", "mysql", "mysqladmin", "mysqldump", "libprotobuf-lite.24.4.0.dylib"):
        rt.copy(tree / "bin" / name, DEST / "mysql/bin" / name)
    for name in ("libssl.3.dylib", "libcrypto.3.dylib"):
        rt.copy(tree / "lib" / name, DEST / "mysql/lib" / name)
    # The server loads this standard component at runtime. Version checks alone
    # do not exercise it; the service recovery test covers account changes.
    rt.copy(tree / "lib/plugin/component_reference_cache.so",
            DEST / "mysql/lib/plugin/component_reference_cache.so")
    rt.copy(tree / "share", DEST / "mysql/share")
    rt.copy(tree / "lib/private/icudt77l", DEST / "mysql/lib/private/icudt77l")
    for notice in ("LICENSE", "docs/INFO_SRC", "docs/INFO_BIN"):
        rt.copy(tree / notice, DEST / "licenses/mysql" / Path(notice).name)
    archive, _ = rt.download("https://github.com/axllent/mailpit/releases/download/v1.34.0/mailpit-darwin-amd64.tar.gz",
                             "a497582d4e9f9a5d0eea84f8622530533dce0797cf8a4952bd7a59487e5d9c7c")
    rt.safe_extract(archive, WORK / "mailpit", "tar")
    rt.copy(WORK / "mailpit/mailpit", DEST / "mailpit/bin/mailpit")
    rt.copy(WORK / "mailpit/LICENSE", DEST / "licenses/mailpit/LICENSE")
    rt.common(DEST, LOCK, False)
    rt.fnm_runtime(DEST, LOCK, False, "macos")


if __name__ == "__main__":
    if platform.system() != "Darwin" or platform.machine() != "x86_64":
        raise SystemExit("Build on an Intel Mac.")
    WORK.mkdir(parents=True, exist_ok=True)
    rt.MANIFEST["phpVersions"] = {"8.5": "8.5.13"}
    rt.MANIFEST["minimumOS"] = {"macos": "macOS 15 x86_64"}
    compile_php_nginx()
    relocate_ports()
    stage_vendor()
    (DEST / "manifest.json").write_text(json.dumps(rt.MANIFEST, indent=2) + "\n")
    rt.copy(ROOT / "THIRD_PARTY_NOTICES.md", DEST / "THIRD_PARTY_NOTICES.md")
    rt.verify(DEST)
