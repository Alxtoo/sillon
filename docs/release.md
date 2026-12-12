# Releases

Each release ships two Windows x64 downloads built from the same staged package folder:

- `ytm-revamped-<version>-win-x64-setup.exe`: a per-user Inno Setup 6 installer (`packaging/installer.iss`). It needs no administrator rights.
- `ytm-revamped-<version>-win-x64.zip`: the portable package (`packaging/README.txt`).

`SHA256SUMS.txt` lists the SHA-256 of both. The ZIP folder also carries its own `SHA256SUMS.txt` for the nine payload files. Nothing is Authenticode-signed. A release that installed copies should update to also carries `latest.json`, the update manifest, whose installer signature is a minisign signature (see [Updates](#updates)).

## Cut a release

1. Set `version` under `[workspace.package]` in the root `Cargo.toml`, for example `0.2.0` or `0.2.0-beta.1`. Run `cargo check --workspace` so `Cargo.lock` picks it up, then merge the change to `main`.
2. Tag that commit with the same version and push only the tag:
   ```
   git tag v0.2.0
   git push origin v0.2.0
   ```
3. `.github/workflows/release.yml` checks that the tag equals the Cargo version, then runs the CI build and tests. It packages the ZIP and installer, installs and uninstalls the installer silently, and creates a **draft** GitHub release with the three files attached. A tag containing `-` (such as `v0.2.0-beta.1`) is marked as a pre-release.
4. Open the draft under Releases. Fill in **Changes** from the [release-notes template](../packaging/release-notes.md), or use **Generate release notes**. Download the installer, check its hash against `SHA256SUMS.txt`, install it once.
5. Sign that downloaded installer on your machine, from a checkout of the release tag, and attach the `latest.json` it writes to the draft (the key never goes to CI). `sign` refuses an installer whose version resource is not `--version`, and a `--version` that is not the checkout's Cargo version:
   ```
   cargo run -p ytm-app-runtime --example update-sign -- sign --key "$env:USERPROFILE\.sillon\updater.key" --file <downloaded setup.exe> --version 0.2.0
   ```
6. Publish. To reach installed copies, publish it as the **latest release, not a pre-release** (see [Updates](#updates)).

A manual **Run workflow**, on a branch or a tag, builds the same three files as a workflow artifact and never creates a release. Only a pushed `v*` tag does. Without GitHub Actions, build locally (below) and attach the files to a draft release by hand.

## Build locally

Install Inno Setup 6 once: `winget install --id JRSoftware.InnoSetup -e --scope user`. The script finds `ISCC.exe` on `PATH`, in `%LOCALAPPDATA%\Programs\Inno Setup 6`, or in `Program Files (x86)\Inno Setup 6`. Then run:

```
pwsh tools/package.ps1 -Installer
```

`-Installer` implies `-Zip`, and refuses to build while `crates/app-runtime/src/updates/public_key.txt` still holds the placeholder. Add `-SignKey "$env:USERPROFILE\.sillon\updater.key"` to also sign the installer and write `dist/latest.json`. It writes `dist/ytm-revamped-<version>-win-x64.zip`, `dist/ytm-revamped-<version>-win-x64-setup.exe` and `dist/SHA256SUMS.txt`, plus the unpacked `dist/ytm-revamped-<version>/` folder. The version comes from Cargo metadata. Add `-SkipBuild` to reuse existing release binaries. With `-Installer`, the staged `ytm-revamped-gpui.exe` must carry that version as its ProductVersion and contain the key line of `public_key.txt`, so a stale `-SkipBuild` binary is never stamped or signed as a newer release.

Smoke-test the installer, ideally on a test account with no installed copy:

```
pwsh tools/test-installer.ps1 -Setup dist/ytm-revamped-<version>-win-x64-setup.exe -Payload dist/ytm-revamped-<version> [-Upgrade] [-Launch]
```

The test refuses to run while the app or its shortcuts are installed for the current user. It checks that Setup refuses a folder inside either app data folder, installs silently into a scratch folder and compares every file with the staged package. It checks the Apps & features entry and both shortcuts, then uninstalls and confirms the installed files, shortcuts and entry are gone while a profile sentinel file stays. `-Upgrade` first installs an older build (compiled with ISCC under the pre-rename name "YTM Revamped") and adds user files and a profile to the install folder: the upgrade, run without `/DIR`, must reuse that folder, it must replace the old "YTM Revamped" shortcuts with "Sillon" ones, and upgrade and uninstall must keep the user files. `-Launch` starts the installed app on the scratch `--profile`, checks that Setup and Uninstall both refuse while it runs, then closes its window.

The upgrade smoke test also holds the installer mutex during a competing launch and tries the older test installer again after the upgrade. Both attempts must fail while the current installation stays intact.

## Updates

Sillon uses the GitHub release marked **latest**. The updater lives in `crates/app-runtime/src/updates.rs` and the **Settings → About → Updates** controls in `crates/app-gpui/src/view/updates.rs`.

- **Installed copy.** Sillon compares the running executable with the registered `<install folder>\ytm-revamped-gpui.exe` by file identity. **Install … and restart** upgrades that installation.
- **Detection.** Each check reads the Windows registration again. If it was unavailable at startup, **Check now** can recover the correct installation mode. A confirmation for one mode cannot authorize the other.
- **Portable copy.** Choose **Check now** and then **Install on Windows** to install or upgrade the per-user Windows copy. The confirmation names the version and explains that playback stops, the installed copy opens and the portable folder stays unchanged. **Open Releases** remains available for users who prefer to download another ZIP. Portable builds up to 0.2.0 only offered **Open Releases**. On those builds, use the Start menu shortcut to update an existing installation or download the setup executable once.

- **When.** With *Check for updates automatically* on (`check_updates = true` in `config.toml`, the default), the app fetches `https://github.com/Alxtoo/sillon/releases/latest/download/latest.json` 15 s after start and then every 24 h. **Check now** works with the setting off. Nothing else is sent, and no check runs while the setting is off: turning it off wins over a check that is due at the same moment and abandons an automatic check in flight. A newer version shows one notice per version per run ("Sillon <version> is available").
- **Confirmation and download.** Both actions open a Windows dialog naming the version. Sillon downloads the installer into memory (at most 128 MiB, 120 s) and verifies its signature. It writes the file to a fresh `%LOCALAPPDATA%\ytm-revamped\updates\attempt-<random>\sillon-update-setup.exe` and keeps the file open against writes and deletion until Setup starts. If the confirmed version or installation mode changes, the updater stops.
- **Handoff.** Sillon records the version in `updates\pending-update.txt` and adds a second line, `windows`, for a portable install. It starts Setup with `/SILENT /SUPPRESSMSGBOXES /NORESTART /RELAUNCH /LOG=%LOCALAPPDATA%\ytm-revamped\updates\sillon-update-setup.log` and quits. Setup waits up to 60 seconds for the app to release its mutex, installs the Windows copy and launches it.
- **Did it finish?** On startup, the updater cleans up old attempt folders. While Setup is still running, the updater keeps the marker. Otherwise it removes the marker and compares the target with the running version for a normal update or the registered Windows version for a portable install. If the target was not reached, Sillon shows a message with the log path.
- **Competing installers.** Starting with 0.2.1, Setup takes a shared installer mutex before waiting for Sillon to exit. It checks the registered version again before copying files. It refuses downgrades and automatic reinstalls. Running the exact same version manually still allows a repair. Installers downloaded before 0.2.1 do not have these checks.
- **Refusals before Setup**, checked before the download and again just before Setup starts:
  - The installation mode must still match the confirmed action. Sillon refuses an unreadable or incomplete Windows registration and protects an equal or newer installed version from replacement.
  - Another running `ytm-revamped-gpui.exe` (another profile, or a portable copy) holds the mutex Setup waits for: "Close the other Sillon window first, then install the update."
  - A `--profile` session never runs Setup, because the relaunch starts the default profile: "Updates install only from the default profile. Restart Sillon without --profile, or download the new version from Releases." This is simpler and safer than passing the profile path through Setup's command line.
- **Errors** are shown under the buttons: offline, no `latest.json` published yet (HTTP 404), an invalid manifest, a download that leaves GitHub or exceeds the cap, and a bad signature.

### Manifest format

`latest.json` is unsigned and treated as untrusted:

```json
{
  "version": "0.2.0",
  "url": "https://github.com/Alxtoo/sillon/releases/download/v0.2.0/ytm-revamped-0.2.0-win-x64-setup.exe",
  "signature": "untrusted comment: ...\n<base64>\ntrusted comment: sillon-update 0.2.0\n<base64>\n",
  "notes": "https://github.com/Alxtoo/sillon/releases/tag/v0.2.0",
  "pub_date": "2026-12-11"
}
```

- `version` must be semver. Updates require a newer version by semver precedence, ignoring build metadata. Only a manual **Check now** from a portable copy can offer the same version for installation on Windows when the installed copy is older or absent. This does not trigger an update notification. Older releases are always ignored. The dialog and the trusted comment use the full version.
- `url` must be `https` on port 443, without user info, on `github.com`, `objects.githubusercontent.com` or `release-assets.githubusercontent.com`. Every redirect (at most 5) must satisfy the same rules.
- `signature` is the text of a minisign `.minisig` file for the installer bytes, made with the Ed25519 key (the app refuses any other key algorithm) whose public half is compiled into the app. Its trusted comment must be exactly `sillon-update <version>`, so a signed older installer cannot be replayed under a newer version.
- `notes` and `pub_date` are informational. Unknown fields are ignored. The file may be at most 64 KiB.

### Update signing key

Create the key once, outside the repository. The tool refuses a secret or public key path inside any worktree that `git worktree list` registers for this repository (it needs git for that check), never overwrites a file, and only makes Ed25519 keys. `sign` likewise refuses a key file inside a worktree, and any key that is not Ed25519:

```
cargo run -p ytm-app-runtime --example update-sign -- keygen --out "$env:USERPROFILE\.sillon\updater.key" --pub "$env:USERPROFILE\.sillon\updater.pub"
```

The secret key is not password-protected: keep it private and backed up. Losing it means installed copies cannot verify later updates, so users would have to install the next release by hand. Replace the contents of `crates/app-runtime/src/updates/public_key.txt` with `updater.pub` and commit that. `update-sign sign` refuses to write a manifest that this public key cannot verify.

### Publishing an update

1. Build with the key in place: `pwsh tools/package.ps1 -Installer -SignKey "$env:USERPROFILE\.sillon\updater.key"`, or sign a CI-built installer as in [Cut a release](#cut-a-release) step 5. `latest.json` names `https://github.com/Alxtoo/sillon/releases/download/v<version>/<setup file name>`, so the tag must be `v<version>` and the attached file name unchanged.
2. Attach the setup `.exe` and `latest.json` (plus the ZIP and `SHA256SUMS.txt`) to the release.
3. Publish it as a normal release. GitHub's `/releases/latest` ignores pre-releases and drafts, so a pre-release never reaches installed copies; neither does a release without `latest.json` ("No update has been published yet.").

## Install, upgrade and uninstall

- The default install folder is `%LOCALAPPDATA%\Programs\Sillon`. Setup adds a Start menu shortcut and an optional desktop shortcut (off by default). It registers an Apps & features entry with the version, publisher and app icon.
- Silent install: `ytm-revamped-<version>-win-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART [/DIR="<folder>"]`.
- Running a newer installer upgrades in place, because the `AppId` never changes. Setup reuses the registered folder and skips the folder page. It overwrites the shipped files and leaves every other file in the folder alone.
- Upgrading an install made while the app was called "YTM Revamped" keeps its folder (`%LOCALAPPDATA%\Programs\YTM Revamped`), the same `AppId`, user data and Apps & features entry (renamed to Sillon). `[InstallDelete]` removes the old `YTM Revamped.lnk` Start menu and desktop shortcuts, and Setup creates `Sillon.lnk` ones (the desktop shortcut only if that task is chosen, which Setup remembers from the previous install).
- Setup refuses an install folder that is, contains or sits inside `%APPDATA%\ytm-revamped` or `%LOCALAPPDATA%\ytm-revamped`.
- A first install, or a move to another folder, needs a new or empty folder. Only an upgrade of the registered folder writes into a folder that already has files, so a shipped file never replaces one Setup did not install.
- An upgrade refuses, and lists the files, when the new release ships a name that already exists in the install folder but is not in the previous release's `SHA256SUMS.txt` there (a file you saved under that name). Move those files out and run Setup again. If that `SHA256SUMS.txt` is missing, every shipped name counts as foreign: uninstall and install again.
- The app holds the `Local\YtmRevamped.App` mutex while it runs (`AppMutex`). Setup and the uninstaller ask you to quit it first; silent runs fail instead.

### Retiring a file

Upgrades never delete files on their own. When a release stops shipping a file, add its exact name to `[InstallDelete]` in `packaging/installer.iss`, one line per file: `Type: files; Name: "{app}\<file name>"`. Never use a wildcard or a folder there. Each line deletes that exact path whatever its contents, so it would also delete a file a user saved under that name. Review that list in the release pull request. Without such a line, the old file stays in the install folder until uninstall.

### Install behaviour

These are standard Inno Setup behaviours, kept on purpose:

- Uninstall (Apps & features, or `unins000.exe /VERYSILENT` in the install folder) removes exactly the files Setup installed, even ones you edited, and the shortcuts. It removes the install folder only if it is then empty, so files you added stay together with the folder.
- User data under `%APPDATA%\ytm-revamped` and `%LOCALAPPDATA%\ytm-revamped` is never touched.
- Choosing the desktop-shortcut task (re)creates the `Sillon` desktop shortcut, replacing one with that name. Every install also deletes `YTM Revamped.lnk` from the Start menu and desktop, including one you made yourself under that name.

## User data

Settings, the YouTube and Last.fm sessions and `config.toml` live in `%APPDATA%\ytm-revamped`. The databases, image cache, logs and `gpu_starting` marker live in `%LOCALAPPDATA%\ytm-revamped`. With `--profile <folder>`, everything lives in `<folder>\config` and `<folder>\data`. The installer and uninstaller never create, change or delete any of these, so uninstalling keeps your data. Delete those folders by hand to remove it. Keep a `--profile` folder outside the install folder anyway, so that removing the install folder by hand cannot take it along.

## SmartScreen

The installer and executables are unsigned. Windows SmartScreen may show "Windows protected your PC" for a new download. SmartScreen decides by reputation, so the warning can appear for any new release. Users can check the file against `SHA256SUMS.txt`, then choose **More info → Run anyway**.
