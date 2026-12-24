set -euo pipefail
tag="$GITHUB_REF_NAME"
version="${tag#v}"
sha256sum --check --strict <<< "$PACKAGES"
assets=("aster-$version-x86_64-windows.zip" "aster-$version-x86_64-linux.tar.gz" "aster-$version-x86_64-windows-setup.exe")
if [[ -f latest.json ]]; then assets+=(latest.json); fi
draft="$(gh release view "$tag" --json isDraft --jq .isDraft)"
if [[ "$draft" == true ]]; then
  gh release upload "$tag" "${assets[@]}" --clobber
else
  [[ "$draft" == false ]]
  echo "::notice::The release $tag is already public, checking its files"
fi
gh release download "$tag" --dir staged
for asset in "${assets[@]}"; do cmp "$asset" "staged/$asset"; done
if [[ ! -f latest.json ]]; then [[ ! -e staged/latest.json ]]; fi
if [[ "$draft" == true ]]; then gh release edit "$tag" --draft=false; fi
