#!/bin/sh
# Builds dist/ignition-hooks_<version>_all.deb: the PowerShell module
# Ignition.Hooks, for a Debian machine (a Raspberry Pi among them) that runs
# hooks with PowerShell 7. Run it in a Debian build container with a checkout
# of Ignition at the tag being packaged mounted at /src:
#
#   docker run --rm -v <checkout>:/src debian:trixie sh /src/crates/ignition-hook/packaging/deb/build.sh
#
# The module installs beside PowerShell's own, in $PSHOME/Modules, which is on
# every user's PSModulePath, in PowerShell's versioned layout:
#
#   /opt/microsoft/powershell/7/Modules/Ignition.Hooks/<version>/
#
# so `Import-Module Ignition.Hooks -MinimumVersion <version>` finds it, and a
# newer package replaces the older version's folder. Set PSHOME_MODULES to
# package for a PowerShell installed elsewhere. The version is the module
# manifest's, which a test holds equal to Ignition's workspace version.
set -eu

SRC=${SRC:-/src}
PSHOME_MODULES=${PSHOME_MODULES:-/opt/microsoft/powershell/7/Modules}
MODULE="$SRC/crates/ignition-hook/powershell/Ignition.Hooks"
VERSION=$(sed -n "s/^ *ModuleVersion *= *'\([0-9][0-9.]*\)'.*/\1/p" "$MODULE/Ignition.Hooks.psd1")
if [ -z "$VERSION" ]; then
    echo "build.sh: no ModuleVersion in $MODULE/Ignition.Hooks.psd1" >&2
    exit 1
fi

root=$(mktemp -d)
dest="$root$PSHOME_MODULES/Ignition.Hooks/$VERSION"
mkdir -p "$dest"
cp "$MODULE/Ignition.Hooks.psd1" "$MODULE/Ignition.Hooks.psm1" "$dest/"
mkdir -p "$root/usr/share/doc/ignition-hooks"
cp "$SRC/LICENSE.txt" "$root/usr/share/doc/ignition-hooks/copyright"
# Modes are set, not inherited: mktemp makes the root 0700, and a Windows
# checkout mounted into the container shows every file as executable.
chmod 0755 "$root"
find "$root" -type d -exec chmod 0755 {} +
find "$root" -type f -exec chmod 0644 {} +

mkdir -p "$root/DEBIAN"
printf '%s\n' \
    "Package: ignition-hooks" \
    "Version: $VERSION" \
    "Architecture: all" \
    "Maintainer: Joel Lindell" \
    "Depends: powershell (>= 7.2)" \
    "Section: shells" \
    "Priority: optional" \
    "Homepage: https://github.com/caladil/Ignition" \
    "Description: PowerShell module for hooks run by a hook runner" \
    " Ignition.Hooks: what every hook a hook runner starts can call. A step, its" \
    " detail, done or why it stopped; the run's arguments from one document;" \
    " one result handed back; finding a tool; reading a JSON command line as" \
    " objects. The PowerShell half of Ignition's ignition-hook crate." \
    > "$root/DEBIAN/control"

mkdir -p "$SRC/dist"
out="$SRC/dist/ignition-hooks_${VERSION}_all.deb"
dpkg-deb --root-owner-group --build "$root" "$out"
dpkg-deb -c "$out" | awk '{print $1, $6}'
