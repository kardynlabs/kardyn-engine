#!/usr/bin/env bash
# Sign the digest of an already built CLI with an external Ed25519 PEM key.
set -euo pipefail
binary="${1:?expected a CLI executable}"
key="${2:?expected a private key path}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
openssl pkey -in "$key" -pubout -outform DER -out "$tmp/key.der"
# RFC 8410 SubjectPublicKeyInfo for a raw 32-byte Ed25519 key.
prefix="$(od -An -tx1 -N12 "$tmp/key.der" | tr -d ' \r\n')"
[[ "$prefix" == 302a300506032b6570032100 && "$(wc -c < "$tmp/key.der")" -eq 44 ]] || {
    echo "Expected an Ed25519 key" >&2
    exit 1
}
tail -c 32 "$tmp/key.der" > "$tmp/public"
openssl dgst -sha256 -binary "$binary" | od -An -v -tx1 | tr -d ' \r\n' > "$tmp/digest"
openssl pkeyutl -sign -rawin -inkey "$key" -in "$tmp/digest" -out "$tmp/sig"
openssl pkeyutl -verify -rawin -keyform DER -pubin -inkey "$tmp/key.der" -in "$tmp/digest" -sigfile "$tmp/sig"
cp "$tmp/public" "$binary.pub"
cp "$tmp/sig" "$binary.sig"
