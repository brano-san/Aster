set -euo pipefail
tag="$GITHUB_REF_NAME"
version="${tag#v}"
sha256sum --check --strict <<< "$PACKAGES"
assets=("aster-$version-x86_64-windows.zip" "aster-$version-x86_64-linux.tar.gz" "aster-$version-x86_64-windows-setup.exe")
if [[ -f latest.json ]]; then assets+=(latest.json); fi
[[ "$(gh release view "$tag" --json isDraft --jq .isDraft)" == true ]]
gh release upload "$tag" "${assets[@]}" --clobber
gh release download "$tag" --dir staged
for asset in "${assets[@]}"; do cmp "$asset" "staged/$asset"; done
if [[ ! -f latest.json ]]; then [[ ! -e staged/latest.json ]]; fi
gh release edit "$tag" --draft=false
