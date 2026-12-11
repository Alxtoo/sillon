## Changes

<!-- Replace with the highlights, or use "Generate release notes" in the draft editor. -->

## Downloads

- `ytm-revamped-<version>-win-x64-setup.exe`: per-user installer. No administrator rights needed. It installs to `%LOCALAPPDATA%\Programs\Sillon` and adds a Start menu shortcut. Upgrading an install made before the rename keeps its folder (`%LOCALAPPDATA%\Programs\YTM Revamped`) and replaces the old "YTM Revamped" shortcuts.
- `ytm-revamped-<version>-win-x64.zip`: portable folder. Extract it and run `ytm-revamped-gpui.exe`.
- `SHA256SUMS.txt`: SHA-256 checksums of both downloads.

Requires Windows 11 x64, the Microsoft Edge WebView2 Runtime for sign-in, and a Vulkan runtime (normally installed with your graphics driver). Windows 10 x64 is not yet verified.

**Windows SmartScreen:** the installer and executables are not code-signed, so Windows may show "Windows protected your PC". Check the SHA-256 against `SHA256SUMS.txt`, then choose **More info → Run anyway**.

Sillon is an unofficial client, not affiliated with or endorsed by Google or YouTube.

Your settings, sign-in, library and history live in `%APPDATA%\ytm-revamped` and `%LOCALAPPDATA%\ytm-revamped`. Installing, upgrading and uninstalling never touch them. Quit the app fully (tray menu → Quit) before upgrading or uninstalling.
