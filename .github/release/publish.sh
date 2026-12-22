set -euo pipefail
tag="$GITHUB_REF_NAME"
version="${tag#v}"
assets=("aster-$version-x86_64-windows.zip" "aster-$version-x86_64-linux.tar.gz" "aster-$version-x86_64-windows-setup.exe")
if [[ -f latest.json ]]; then assets+=(latest.json); fi
[[ "$(gh release view "$tag" --json isDraft --jq .isDraft)" == true ]]
gh release upload "$tag" "${assets[@]}" --clobber
gh release download "$tag" --dir staged
env -u GH_TOKEN signing-tool/aster-sign bundle "$version" staged
if [[ -f latest.json ]]; then cmp latest.json staged/latest.json; else [[ ! -e staged/latest.json ]]; fi
gh release edit "$tag" --draft=false
