#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
project_root="$(cd -- "${script_dir}/.." && pwd)"
release_root="${project_root}/release"

resolve_release_dir() {
  if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
    printf '%s\n' "${CARGO_TARGET_DIR}/release"
    return
  fi
  if [[ -d "${project_root}/target/release" ]]; then
    printf '%s\n' "${project_root}/target/release"
    return
  fi
  if [[ -d "${project_root}/src-tauri/target/release" ]]; then
    printf '%s\n' "${project_root}/src-tauri/target/release"
    return
  fi
  printf '%s\n' "${project_root}/target/release"
}

skip_build=0
for arg in "$@"; do
  case "$arg" in
    --skip-build)
      skip_build=1
      ;;
    -h|--help)
      echo "Usage: $0 [--skip-build]"
      echo "Builds and collects SeamForge release bundles for macOS or Linux into release/."
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

os_name="$(uname -s)"
raw_arch="$(uname -m)"
case "$raw_arch" in
  arm64|aarch64) arch="arm64" ;;
  x86_64|amd64) arch="x64" ;;
  *) arch="$raw_arch" ;;
esac

mkdir -p "$release_root"
staging_dir=""
cleanup() {
  if [[ -n "$staging_dir" && -d "$staging_dir" ]]; then
    rm -rf "$staging_dir"
  fi
}
trap cleanup EXIT

copy_docs_to() {
  local dest="$1"
  for doc in LICENSE THIRD_PARTY_LICENSES.md; do
    if [[ -f "${project_root}/${doc}" ]]; then
      cp "${project_root}/${doc}" "${dest}/${doc}"
    fi
  done
}

cd "$project_root"

case "$os_name" in
  Darwin)
    if [[ "$skip_build" -eq 0 ]]; then
      npx tauri build --bundles app,dmg
    fi

    release_dir="$(resolve_release_dir)"
    bundle_root="${release_dir}/bundle"
    dmg_src="$(find "${bundle_root}/dmg" -maxdepth 1 -type f -name '*.dmg' 2>/dev/null | head -n 1 || true)"
    app_src="${bundle_root}/macos/SeamForge.app"

    if [[ -n "$dmg_src" && -f "$dmg_src" ]]; then
      dmg_out="${release_root}/SeamForge-macos-${arch}.dmg"
      cp -f "$dmg_src" "$dmg_out"
      echo "macOS DMG: ${dmg_out} ($(du -h "$dmg_out" | awk '{print $1}'))"
    else
      echo "Error: no .dmg artifact found under ${bundle_root}/dmg" >&2
      exit 1
    fi

    if [[ -d "$app_src" ]]; then
      staging_dir="$(mktemp -d "${release_root}/.staging-macos.XXXXXX")"
      cp -Rp "$app_src" "${staging_dir}/SeamForge.app"
      copy_docs_to "$staging_dir"
      app_tar="${release_root}/SeamForge-macos-${arch}.app.tar.gz"
      rm -f "$app_tar"
      tar -czf "$app_tar" -C "$staging_dir" .
      echo "macOS app archive: ${app_tar} ($(du -h "$app_tar" | awk '{print $1}'))"
    else
      echo "Error: SeamForge.app not found at ${app_src}" >&2
      exit 1
    fi
    ;;

  Linux)
    if [[ "$skip_build" -eq 0 ]]; then
      APPIMAGE_EXTRACT_AND_RUN="${APPIMAGE_EXTRACT_AND_RUN:-1}" npx tauri build --bundles appimage,deb
    fi

    release_dir="$(resolve_release_dir)"
    bundle_root="${release_dir}/bundle"
    appimage_src="$(find "${bundle_root}/appimage" -maxdepth 1 -type f -name '*.AppImage' 2>/dev/null | head -n 1 || true)"
    deb_src="$(find "${bundle_root}/deb" -maxdepth 1 -type f -name '*.deb' 2>/dev/null | head -n 1 || true)"
    bin_src="${release_dir}/seamforge"

    missing=0

    if [[ -n "$appimage_src" && -f "$appimage_src" ]]; then
      appimage_out="${release_root}/SeamForge-linux-${arch}.AppImage"
      cp -f "$appimage_src" "$appimage_out"
      chmod +x "$appimage_out"
      echo "Linux AppImage: ${appimage_out} ($(du -h "$appimage_out" | awk '{print $1}'))"
    else
      echo "Error: no .AppImage artifact found under ${bundle_root}/appimage" >&2
      missing=1
    fi

    if [[ -n "$deb_src" && -f "$deb_src" ]]; then
      deb_out="${release_root}/SeamForge-linux-${arch}.deb"
      cp -f "$deb_src" "$deb_out"
      echo "Linux DEB: ${deb_out} ($(du -h "$deb_out" | awk '{print $1}'))"
    else
      echo "Error: no .deb artifact found under ${bundle_root}/deb" >&2
      missing=1
    fi

    if [[ -f "$bin_src" ]]; then
      staging_dir="$(mktemp -d "${release_root}/.staging-linux.XXXXXX")"
      cp -p "$bin_src" "${staging_dir}/seamforge"
      chmod +x "${staging_dir}/seamforge"
      copy_docs_to "$staging_dir"
      tar_out="${release_root}/SeamForge-linux-${arch}.tar.gz"
      rm -f "$tar_out"
      tar -czf "$tar_out" -C "$staging_dir" .
      echo "Linux tarball: ${tar_out} ($(du -h "$tar_out" | awk '{print $1}'))"
    else
      echo "Error: Linux release binary not found at ${bin_src}" >&2
      missing=1
    fi

    if [[ "$missing" -ne 0 ]]; then
      exit 1
    fi
    ;;

  *)
    echo "Unsupported OS for package-unix.sh: ${os_name}. Use scripts/package-portable.ps1 on Windows." >&2
    exit 1
    ;;
esac
