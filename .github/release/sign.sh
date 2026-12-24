set -euo pipefail
tag="$GITHUB_REF_NAME"
version="${tag#v}"
if [[ -z "$ASTER_UPDATE_KEY" ]]; then
  jq -e 'all(.assets[]; .name != "latest.json")' release.json >/dev/null
  echo "metadata=false" >> "$GITHUB_OUTPUT"
  echo "::notice::No ASTER_UPDATE_KEY: publishing without update metadata"
  exit 0
fi
sign=signing-tool/aster-sign
public_key="$(sed -n 's/^pub const PUBLIC_KEY: \&str = "\(.*\)";$/\1/p' crates/aster/src/update.rs)"
ASTER_UPDATE_PUBLIC_KEY="$public_key" "$sign" manifest "$version" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "https://github.com/$GITHUB_REPOSITORY/releases/download/$tag" notes.txt "aster-$version-x86_64-windows.zip" "aster-$version-x86_64-linux.tar.gz" > manifest.json
env -u ASTER_UPDATE_KEY "$sign" description manifest.json history.jsonl > description.json
jq -e '(.platforms | keys) == ["linux-x86_64","windows-x86_64"] and (.history | type) == "array"' description.json >/dev/null
mv description.json latest.json
echo "metadata=true" >> "$GITHUB_OUTPUT"
