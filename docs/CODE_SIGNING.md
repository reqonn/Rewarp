# Code signing policy

Microsoft signs the version in the [Microsoft Store](https://apps.microsoft.com/detail/9PHSC4N4824L).
Once the Store has a version, its release on GitHub gets the same signed file: `Rewarp-Store-x64.msix`.
`Rewarp-Setup-x64.exe` is not signed yet, so Windows may show a warning. We want
to sign it once the project is bigger.

- **What gets released:** only files that [GitHub Actions](../.github/workflows/release.yml)
  builds from the source code in this repository. No release is built on a
  private PC. The Store version is [made from the same program files](RELEASING.md#microsoft-store).
- **Who may change the code:** [reqonn](https://github.com/reqonn). Pull requests
  from others are reviewed before they are merged.
- **Who approves a release:** [reqonn](https://github.com/reqonn), who sends it to the
  Microsoft Store. It comes out on GitHub [once the Store has it](RELEASING.md).
- **Privacy:** [what Rewarp does and does not send](PRIVACY.md).

Each release has a SHA-256 checksum and a VirusTotal scan, so you can check that
your download is the published file.
