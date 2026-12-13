#!/usr/bin/env bash
# Checks the SPDX license of every crate in native-query's build (normal and build edges) on the release targets
# against the rewrite's allow-list. A crate offering a choice passes when one option is allowed. unicode-ident is
# `(MIT OR Apache-2.0) AND Unicode-3.0`, both parts allowed.
#   native-query/scripts/licenses.sh
set -euo pipefail
cd "$(dirname "$0")/.."
allowed='^(MIT|Apache-2.0|BSD-2-Clause|BSD-3-Clause|ISC|0BSD|CC0-1.0|Zlib|Unicode-3.0|CDLA-Permissive-2.0|Unlicense)$'
failures=$(
for target in x86_64-unknown-linux-gnu x86_64-unknown-linux-musl aarch64-unknown-linux-gnu aarch64-apple-darwin x86_64-pc-windows-msvc; do
  cargo +1.98.0 tree --locked --target "$target" -e normal,build --prefix none -f '{p}|{l}' 2>/dev/null
done | sed 's/ (proc-macro)//; s/ ([^)]*)|/|/; s/ (\*)$//' | sort -u | while IFS='|' read -r crate license; do
  [[ "$crate" == erden-query* ]] && continue
  # Every AND-part needs one allowed OR-option.
  expression=$(echo "$license" | tr -d '()' | sed 's#/# OR #g')
  ok=1
  IFS=$'\n'; for part in $(echo "$expression" | sed 's/ AND /\n/g'); do
    found=0
    for option in $(echo "$part" | sed 's/ OR /\n/g'); do
      option=$(echo "$option" | xargs)
      [[ "$option" =~ $allowed ]] && found=1
    done
    [[ $found == 1 ]] || ok=0
  done; unset IFS
  if [[ $ok == 0 ]]; then echo "not allowed: $crate $license"; fi
done
)
if [[ -n "$failures" ]]; then echo "$failures"; exit 1; fi
echo "licenses checked: all allowed"
