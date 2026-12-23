#!/usr/bin/env bash
# Has VirusTotal scan an installer, says what it found and adds the link to the
# notes of its release, which can still be a draft. Fails if there is no result.
# tools/virustotal.sh <installer> <tag>     needs VT_API_KEY, jq, and gh signed in
set -euo pipefail
file=$1 tag=$2
hash=$(sha256sum < "$file" | cut -c1-64)
link="https://www.virustotal.com/gui/file/$hash"
vt() { curl -sSf --retry 3 -H "x-apikey: $VT_API_KEY" "$@"; }
# On Windows its lines end with a carriage return.
json() { jq -r "$@" | tr -d '\r'; }
# Files over 32 MB go to an address made for each one.
to=$(vt https://www.virustotal.com/api/v3/files/upload_url | json .data)
scan=$(vt -F "file=@$file" "$to" | json .data.id)
# Links from earlier runs go first, so there is only ever one.
notes=$(gh release view "$tag" --json body --jq .body | tr -d '\r' | sed '/^\*\*VirusTotal scan:\*\*/d')
gh release edit "$tag" --notes "$notes"$'\n\n'"**VirusTotal scan:** [see the result]($link)"

say() { echo "$1"; echo "$1" >> "${GITHUB_STEP_SUMMARY:-/dev/null}"; }
# 20 minutes at most. A free key may ask 4 times a minute.
for _ in $(seq 40); do
  sleep 30
  result=$(vt "https://www.virustotal.com/api/v3/analyses/$scan") || continue
  [ "$(json .data.attributes.status <<< "$result")" = completed ] || continue
  found=$(json '.data.attributes.results | to_entries[] | select(.value.category == "malicious" or .value.category == "suspicious") | "- \(.key): \(.value.result)"' <<< "$result")
  if [ -z "$found" ]; then
    say "VirusTotal: nothing found. $link"
  else
    echo "::warning::VirusTotal found something in the installer of $tag, see the summary of this run"
    say "VirusTotal found something. Scan it once more before you publish it. $link"
    say ""
    say "$found"
  fi
  exit 0
done
echo "::error::VirusTotal is not done yet. Do not publish $tag before it is: $link"
say "VirusTotal is not done yet. Do not publish this before it is: $link"
exit 1
