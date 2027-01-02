# Releasing

1. Raise `version` in `Cargo.toml`.
2. Write `RELEASE_NOTES.md` as described below, and what people will notice in
   `NEWS` in `src/bin/rewarp/ui/pages/whats_new.rs` (shown once after the update).
3. Run `tools/check.ps1`.
4. Run the workflow "Make a release draft" on the branch, with a tag such as
   `v2.1.0`. It makes Setup, puts it into a draft release with its checksums,
   and has VirusTotal scan it and the programs it installs. Do not push the tag
   yourself: publishing the draft makes it.
5. Look at the summary of that workflow run: it has a result for Setup,
   `rewarp.exe`, `rewarp-recorder.exe` and `unins000.exe`, which removes Rewarp.
   If VirusTotal found something, scan it again with the workflow "Scan a
   release with VirusTotal". If only Microsoft flags a file, report it as below
   and scan the same file again after its answer. To change only Setup, run the
   build again with the number of the earlier run: it takes the programs of that
   one, so the scanners still know them. A build that was never published can be
   replaced under the same version number, a published one cannot.
6. Go on only once a scan is done and you have seen its result. A run that
   failed has not scanned it.
7. Merge the branch with a merge commit. The tag of the release will be for the
   commit it was built from.
8. Upload the version to the [Microsoft Store](#microsoft-store).
9. The rest happens by itself. The workflow "Publish with the Microsoft Store"
   looks every hour whether the Store has the version. Then it adds the file
   Microsoft signed, `Rewarp-Store-x64.msix`, and publishes the draft. So the
   Store, GitHub and the update in the app come out together, all with the
   programs that were scanned. To look at once, start the workflow by hand. The
   hour is the wait timer of the environment `an-hour-later` in the settings of
   the repository.

If something is wrong, that workflow publishes nothing and puts "stopped" into
the title of the draft. Look at its run, then start it by hand with the tag. To
publish without waiting for the Store, publish the draft by hand, and start the
workflow with the tag once the Store has the version: it adds the signed file.
Until then that button in the README leads to the signed file of the version before.

## False positives

Defender on a PC can flag an installed program although VirusTotal finds nothing.
Report that very file, not only Setup, as a software developer on
https://www.microsoft.com/en-us/wdsi/filesubmission. The programs are kept for
90 days as `programs-<tag>` in the workflow run that built the release. Do not
build it again meanwhile: the answer is only about that one file. The addresses
of the other scanners: https://docs.virustotal.com/docs/false-positive-contacts

## Microsoft Store

The [Store version](https://apps.microsoft.com/detail/9PHSC4N4824L) is the main download. It has
the same programs as Setup. Take them from the workflow run that built the
release and make the package from them:

```powershell
gh run download <run> --name programs-<tag> --dir dist/programs
powershell -ExecutionPolicy Bypass -File tools/store.ps1 -Programs dist/programs
```

Then upload `dist/Rewarp-Store.msix` in Partner Center. Microsoft signs it. Never
upload a package without `-Programs`: that one is built on your PC.

`tools/store-signed.ps1` gets the signed file back from the Store, for the release
on GitHub. It only takes one with the published programs inside.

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
