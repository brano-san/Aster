set -euo pipefail
status=0
windows_crate='^windows([-_][a-z0-9_-]+)? v'
allowed_below_exception='^windows(-sys|-link|-targets|_[a-z0-9_]+) v'

tree() {
  cargo tree --locked -p "$1" -e normal,build --target all --prefix none "${@:2}"
}

for crate in aster-gfx aster-vt aster-core aster-platform aster-proto aster-vault; do
  full=$(tree "$crate")
  prune=()
  if grep -qE '^alacritty_terminal v' <<< "$full"; then prune=(--prune alacritty_terminal); fi
  own=$(tree "$crate" "${prune[@]}")
  found=$(
    grep -E "$windows_crate" <<< "$own" || true
    grep -E "$windows_crate" <<< "$full" | grep -vE "$allowed_below_exception" || true
  )
  if [[ -n "$found" ]]; then
    sort -u <<< "$found"
    echo "::error::$crate depends on Windows crates outside the alacritty_terminal exception"
    status=1
  else
    echo "$crate: isolated"
  fi
done
exit "$status"
