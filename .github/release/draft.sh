set -euo pipefail
tag="$GITHUB_REF_NAME"
version="${tag#v}"
sha256sum "aster-$version-x86_64-windows.zip" "aster-$version-x86_64-linux.tar.gz" "aster-$version-x86_64-windows-setup.exe" > packages.sha256
if ! gh release view "$tag" --json isDraft,body,assets,publishedAt > release.json 2> view-error.txt; then
  cat view-error.txt >&2
  if ! grep -Fxq "release not found" view-error.txt; then
    echo "::error::Cannot tell whether the release $tag exists"
    exit 1
  fi
  notes=(--generate-notes)
  if [[ -f "docs/releases/$version.md" ]]; then notes=(--notes-file "docs/releases/$version.md"); fi
  gh release create "$tag" --draft --verify-tag --title "Aster $version" "${notes[@]}"
  gh release view "$tag" --json isDraft,body,assets,publishedAt > release.json
fi
if [[ "$(jq -er '.isDraft | tostring' release.json)" == false ]]; then
  gh release download "$tag" --dir published
  identical=true
  (cd published && sha256sum --check --strict ../packages.sha256) || identical=false
  if [[ -f published/latest.json ]]; then
    bash .github/release/verify-published.sh
  elif [[ "$identical" == false ]]; then
    echo "::error::The release $tag has no signatures and differs from this build"
    exit 1
  fi
  if [[ "$identical" == false ]]; then
    test -s "published/aster-$version-x86_64-windows-setup.exe"
    echo "::warning::This build differs from the published one. The signed archives are valid, the setup program has no signature and was checked only by its upload time"
  fi
  echo "published=true" >> "$GITHUB_OUTPUT"
  exit 0
fi
jq -e '.isDraft == true' release.json >/dev/null
jq -r '.body // ""' release.json > notes.txt
gh api --paginate "repos/$GH_REPO/releases?per_page=100" |
  jq -c --arg tag "$tag" '.[] | select(.draft == false and .prerelease == false and .tag_name != $tag) | {version: .tag_name, notes: (.body // "")}' > history.jsonl
{
  echo "published=false"
  echo "packages<<END_OF_PACKAGES"
  cat packages.sha256
  echo "END_OF_PACKAGES"
} >> "$GITHUB_OUTPUT"
