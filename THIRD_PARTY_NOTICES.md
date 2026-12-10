# Third-Party Notices

StageCut is licensed under the Apache License, Version 2.0 (see [LICENSE](LICENSE)).

## Embedded Font

### DejaVu Sans (`assets/DejaVuSans.ttf`)
- Source: https://dejavu-fonts.github.io/
- License: Bitstream Vera Fonts License / Arev Fonts License / Public Domain
- Copyright (c) 2003 by Bitstream, Inc. All Rights Reserved. Bitstream Vera is a trademark of Bitstream, Inc.
- DejaVu changes are in the public domain.

## Runtime Dynamic Dependencies (Not Vendored in Git)

StageCut dynamically loads user-replaceable FFmpeg 8.1.x shared libraries at runtime (`libavutil` 60, `libavcodec` 62, `libavformat` 62, `libavfilter` 11, `libswscale` 9, optional `libswresample` 6 and `libavdevice` 62). Use `scripts/build-ffmpeg.sh` and `sources.lock.json` to build them from upstream source:

- **FFmpeg 8.1.3** — GNU Lesser General Public License v2.1 or later (LGPL-2.1-or-later), https://ffmpeg.org/
- **libvpx 1.17.0** — BSD-3-Clause, https://chromium.googlesource.com/webm/libvpx
- **Opus 1.5.2** — BSD-3-Clause, https://opus-codec.org/

- **OpenH264 2.6.0** (encoder only) - BSD-2-Clause, https://github.com/cisco/openh264

When distributing compiled binaries bundled with FFmpeg shared libraries (for example in GitHub Releases), you must keep FFmpeg dynamically linked and user-replaceable, include the LGPL 2.1 license text, and provide corresponding FFmpeg source code per LGPL 2.1 Section 6.
