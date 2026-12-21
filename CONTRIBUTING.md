# Contributing to Muteify Desktop

Thanks for helping. This guide covers how to set up the project, what a good change looks
like, and how releases are made.

## Reporting bugs and asking for features

Use the [issue templates](https://github.com/vitorferreira9/Muteify-Desktop/issues/new/choose).
For a bug, include the Muteify version, the Windows version, and the link you imported if
the bug is about importing. The log is in `%LOCALAPPDATA%\Muteify\Data\muteify.log`. Remove
anything personal from logs and screenshots before you post them.

Bugs of the phone app go to [Muteify for Android](https://github.com/vitorferreira9/Muteify/issues).

## Development setup

1. Install [Rust](https://rustup.rs) 1.91 or newer. On Windows, rustup offers to install the
   Visual Studio C++ build tools it needs. Install [CMake](https://cmake.org) and
   [LLVM](https://releases.llvm.org) too, which compile Whisper.
2. Clone the repository and run the tests and the app:

   ```powershell
   cargo test
   cargo run
   ```

3. Keep your own library out of it by pointing the app at another data folder:

   ```powershell
   $env:MUTEIFY_HOME = "$PWD\target\home"
   cargo run
   ```

Some tests ask the real services and are ignored by default. `cargo test -- --ignored` runs
them, to see whether a service changed. `live_download` currently fails: see the known
limitations in the [README](README.md#known-limitations).

## Making a change

- Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first. It explains the layers and the
  main decisions.
- Keep pull requests small and focused on one thing.
- Follow the existing style, and add no new dependency without a good reason.
- The app is laid out for a computer. Use menus, dialogs and side panels, not bottom bars
  and bottom sheets.
- Add or update unit tests for logic such as parsers, matching, the queue and text handling.
- Make sure `cargo test` passes without warnings. CI runs it on every pull request.
- Every text goes in both `assets/strings.xml` (English) and `assets/strings-pt.xml`
  (Brazilian Portuguese).
- For UI changes, check the smallest window (800 × 600) too, and add before and after
  screenshots to the pull request.

Label your pull request (`feature`, `bug`, and so on): the labels group the generated
release notes.

## Releases

Write commit messages (or squash-merge titles) as
[Conventional Commits](https://www.conventionalcommits.org): `feat:` for a new feature
(minor version), `fix:` for a bug fix (patch version), `feat!:` or a `BREAKING CHANGE:`
footer for a major version. `chore:`, `docs:`, `refactor:` and `test:` make no release.

On every push to `main`,
[`.github/workflows/release-please.yml`](.github/workflows/release-please.yml) updates a
pull request titled `chore(main): release x.y.z` with the next version, in `Cargo.toml` and
`Cargo.lock`, and `CHANGELOG.md`. Merging it creates the tag and the GitHub release, then
calls [`.github/workflows/release.yml`](.github/workflows/release.yml) to build the
installer. The current version is kept in `.release-please-manifest.json`.

The app shows the changelog under **What's new**. Write the Portuguese notes of the next version
in [`assets/news-pt.md`](assets/news-pt.md) before merging it; without them its notes show in
English.

A version tag can still be pushed by hand, which runs the same build. The version in
`Cargo.toml` must match the tag:

```powershell
git tag v1.2.0
git push origin v1.2.0
```

The release build:

1. checks that the tag and `Cargo.toml` name the same version;
2. runs the unit tests and builds the MSI package with
   [cargo-packager](https://github.com/crabnebula-dev/cargo-packager), which downloads the
   WiX Toolset;
3. attaches `Muteify-1.2.0-x64.msi` and its SHA-256
   checksum to the release (a tag pushed by hand gets a new release with notes generated
   from merged pull requests).

A tag with a suffix, such as `v1.3.0-1`, becomes a pre-release, which installed apps do not
update to. The suffix must be a number: MSI versions have no letters.

Installed apps find new versions through `releases/latest` of the GitHub API
(`src/data/updater.rs`). They need an MSI asset (`*.msi`) and its
`*.msi.sha256` file on the release, so keep those names. Debug builds only check when
asked in Settings.

The installer is not signed with a code-signing certificate, so Windows SmartScreen may warn
about it.

## License

By contributing, you agree that your contributions are licensed under the
[GPL-3.0](LICENSE).
