# Packaging

Recipes for package managers. Nothing here is published automatically.

| Path | What |
|---|---|
| `aur/lazyfile-fm/` | Arch, built from the release's source tarball |
| `aur/lazyfile-fm-bin/` | Arch, the release binary (x86_64) |
| `aur/lazyfile-git/` | Arch, the latest commit on `main` |
| `macos-app/` | `lazyfile.app` for macOS, made with [Trolley](https://github.com/weedonandscott/trolley) (pinned by checksum); `build.sh` builds it, `try.sh` opens it once |
| `../flake.nix` | Nix: `nix run github:pixtur/lazyfile`, `nix profile install github:pixtur/lazyfile` |

## Building locally

```sh
cd packaging/aur/lazyfile-git && makepkg -si   # Arch, latest commit
nix build                                       # Nix, from the repository root
```

## macOS signing

On a `v*` tag, `release.yml` signs the macOS binaries and `lazyfile.app` with a Developer ID and has Apple
notarize them. It reads these secrets from the GitHub environment `macos-signing`, which
should allow only `v*` tags:

| Secret | What |
|---|---|
| `MACOS_CERTIFICATE_P12` | the *Developer ID Application* certificate with its key, base64 |
| `MACOS_CERTIFICATE_PASSWORD` | the password of that `.p12` |
| `MACOS_KEYCHAIN_PASSWORD` | any random string, for the temporary keychain |
| `APPLE_API_KEY_P8` | App Store Connect API key, base64 |
| `APPLE_API_KEY_ID`, `APPLE_API_ISSUER_ID` | its key ID and issuer ID |

When one is missing or empty, the build of a tag fails and nothing is published. Builds without a
tag are never signed.

## After a release (tag `vX.Y.Z` pushed, binaries attached)

For `lazyfile-fm` and `lazyfile-fm-bin` (the AUR's `lazyfile-bin` is another program, a
browser for cloud storage; both install a `lazyfile` command, so they conflict):

1. Set `pkgver=X.Y.Z` and `pkgrel=1` in the PKGBUILD.
2. `updpkgsums` (fills in the checksums from the release files), then
   `makepkg --printsrcinfo > .SRCINFO`.
3. `makepkg` once to check it builds.
4. Copy `PKGBUILD` and `.SRCINFO` into the package's AUR repository
   (`ssh://aur@aur.archlinux.org/<name>.git`), commit, push.

`lazyfile-git` needs no change per release (its version comes from git); push it to the
AUR once.

The Nix flake needs nothing per release: it reads the version from `Cargo.toml` and the
dependencies from `Cargo.lock`. Its `flake.lock` is created by the first `nix` command
that uses it (commit it then, so everyone builds against the same nixpkgs).
