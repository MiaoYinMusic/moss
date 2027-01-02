# Updates

[中文](../../zh/development/updates.md)

Release builds update themselves. The code lives in `crates/app/src/updates`. The release script, `scripts/release.sh`, sets `MOSS_RELEASE` at build time. Moss enables updates only when it has this flag and starts from an app bundle. Local builds omit the flag by default.

1. With automatic updates on, Moss asks GitHub’s public API for the latest release every hour. With them off, it asks only when you choose **Moss → Check for Updates…**. See [Connection to GitHub](#connection-to-github).
2. If the version is newer, Moss downloads the zip, compares its SHA-256 digest with GitHub’s and unpacks it. It checks the signature for integrity and verifies that the Moss team signed the app. It runs the app once with `--version` to check that it works on this Mac. Moss stages the update in `Updates` in the user’s settings folder.
3. On quit, Moss installs the update if automatic updates are on or the user requested installation. If it quits only to start again in another language, it installs just a requested one. It waits for projects and plug-ins to close, then checks the downloaded app again (about 0.2 seconds). It swaps the two copies of Moss.app with `renamex_np(RENAME_SWAP)` so a complete app is always in place. Swapping during use would break plug-in launches, which use the same executable.
4. On the next launch, Moss removes the old version and opens **What's New in Moss** once. Choose **Moss → What's New in Moss** to read the installed version’s notes again.

When you check manually and an update is ready, Moss shows the full formatted notes in a scrollable window. Choose **Restart Now** (Return) or **When I Quit**. Escape or closing the window leaves your update preference in effect. If the release is withdrawn while the window is open, the window closes; if a newer one becomes ready, the window shows that one instead. When an update is ready, **Check for Updates…** in the Moss menu becomes **Update to Moss 0.2.15…**, for example, and opens the same window. Each profile shows What's New once per version.

If the next successful check finds no release newer than the running version, Moss discards the staged update. If you quit before then, Moss can still install a withdrawn release. Moss never rolls back an installed update automatically. Publish a higher version to replace it.

## Connection to GitHub

`Source::ask_github` in `updates/release.rs` makes every request, without a login or the GitHub CLI. The User-Agent is `Moss/` with the version. Moss sends no other information about itself or the user. The address is a constant, and no setting or environment variable changes it.

- Every connection uses HTTPS with a certificate that macOS trusts, including the redirect to the server that stores the file. HTTP and SOCKS proxies from `HTTPS_PROXY` and `ALL_PROXY` work because the encryption still ends at GitHub.
- An answer about a release may take 1 minute and 2 MiB, a download 30 minutes and 512 MiB. Moss stops at either limit.
- GitHub allows 60 requests an hour from one internet address without a login. After that, or without a network, automatic checks stay silent and Moss tries again an hour later. **Check for Updates…** shows the reason.

Tests replace GitHub with a TLS server on 127.0.0.1. Its address is a field that only test builds have. To ask the real GitHub about the latest release without downloading it, run `cargo test -p moss the_real_github_answers -- --ignored`.

Versions 0.2.8 and earlier ask through the GitHub CLI, so they need `gh` and `gh auth login` for the update to a later version. `scripts/release.sh` still uses `gh` to publish.

## Signature verification

An update must meet the requirement in `updates/signer.txt`. Apple must have issued the signing certificate (Developer ID) to the specified team. A publisher needs both release access to the repository and the certificate’s private key.

When a certificate expires, a new one from the same team works. Change teams in two steps. First use the old certificate to ship a version that accepts both teams. Wait for users to update before signing with the new certificate. Otherwise existing installations reject the update. Versions 0.2.4 and earlier check only signature integrity.

App Management in macOS also protects notarized apps from changes by programs from other teams. It allows updates from the same team. Version 0.2.4 has no team. In a test on 2026-12-16 on macOS 27.0.1, it could still replace itself with a notarized build. The test did not cover earlier systems.

If macOS blocks the swap, the old version stays in place and explains the failure on the next launch. The user can download the new version manually once. Repeat this test before changing teams.

## Signing and notarization

`scripts/bundle.sh` enables the hardened runtime for every build. See `scripts/moss.entitlements` for permissions. Plug-in processes run the same executable as Moss, so the permissions must cover their needs too. They let Moss load plug-ins signed by others, run code that plug-ins generate, let plug-ins ask to control other apps and use the microphone.

Apps that you package locally with `scripts/bundle.sh` use an ad hoc signature with the same permissions so you can catch plug-in problems before release. Programs started by `cargo run` or the UI tests run without the hardened runtime, so a missing permission does not show there. After changing permissions or plug-in loading, try plug-ins and recording in the packaged app. `scripts/release.sh` signs with a certificate, submits the app to Apple for notarization and staples the ticket to the app so Macs can open it offline.

`scripts/bundle.sh` also names the oldest macOS for Moss, now 14.4. macOS does not start a program that is linked with a function it lacks. So the script fails if Apple’s headers say that Moss is linked with anything newer. It does not check names that begin with an underscore, such as all names of C++, nor the few others that the script lists. If it fails, raise the version there and in both READMEs, or let Moss look for the function while it runs.
