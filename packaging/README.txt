Sillon - portable Windows x64 package

Sillon is an unofficial YouTube Music client. It is not affiliated with or
endorsed by Google or YouTube.

Extract the entire zip into a writable folder, then run ytm-revamped-gpui.exe.
The setup exe from the same release installs these same files per user into
%LOCALAPPDATA%\Programs\Sillon (an install made before the rename keeps
%LOCALAPPDATA%\Programs\YTM Revamped); uninstall it from Apps & features.
Keep ytm-revamped-sign-in.exe (the app's isolated sign-in helper),
ytm-revamped-cli.exe and the four companions (node.exe,
bridge.mjs, libmpv-2.dll, yt-dlp.exe) together. No system Node.js or mpv
installation is needed. ytm-revamped-cli.exe is the command-line companion.

Requirements
- Windows 11 x64 (verified). Windows 10 x64 is intended but not yet
  verified; do not rely on it until it is.
- A D3D11-capable graphics driver with 4x MSAA support.
- Microsoft Edge WebView2 Runtime for the sign-in window.
- Vulkan runtime (vulkan-1.dll), normally installed with the graphics drivers.
  If it is missing, install or update your GPU driver, or install the Vulkan
  Runtime from LunarG/Khronos (https://vulkan.lunarg.com/sdk/home#windows).
The Microsoft C++ runtime does not need to be installed separately.

This is a portable application folder, not a portable user profile. Settings,
YouTube session and Last.fm session live in %APPDATA%\ytm-revamped\. Cache,
images and logs live in %LOCALAPPDATA%\ytm-revamped\. Session files are encrypted
for your Windows account. Never share these folders or config.toml. For a
separate test profile, start the app with --profile and an absolute folder path.

If ytm-revamped-gpui.exe refuses to start with "Previous launch failed during
GPU startup", an earlier GPUI start left the file gpu_starting in the data
folder (%LOCALAPPDATA%\ytm-revamped\, or <profile>\data\ with --profile).
The marker is removed 2 seconds after the first successful frame if none
failed, or on an orderly exit after at least one successful frame with none
failed. A crash after it was removed does not cause this refusal.
Check the newest log in %LOCALAPPDATA%\ytm-revamped\logs, or
<profile>\data\logs. Quit the app, then delete gpu_starting to let it try
again. If it fails again, report the log (remove anything personal first).
If the app says "This profile is already running", or a launch does nothing,
an earlier process still holds the profile: end it first.

Discord and Last.fm (optional)
Follow the repository guide (https://github.com/Alxtoo/sillon),
docs/ui/customization.md, section "Set up Discord and Last.fm". Quit fully
from the notification-area menu before editing
%APPDATA%\ytm-revamped\config.toml; hiding the window is not enough.

For Discord, create your own application in the Discord developer portal,
name it as your status should read (for example "YouTube Music"), and copy
its Application ID into app_id under
[integrations.discord]. Set enabled = true and start Discord.

For Last.fm, create an API account at last.fm/api/account/create. Put your
api_key and api_secret under [integrations.lastfm] and set enabled = true.
Update existing tables instead of adding duplicates. Restart the app, open
Settings, choose "Connect Last.fm" and approve access in your browser.
The API secret is plain text in config.toml; keep it private.

Updating
Open Settings > About > Check now from the default profile. Close other copies
of Sillon first. An installed copy can update and restart. From the zip,
Install on Windows installs or upgrades the Windows copy and opens it after
confirmation. Your portable folder stays unchanged.

To stay portable, choose Open Releases, extract the new zip into a fresh
folder and run its exe. User data remains in the locations above;
do not copy it into the application folder. Keep the old package until the new
one works. SHA256SUMS.txt lists SHA-256 checksums for the nine payload files;
it does not hash itself.

Sillon is MIT-licensed (see LICENSE in the repository). Bundled components
keep their own licences; see THIRD-PARTY-NOTICES.md for their sources and
licence summaries.
