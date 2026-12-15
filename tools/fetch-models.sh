#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Walkie — starter model fetcher for macOS / Linux (fa.tzf, en-ru-uk.tzf, silero_vad.onnx, tinylid.bin).
# Pins exact upstream commits matching Cargo.toml and verifies SHA-256 checksums before gunzip.

set -euo pipefail

OUT_DIR="${1:-$(cd "$(dirname "$0")/.." && pwd)/models}"
mkdir -p "$OUT_DIR"

TINYASR_BASE="https://raw.githubusercontent.com/dkaraush/tinyasr/169abbc3984a909935e89b4b538fa70844863233/models"
TINYLID_URL="$TINYASR_BASE/tinylid.bin.gz"

sha256_file() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        sha256sum "$1" | awk '{print $1}'
    fi
}

fetch_one() {
    local name="$1"
    local url="$2"
    local expected="$3"
    local dest="$OUT_DIR/$name"
    local gz="$OUT_DIR/$name.gz.part"
    local tmp="$OUT_DIR/$name.part"

    local marker="$OUT_DIR/.$name.gz.sha256"

    if [[ -f "$dest" && -f "$marker" ]] && [[ "$(cat "$marker")" == "$expected" ]]; then
        echo "skip   : $name (exists)"
        return
    fi

    echo "fetch  : $url"
    curl -fsSL --retry 3 --connect-timeout 15 "$url" -o "$gz"
    local actual
    actual="$(sha256_file "$gz")"
    if [[ "$actual" != "$expected" ]]; then
        rm -f "$gz"
        echo "ERROR  : SHA-256 mismatch for $name.gz (expected $expected, got $actual)" >&2
        exit 1
    fi
    echo "gunzip : $name"
    gzip -dc "$gz" > "$tmp"
    mv -f "$tmp" "$dest"
    rm -f "$gz"
    printf '%s\n' "$expected" > "$marker"
}

fetch_one "silero_vad.onnx" "$TINYASR_BASE/silero_vad.onnx.gz" "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"
fetch_one "fa.tzf"          "$TINYASR_BASE/fa.tzf.gz"          "aaec798b1752cac92070a21f76ade1eb5773d118990345006f92891978a81514"
fetch_one "en-ru-uk.tzf"    "$TINYASR_BASE/en-ru-uk.tzf.gz"    "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53"
fetch_one "tinylid.bin"     "$TINYLID_URL"                     "3c5a84e8ef21c8245f07a9fe1f3ea2c0bf1366b2a2db7ecc26668d491ecf8e79"

ls -lh "$OUT_DIR/fa.tzf" "$OUT_DIR/en-ru-uk.tzf" "$OUT_DIR/silero_vad.onnx" "$OUT_DIR/tinylid.bin"
