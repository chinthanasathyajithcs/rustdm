#!/bin/sh
# Checks an installed package: rustdm runs on through an update, and removing
# the package stops it and leaves nothing behind.
#   check-package.sh "<command that installs it again>" "<command that removes it>"
set -e
install_again=$1
remove=$2
# `rdm` is gone after the removal, so a copy asks whether rustdm still runs.
copy=$(mktemp -d)/rdm
cp /usr/bin/rdm "$copy"

rdm daemon start
sh -c "$install_again"
"$copy" daemon status | grep "is running on"

sh -c "$remove"
seconds=0
until "$copy" daemon status | grep "is not running"; do
    seconds=$((seconds + 1))
    if [ "$seconds" -gt 20 ]; then
        echo "rustdm still runs after its package was removed" >&2
        exit 1
    fi
    sleep 1
done
for left in /usr/bin/rdm /usr/share/rustdm /usr/share/licenses/rustdm \
    /usr/share/applications/rustdm.desktop; do
    if [ -e "$left" ]; then
        echo "$left was left behind" >&2
        exit 1
    fi
done
echo "the update and the removal are right"
