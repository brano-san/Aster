set -euo pipefail
status=0
overview=ARCHITECTURE.md
areas=architecture

fail() {
  echo "::error file=$1::$2"
  status=1
}

check_size() {
  local size
  size=$(wc -c < "$1" | tr -d '[:space:]')
  if (( size > $2 )); then
    fail "$1" "$1 has $size bytes, the limit is $2"
  else
    echo "$1: $size of $2 bytes"
  fi
}

check_size "$overview" 40000

shopt -s nullglob dotglob
files=$(for file in "$areas"/*; do echo "$file"; done | LC_ALL=C sort)
index=$(sed -nE "s#^\| \[[^]]+\]\(($areas/[^)]+)\) \|.*#\1#p" "$overview" | LC_ALL=C sort)

while read -r file; do
  if [[ -z "$file" ]]; then continue; fi
  check_size "$file" 60000
  if ! grep -qxF -- "$file" <<< "$index"; then
    fail "$file" "$file is missing from the index in $overview"
  fi
done <<< "$files"

while read -r entry; do
  if [[ -n "$entry" && ! -f "$entry" ]]; then
    fail "$overview" "the index names $entry, which does not exist"
  fi
done <<< "$(uniq <<< "$index")"

while read -r entry; do
  if [[ -n "$entry" ]]; then
    fail "$overview" "the index names $entry more than once"
  fi
done <<< "$(uniq -d <<< "$index")"

if [[ -z "$index" ]]; then
  fail "$overview" "$overview has no index of $areas"
fi
exit "$status"
