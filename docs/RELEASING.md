# Releasing

1. Raise `version` in `Cargo.toml`.
2. Write `RELEASE_NOTES.md` as described below, and what people will notice in
   `NEWS` in `src/bin/rewarp/ui/pages/whats_new.rs` (shown once after the update).
3. Run `tools/check.ps1`.
4. Run the workflow "Build & Publish Release" on the branch, with a tag such as
   `v2.1.0`. It builds the installer, puts it into a draft release with its
   checksums, and has VirusTotal scan it. Do not push the tag yourself:
   publishing the draft makes it.
5. Look at the summary of that workflow run. If VirusTotal found something, scan
   it again with the workflow "Scan a release with VirusTotal". If it is still
   found, delete the draft, fix it, and go on with the next version number: a
   release tag cannot be moved or deleted.
6. Publish the draft on GitHub, but only once a scan is done and you have seen
   its result. A run that failed has not scanned it. The published file is the
   one that was scanned.
7. Check that `releases/latest/download/Rewarp-Setup-x64.exe` can be
   downloaded. The app looks there for updates, which needs a public repo.

## Release notes

Short and plain, like the patch notes of any other app.

- Start with one short sentence, such as "New audio settings and bug fixes."
- Then `### New`, `### Improved` and `### Fixed`. Leave out what is empty.
- One short line for each point: "Volume control for each app". No full stop, no
  bold names, no explanations.
- Use the words people search for: "False positives on VirusTotal".
- At most about five points in each part. Small things go into one that
  says where: "UI improvements in Audio and Games settings".
- Keep the line starting with `**To install`. The Discord bot posts all that is
  above it.
