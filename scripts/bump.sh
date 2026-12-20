#!/bin/sh
# Raises Prowl's version in every crate and Cargo.lock, and commits that as "Version X.Y.Z". Never pushes.
# Usage: scripts/bump.sh [patch|minor|major|X.Y.Z]   (minor when left out: 0.8.0 -> 0.9.0)
set -eu
cd "$(dirname "$0")/.."
die() { echo "bump: $1" >&2; exit 1; }

old=$(sed -n 's/^version = "\(.*\)"$/\1/p' crates/*/Cargo.toml | sort -u)
echo "$old" | grep -qxE '[0-9]+\.[0-9]+\.[0-9]+' && [ "$(echo "$old" | wc -l)" -eq 1 ] || die "the crates do not share one X.Y.Z version: $(echo $old)"
IFS=. read -r major minor patch <<EOF
$old
EOF
case ${1:-minor} in
patch) new=$major.$minor.$((patch + 1)) ;;
minor) new=$major.$((minor + 1)).0 ;;
major) new=$((major + 1)).0.0 ;;
*) new=$1 ;;
esac
echo "$new" | grep -qxE '(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*)){2}' || die "not a version: $new (patch, minor, major or X.Y.Z)"
[ "$new" != "$old" ] && [ "$(printf '%s\n' "$old" "$new" | sort -V | tail -n 1)" = "$new" ] || die "$new is not newer than $old"
[ -z "$(git status --porcelain)" ] || die "commit or stash your changes first"

# Whatever fails from here on leaves the files as they were.
trap 'git checkout -q HEAD -- Cargo.lock crates/*/Cargo.toml' EXIT
sed -i "s/^version = \"$old\"\$/version = \"$new\"/" crates/*/Cargo.toml
cargo update --workspace --offline --quiet
git commit -q -m "Version $new" -- Cargo.lock crates/*/Cargo.toml
trap - EXIT
echo "$old -> $new, committed on $(git branch --show-current). Not pushed."
