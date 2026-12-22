set -euo pipefail
tag="$GITHUB_REF_NAME"
version="${tag#v}"
if ! gh release view "$tag" --json isDraft,body,assets > release.json; then
  notes=(--generate-notes)
  if [[ -f "docs/releases/$version.md" ]]; then notes=(--notes-file "docs/releases/$version.md"); fi
  gh release create "$tag" --draft --verify-tag --title "Aster $version" "${notes[@]}"
  gh release view "$tag" --json isDraft,body,assets > release.json
fi
if [[ "$(jq -er '.isDraft | tostring' release.json)" == false ]]; then
  gh release download "$tag" --dir published
  env -u GH_TOKEN signing-tool/aster-sign bundle "$version" published
  echo "published=true" >> "$GITHUB_OUTPUT"
  exit 0
fi
jq -e '.isDraft == true' release.json >/dev/null
jq -r '.body // ""' release.json > notes.txt
gh api --paginate "repos/$GH_REPO/releases?per_page=100" |
  jq -c --arg tag "$tag" '.[] | select(.draft == false and .prerelease == false and .tag_name != $tag) | {version: .tag_name, notes: (.body // "")}' > history.jsonl
echo "published=false" >> "$GITHUB_OUTPUT"
