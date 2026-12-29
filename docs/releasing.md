# Releasing

A `v*` tag makes CI build the archives and create a **draft** prerelease. Nothing is public until the owner publishes it.

## Checklist

- [ ] The version is the same in `crates/client/Cargo.toml`, `crates/shared/Cargo.toml` and `crates/server/Cargo.toml`, and `Cargo.lock` is up to date.
- [ ] The checks in [CONTRIBUTING](../CONTRIBUTING.md) pass, and CI is green.
- [ ] The hardware test is done ([Windows checklist](windows-testing.md)) and its failures are fixed or listed as known limits.
- [ ] `packaging/ffmpeg-source/` holds the source matching the FFmpeg in the Windows ZIP (see below).
- [ ] The date is set in `CHANGELOG.md`, and the release notes in `docs/` are current.
- [ ] All of the above is committed to `main`.
- [ ] **Owner only:** tag that commit and push the tag. The tag must be `v` plus the client version.

  ```sh
  git tag v0.1.0-alpha.1
  git push origin v0.1.0-alpha.1
  ```

- [ ] Wait for CI, then open the draft release. It should have the Linux and Windows archives, both `SHA256SUMS` files, Lith's source and the FFmpeg source.
- [ ] Download the Windows ZIP from the draft, check its SHA-256 and do the core run again: it is a new build.
- [ ] Replace the draft's placeholder text with the release notes.
- [ ] **Owner only:** publish.

## FFmpeg source

The Windows ZIP carries FFmpeg binaries under GPL version 3. Section 6 of the GPL says that whoever hands out binaries must also offer the matching source. So `packaging/ffmpeg-source/` needs the source of that exact build: FFmpeg, every library built into it, build scripts, patches, configuration and checksums. A link to a project's home page is not enough. See [its README](../packaging/ffmpeg-source/README.txt).

The release job stops if the folder holds only the README. It cannot tell whether the content is complete or matching, so check that yourself. When the FFmpeg version in `packaging/package-windows.ps1` changes, replace the source too.

## Undo a bad tag or draft

Only before publishing:

```sh
gh release delete v0.1.0-alpha.1 --yes      # if a draft was created
git push origin :refs/tags/v0.1.0-alpha.1
git tag -d v0.1.0-alpha.1
```

Fix the problem, then tag again. Delete the old draft first, or the job cannot create the new one cleanly. After publishing, do not move a tag; release a new version.
