#!/usr/bin/env bash
# Has VirusTotal scan an installer and adds the link to the notes of its release.
# tools/virustotal.sh <installer> <tag>     needs VT_API_KEY, and gh signed in
set -euo pipefail
file=$1 tag=$2
hash=$(sha256sum < "$file" | cut -c1-64)
link="https://www.virustotal.com/gui/file/$hash"
# Files over 32 MB go to an address made for each one.
to=$(curl -sSf -H "x-apikey: $VT_API_KEY" https://www.virustotal.com/api/v3/files/upload_url | sed -n 's/.*"data": *"\([^"]*\)".*/\1/p')
curl -sSf -o /dev/null -H "x-apikey: $VT_API_KEY" -F "file=@$file" "$to"
# Links from earlier runs go first, so there is only ever one.
notes=$(gh release view "$tag" --json body --jq .body | tr -d '\r' | sed '/^\*\*VirusTotal scan:\*\*/d')
gh release edit "$tag" --notes "$notes"$'\n\n'"**VirusTotal scan:** $link"
echo "$link"
