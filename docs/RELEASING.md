# Releasing

1. Raise `version` in `Cargo.toml`.
2. Write what changed in `RELEASE_NOTES.md`: one sentence on what it is about,
   then `### New`, `### Better` and `### Fixed` (leave out what is empty). New
   things get a bold name and say how to use them. No code words, and nothing
   that nobody would notice. Keep the line starting with `**To install`: the
   Discord bot posts all that is above it. Then write what people will notice in
   `NEWS` in `src/ui/clean/whats_new.rs` (shown once after the update).
3. Run `tools/check.ps1`.
4. Push a tag such as `v2.1.0`. The release workflow builds the installer, puts
   it into a draft release with its checksums, and has VirusTotal scan it.
5. Look at the summary of that workflow run. If VirusTotal found something, scan
   it again with the workflow "Scan a release with VirusTotal". If it is still
   found, delete the draft, fix it, and go on with the next version number: a
   release tag cannot be moved or deleted.
6. Publish the draft on GitHub, but only once a scan is done and you have seen
   its result. A run that failed has not scanned it. The published file is the
   one that was scanned.
7. Check that `releases/latest/download/Rewarp-Setup-x64.exe` can be
   downloaded. The app looks there for updates, which needs a public repo.
