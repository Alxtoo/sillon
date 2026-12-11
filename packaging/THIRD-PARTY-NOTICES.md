# Third-party notices

Sillon itself is MIT-licensed. The components below keep their own licences;
note that the bundled libmpv build and its dependencies are GPL-licensed. This
summary is not a complete redistribution kit.

| Component | Licence | Source |
| --- | --- | --- |
| youtubei.js | MIT | https://github.com/LuanRT/YouTube.js |
| bgutils-js | MIT | https://github.com/LuanRT/BgUtils |
| happy-dom | MIT | https://github.com/capricorn86/happy-dom |
| Node.js | MIT, with separately licensed bundled components | https://github.com/nodejs/node; https://github.com/nodejs/node/blob/v24.4.0/LICENSE |
| yt-dlp | Unlicense for the project; the Windows executable includes separately licensed components | https://github.com/yt-dlp/yt-dlp; https://github.com/yt-dlp/yt-dlp/blob/master/LICENSE |
| mpv/libmpv | GPL-licensed shinchiro mpv-winbuild-cmake build; exact pinned build is recorded below | https://github.com/shinchiro/mpv-winbuild-cmake; https://github.com/mpv-player/mpv |
| GPUI Kit bundled Lucide icons | ISC (with Feather portions under MIT); full notice is included below | https://github.com/lucide-icons/lucide |
| pear-desktop ported code | MIT; attribution to the pear-desktop contributors | https://github.com/pear-devs/pear-desktop |

The package script appends the pinned libmpv build, the resolved Rust crate
licence fields and source links, the GPUI Kit Lucide notice, and the bridge bundle's
preserved third-party licence comments when emitted. The crate list is regenerated
for each package so changes to renderer features are reflected after integration.
