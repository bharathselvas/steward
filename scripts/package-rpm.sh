#!/usr/bin/env bash
set -euo pipefail

repo_root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cargo_version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo_root/rust/Cargo.toml" | head -n1)"
version="${1:-$cargo_version}"
release="${2:-1}"
build_number="${3:-2}"
release_notes="$repo_root/docs/releases/$version.md"
work_dir="$(mktemp -d)"
trap 'rm -rf -- "$work_dir"' EXIT

[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  echo "Version must use the numeric MAJOR.MINOR.PATCH form." >&2
  exit 1
}
[[ "$release" =~ ^[0-9]+$ && "$build_number" =~ ^[0-9]+$ ]] || {
  echo "RPM release and Flutter build number must be positive integers." >&2
  exit 1
}
[[ "$version" == "$cargo_version" ]] || {
  echo "Version $version does not match rust/Cargo.toml ($cargo_version)." >&2
  exit 1
}
command -v flutter >/dev/null || {
  echo "Flutter 3.50.x / Dart 3.14.x must be available on PATH." >&2
  exit 1
}
command -v python3 >/dev/null || {
  echo "python3 is required to verify the Flutter SDK version." >&2
  exit 1
}
flutter_metadata="$(flutter --version --machine)"
python3 -c 'import json, sys; data = json.loads(sys.argv[1]); sys.exit(0 if data.get("frameworkVersion", "").startswith("3.50.") and data.get("dartSdkVersion", "").startswith("3.14.") else 1)' "$flutter_metadata" || {
  echo "Flutter 3.50.x / Dart 3.14.x must be available on PATH." >&2
  exit 1
}
[[ -f "$release_notes" ]] || {
  echo "Release notes are required at $release_notes." >&2
  exit 1
}
command -v rpmbuild >/dev/null || {
  echo "rpmbuild is required to create the Fedora package." >&2
  exit 1
}

# Keep the builder's home directory out of the shipped binaries.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build"

cargo build --manifest-path "$repo_root/rust/Cargo.toml" --release
cd "$repo_root/apps/desktop"
flutter pub get
flutter build linux --release --build-name "$version" --build-number "$build_number"

top_dir="$work_dir/rpmbuild"
source_dir="$top_dir/SOURCES/steward-$version"
mkdir -p "$source_dir/bundle" "$top_dir/SOURCES"
cp -a build/linux/x64/release/bundle/. "$source_dir/bundle/"
tar -C "$top_dir/SOURCES" -czf \
  "$top_dir/SOURCES/steward-$version-linux-x64.tar.gz" "steward-$version"
rm -rf -- "$source_dir"
cp "$repo_root/packaging/rpm/dev.steward.desktop" "$top_dir/SOURCES/"
cp "$repo_root/packaging/rpm/dev.steward.desktop.svg" "$top_dir/SOURCES/"
cp "$repo_root/packaging/rpm/dev.steward.desktop.metainfo.xml" "$top_dir/SOURCES/"
cp "$repo_root/LICENSE" "$top_dir/SOURCES/"
cp "$release_notes" "$top_dir/SOURCES/$version.md"

rpmbuild -bb "$repo_root/packaging/rpm/steward.spec" \
  --define "_topdir $top_dir" \
  --define "version $version" \
  --define "release $release"

mkdir -p "$repo_root/dist"
cp "$top_dir/RPMS/x86_64/"*.rpm "$repo_root/dist/"
printf 'RPM created in %s/dist\n' "$repo_root"
