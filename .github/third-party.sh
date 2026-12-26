#!/usr/bin/env bash
# Prints the licences of the crates linked into goz for a target, such as
# x86_64-pc-windows-gnu, each text once. Run it after a build for that target,
# which leaves the sources of the crates in place.
set -euo pipefail

crates=$(cargo tree --locked --target "$1" -e normal,no-proc-macro --prefix none -f '{p} {l}' | sed 's/ (\*)$//' | sort -u)
declare -A numbers=()
list='' texts=''
while read -r name version licence; do
  [[ $name == goz ]] && continue
  used=''
  files=$(find "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$name-${version#v}" -type f -not -path '*/tests/*' \
    \( -iname '*licen[cs]e*' -o -iname 'copying*' -o -iname 'copyright*' -o -iname 'notice*' -o -path '*/LICENSES/*' \) | sort)
  if [[ -z $files ]]; then
    echo "$name $version ($licence) has no licence file" >&2
    exit 1
  fi
  while read -r file; do
    hash=$(tr -d '[:space:]' < "$file" | sha256sum) # some differ only in line breaks
    if [[ -z ${numbers[$hash]-} ]]; then
      numbers[$hash]=$((${#numbers[@]} + 1))
      texts+=$'\n'"======== Text ${numbers[$hash]} ========"$'\n\n'$(tr -d '\r' < "$file")$'\n'
    fi
    used+=" ${numbers[$hash]}"
  done <<< "$files"
  list+="$name $version: $licence, see$used"$'\n'
done <<< "$crates"

echo "goz contains these libraries. Their sources are at https://crates.io/crates/NAME/VERSION."
printf '\n%s%s' "$list" "$texts"
