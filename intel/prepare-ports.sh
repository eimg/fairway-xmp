#!/bin/bash
# Run on a disposable Intel macOS 15 builder only.
set -euo pipefail
test "$(uname -m)" = x86_64
test "$(sw_vers -productVersion | cut -d. -f1)" = 15
work="$RUNNER_TEMP/classroom-ports"
mkdir -p "$work"
cd "$work"
curl -fLsS --retry 3 -o base.pkg https://github.com/macports/macports-base/releases/download/v2.12.7/MacPorts-2.12.7-15-Sequoia.pkg
echo '87b2e87ed7adc4aca947b42eb7ff991614cc0edfccb486237f2bbc75f28aae63  base.pkg' | shasum -a 256 -c -
sudo installer -pkg base.pkg -target /
revision=67951d55a90ac45858b43f9066db454307ca91e5
curl -fLsS --retry 3 -o ports.tar.gz "https://codeload.github.com/macports/macports-ports/tar.gz/$revision"
tar -xzf ports.tar.gz
ports="/opt/classroom-ports-$revision"
sudo mv "macports-ports-$revision" "$ports"
# The package normally installs an official platform index. Reuse it only
# for unchanged recipes. MacPorts regenerates changed and new entries.
installed_port=$(/opt/local/bin/port -q dir zlib || true)
installed_tree=$(dirname "$(dirname "$installed_port")")
if test -n "$installed_port" && test -d "$installed_tree/_resources"; then
    sudo python3 "$GITHUB_WORKSPACE/intel/seed-index.py" "$installed_tree" "$ports"
fi
echo "file://$ports [default]" | sudo tee /opt/local/etc/macports/sources.conf
cd "$ports"
sudo /opt/local/bin/portindex > "$work/portindex.log"
sudo /opt/local/bin/port -N install pkgconfig libxml2 openssl3 curl libiconv sqlite3 zlib libpng libjpeg-turbo freetype oniguruma6 icu libsodium libzip openldap postgresql17 pcre2
