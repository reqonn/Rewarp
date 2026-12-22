# Releasing

1. Raise `version` in `Cargo.toml`.
2. Write what changed in `RELEASE_NOTES.md`: one sentence on what it is about,
   then `### New`, `### Better` and `### Fixed` (leave out what is empty). New
   things get a bold name and say how to use them. No code words, and nothing
   that nobody would notice. Keep the line starting with `**To install`: the
   Discord bot posts all that is above it. Then write what people will notice in
   `NEWS` in `src/ui/clean/whats_new.rs` (shown once after the update).
3. Run `tools/check.ps1`.
4. Push a tag such as `v2.1.0`. The release workflow builds the installer and
   publishes it with its checksums.
5. Check that `releases/latest/download/Rewarp-Setup-x64.exe` can be
   downloaded. The app looks there for updates, which needs a public repo.
