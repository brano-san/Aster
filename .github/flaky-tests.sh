set -euo pipefail
[[ -f "$1" ]] || exit 0
flaky=$(sed 's/\x1b\[[0-9;]*m//g' "$1" | sed -n 's/^ *FLAKY [0-9/]* *\[[^]]*\] *\(([0-9/]*) *\)*//p' | sort -u)
[[ -n "$flaky" ]] || exit 0
{
  echo '### Tests that passed only on a retry'
  echo
  sed 's/.*/- `&`/' <<< "$flaky"
} >> "$GITHUB_STEP_SUMMARY"
echo "::warning::$(wc -l <<< "$flaky") tests passed only on a retry"
