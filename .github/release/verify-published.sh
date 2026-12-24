set -euo pipefail
tag="$GITHUB_REF_NAME"
version="${tag#v}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fail() {
  echo "::error::$1"
  exit 1
}

verify() {
  openssl pkeyutl -verify -pubin -keyform DER -inkey "$work/key.der" -rawin -in "$1" -sigfile "$2" >/dev/null
}

jq -e '.publishedAt as $at | [.assets[] | select(.name | test("^(aster-|latest[.]json$)")) | .createdAt <= $at] | all' release.json >/dev/null ||
  fail "An asset of the release $tag was uploaded after the publication"

public_key="$(sed -n 's/^pub const PUBLIC_KEY: \&str = "\(.*\)";$/\1/p' crates/aster/src/update.rs)"
{
  printf '\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00'
  base64 -d <<< "$public_key"
} > "$work/key.der"

check_archive() {
  local platform="$1" name="$2" signature proof
  signature="$(jq -er ".platforms[\"$platform\"].signature" published/latest.json)"
  proof="$(jq -er ".proofs[\"$platform\"]" published/latest.json)"
  printf 'aster-update:1\n%s\n%s\n%s\n%s' "$version" "$platform" "https://github.com/$GITHUB_REPOSITORY/releases/download/$tag/$name" "$signature" > "$work/expected"
  base64 -d <<< "${proof%%.*}" > "$work/payload"
  base64 -d <<< "${proof#*.}" > "$work/proof.sig"
  base64 -d <<< "$signature" > "$work/archive.sig"
  cmp "$work/expected" "$work/payload" || fail "The published description of $name belongs to another release"
  verify "$work/payload" "$work/proof.sig" || fail "The published description of $name has a wrong signature"
  verify "published/$name" "$work/archive.sig" || fail "The published file $name differs from the signed one"
  echo "$name: signature is valid"
}

check_archive windows-x86_64 "aster-$version-x86_64-windows.zip"
check_archive linux-x86_64 "aster-$version-x86_64-linux.tar.gz"
