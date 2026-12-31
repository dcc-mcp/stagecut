# Changelog

**[Watch the browser tutorial · 18 seconds](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)**

StageCut turns marked screenshots and keywords into timed spotlights, camera moves and highlights. The walkthrough shows desktop framing, double-click feedback and shortcut keys using edited Chrome capture frames.

## [0.15.0](https://github.com/dcc-mcp/stagecut/compare/v0.14.0...v0.15.0) (2026-12-31)


### Features

* **auto-camera:** add safe multi-aspect reframing and v2 focus tracks ([3fa773a](https://github.com/dcc-mcp/stagecut/commit/3fa773acdf54bb437b2c85205b250a192d625f9b))
* **auto-camera:** add safe multi-aspect reframing and v2 focus tracks ([457b832](https://github.com/dcc-mcp/stagecut/commit/457b832d06311e1f947347a66aff64c7f1c97ff3))
* **captions,themes:** add word-timed captions, studio palettes, font pairings, and motion-graphic cards ([432aa55](https://github.com/dcc-mcp/stagecut/commit/432aa55223d5d983d5506078b3f4614cf39fa599))
* **captions,themes:** add word-timed captions, studio palettes, font pairings, and motion-graphic cards ([37d15bd](https://github.com/dcc-mcp/stagecut/commit/37d15bd1853c7e4c232eeeddc7c45e8d429d5fe3))
* integrate GuideKit 22-mark engine, light-UI spotlight & bundled Web DOM SDK ([#85](https://github.com/dcc-mcp/stagecut/issues/85)) ([2d31fc1](https://github.com/dcc-mcp/stagecut/commit/2d31fc1072f5a8f24c683580ac42ddd1954cff61))
* preserve window recordings across brief visibility changes ([843c972](https://github.com/dcc-mcp/stagecut/commit/843c972fb8b4a026ef1ed1bd8588287c76409f44))
* preserve Windows recordings across brief minimize and restore ([04db6a0](https://github.com/dcc-mcp/stagecut/commit/04db6a08f86ece08087a5fc3f200f633e5e64b3e))


### Bug Fixes

* bound Windows capture shutdown and verify saved recordings ([e9e5949](https://github.com/dcc-mcp/stagecut/commit/e9e5949bfad42294f36e85d3012022a5ee743d03))
* fix stagecut.cmd relocation lookup and harden status-file handling ([d21f9d4](https://github.com/dcc-mcp/stagecut/commit/d21f9d4434d36c35649ef85181cc2f6343fdb114))
* preserve capture readiness across packaging and timing ([d0fc78f](https://github.com/dcc-mcp/stagecut/commit/d0fc78f3b41216ffe1f96ef8c503d89d8d6d1a31))
* preserve capture readiness across packaging and timing ([f42244e](https://github.com/dcc-mcp/stagecut/commit/f42244e4d3caada7529735cade2502aaee36c99b))
* **record:** address window restore gap and lifecycle review findings ([c136ff1](https://github.com/dcc-mcp/stagecut/commit/c136ff1dd93b07b67093082b205e6bcce145f468))
* **record:** detect Windows RDP sessions and DWM refresh rate ([#86](https://github.com/dcc-mcp/stagecut/issues/86)) ([a3bb9f0](https://github.com/dcc-mcp/stagecut/commit/a3bb9f0a4a1b8c3e27d4774775080aa5e4920089))
* **record:** handle existing ctrlc handler and close gap-sampling races ([c733567](https://github.com/dcc-mcp/stagecut/commit/c733567654eac8b1a8757d003cf9e3b70a40d330))
* **record:** run key sampling inside with_pause lock ([2828d51](https://github.com/dcc-mcp/stagecut/commit/2828d51c8159f253c44bcd7dc5757c23be35e3d6))

## [0.14.0](https://github.com/dcc-mcp/stagecut/compare/v0.13.0...v0.14.0) (2026-12-29)


### Features

* **color:** add objective scopes, LUT input validation, and regression coverage ([26335da](https://github.com/dcc-mcp/stagecut/commit/26335da0296e1be47dd32098585136649b7541c1))
* **color:** add objective scopes, LUT input validation, mask and golden regression coverage ([24a0823](https://github.com/dcc-mcp/stagecut/commit/24a08238bae2226c7597a871cc9afe80316a7dfd))
* **gif:** optimize native GIF89a encoder with shared palettes and delta frames ([#73](https://github.com/dcc-mcp/stagecut/issues/73)) ([e796278](https://github.com/dcc-mcp/stagecut/commit/e7962783efea34ad7072669aad3120c0ca1271ed))


### Bug Fixes

* **ci,color:** extract Windows runtime with PowerShell and bound scope sampling ([3319532](https://github.com/dcc-mcp/stagecut/commit/3319532111d0dc60778a366b9fb9369dd0da727f))
* **ci,color:** provision FFmpeg 8.1 runtime and address review findings ([b9782a5](https://github.com/dcc-mcp/stagecut/commit/b9782a50f57848ed2eb1f3e9ccf74a2071be8b98))
* **ci:** point Windows runtime env at extracted FFmpeg directory ([b374de5](https://github.com/dcc-mcp/stagecut/commit/b374de5482f88839900c8f10d4b475ec452a41b2))
* **color,compositor:** preserve hue saturation mass and seal backdrop corners cleanly ([53c9ded](https://github.com/dcc-mcp/stagecut/commit/53c9dede7b458a52fd1a4957199c74eb4c430f0f))
* **compositor,media:** seal opaque masks once before fades across transitions ([824545e](https://github.com/dcc-mcp/stagecut/commit/824545e8bfb50f99e20acf08a86793937a8e7088))
* finalize recordings after the bound window closes ([55e2a34](https://github.com/dcc-mcp/stagecut/commit/55e2a345c20aaa5d2a8cf52d6a53bd9be5c8af1e))
* finalize verified window recordings after target destruction ([ba4c0ce](https://github.com/dcc-mcp/stagecut/commit/ba4c0ceba84660dac96487b8799ed076f655601b))
* **gif:** prevent playback duration drift for non-divisor frame rates ([97d6977](https://github.com/dcc-mcp/stagecut/commit/97d697784a732b1bb93c26c9530f330ec8b7aba8))
* **gif:** resample exports above 50 fps and finalize encoder ([56d10d7](https://github.com/dcc-mcp/stagecut/commit/56d10d79bcaab89adf0f11eadebdb2618649ed9c))
* **gif:** use cumulative rounding for per-frame centisecond delays ([adaf749](https://github.com/dcc-mcp/stagecut/commit/adaf7490e0b99247abea74ce7b5fa09996758e97)), closes [#69](https://github.com/dcc-mcp/stagecut/issues/69)
* **media:** align decoded RGBA buffers for libswscale ([#75](https://github.com/dcc-mcp/stagecut/issues/75)) ([732dc66](https://github.com/dcc-mcp/stagecut/commit/732dc66bbb29ace931a5291da0c9ab0beeef9b22)), closes [#74](https://github.com/dcc-mcp/stagecut/issues/74)
* preserve window recordings during slow application shutdown ([08e7ab6](https://github.com/dcc-mcp/stagecut/commit/08e7ab6f3f475838b2c51978e028c755a65a5e74))
* **project,ci:** restore lut_input_space undo and use Windows PATH ([53a06f1](https://github.com/dcc-mcp/stagecut/commit/53a06f17c4bf1dee34ff1b7f22cb60df0898a787))
* **record:** follow resizes of the same Windows capture item ([#77](https://github.com/dcc-mcp/stagecut/issues/77)) ([1bec0f9](https://github.com/dcc-mcp/stagecut/commit/1bec0f99cd84273c81c8034675ad4f60e80e6e69))
* **record:** stamp source cutoffs under shared lock and document one-frame take ([dcadf7f](https://github.com/dcc-mcp/stagecut/commit/dcadf7f4e2d1abffa46b2c0a8c9a43791db32a7a))
* time recordings from the first captured frame and signal readiness ([834660b](https://github.com/dcc-mcp/stagecut/commit/834660b91923f8a79b3cb230aa6354c8f7265a5b))
* verify hidden window destruction before finalizing capture ([e3b9f7f](https://github.com/dcc-mcp/stagecut/commit/e3b9f7f58aa4fbee925b371f51b008b24147c9c8))


### Documentation

* **cli:** expose .gif output in render help, errors, doctor, and README ([ee74234](https://github.com/dcc-mcp/stagecut/commit/ee74234a8eb1806e7ee9a60b0ca94e2449667e6d))
* **skills:** require real execution evidence for tool demos ([#76](https://github.com/dcc-mcp/stagecut/issues/76)) ([d105f75](https://github.com/dcc-mcp/stagecut/commit/d105f753315bc979c1eaaba973823a32cf0047d8))

## [0.13.0](https://github.com/dcc-mcp/stagecut/compare/v0.12.0...v0.13.0) (2026-12-24)


### Features

* **audio:** add opt-in deterministic audio polish for promotional copies ([#61](https://github.com/dcc-mcp/stagecut/issues/61)) ([d58322d](https://github.com/dcc-mcp/stagecut/commit/d58322dd35f6cb2356f39e614deccf59d12fdb01))
* **compositing:** polish transitions, linear-light grading and audio crossfades ([e9cc1d0](https://github.com/dcc-mcp/stagecut/commit/e9cc1d08e19a9b7bbb62c0ac3e9e91a7b5231d20))
* **compositing:** polish transitions, linear-light grading and audio crossfades ([25e414a](https://github.com/dcc-mcp/stagecut/commit/25e414a48e636e6adf33eb78974e9c3dc25693c2))
* evidence-aware smart cuts and per-scene cadence reporting ([#60](https://github.com/dcc-mcp/stagecut/issues/60)) ([4ba2124](https://github.com/dcc-mcp/stagecut/commit/4ba2124e83039bae8f4dffef0eda70811c60ba3d))
* **matting:** add opt-in subject matting and transparent overlays ([ed6ff09](https://github.com/dcc-mcp/stagecut/commit/ed6ff096bf2d4b2e2e369ea7b2d32e6b086c0f8f))
* **matting:** add opt-in subject matting and transparent overlays ([f46129f](https://github.com/dcc-mcp/stagecut/commit/f46129fa38e0d771f3b26a8d7bcfa30e704e9f56))


### Bug Fixes

* **compositing:** address review findings on blurs, audio crossfades and grading ([5dd2564](https://github.com/dcc-mcp/stagecut/commit/5dd2564c66c1da8dd9af87afde8e90467d205324))
* **compositing:** address review findings on crossfades, grading and transitions ([456a1a0](https://github.com/dcc-mcp/stagecut/commit/456a1a074150cc0baacbab09aef1b4b2e31de9a3))
* **compositing:** address second-round review findings on parity and crossfades ([598cbfa](https://github.com/dcc-mcp/stagecut/commit/598cbfa78d6027d09a498122104326dbbf581e9f))
* **compositing:** correct clipped crossfade centers and alpha compositing ([ae91060](https://github.com/dcc-mcp/stagecut/commit/ae910603cdef8dee5bae03cf438e49bd037d5513))
* **compositing:** expose cubic zoom easing and avoid double-shifting v1 crossfade ([0beee67](https://github.com/dcc-mcp/stagecut/commit/0beee67b74da0144028135662da9abcffb099c58))
* **compositing:** use real overlapping audio crossfades and validate v2 transitions ([7978f1b](https://github.com/dcc-mcp/stagecut/commit/7978f1b890ea161419fa36347c96df08c1c14c04))
* **compositing:** wire v1 crossfades and fix windowed overlap alignment ([96e7b1c](https://github.com/dcc-mcp/stagecut/commit/96e7b1c0a066a21d87478ebe74bed7d62ddbc539))
* **matting:** align FFmpeg test guard with bundled runtime ([174f251](https://github.com/dcc-mcp/stagecut/commit/174f251cbd48e7d2810be4f636aad7205a820da6))
* **matting:** bound clip duration and replace screenplay atomically ([39ea89b](https://github.com/dcc-mcp/stagecut/commit/39ea89b8088632d0fd84bc3a17582c1363486f47))
* **matting:** handle bare relative output directory and guard paths ([5f24ca4](https://github.com/dcc-mcp/stagecut/commit/5f24ca4be6dc92ab3e6b8321e034483ee907492d))
* **matting:** harden alpha safety, redaction exposure, and timeline contract ([1a5cfde](https://github.com/dcc-mcp/stagecut/commit/1a5cfde65138dc7c134bde97b3bbd49359d2c288))
* **matting:** keep smart_cut test fixture aligned with screenplay field ([deebc2e](https://github.com/dcc-mcp/stagecut/commit/deebc2e802894efe8dc6337b9bfe7d61243efd42))
* **matting:** protect cutouts from redaction leaks and preserve alpha inputs ([30058e0](https://github.com/dcc-mcp/stagecut/commit/30058e0ce7170544c69c9493826fc68eae58ad65))
* **matting:** resolve edit.sources, bind canvas graphics, and guard fallback ([c30c863](https://github.com/dcc-mcp/stagecut/commit/c30c8636d9005f531bc1952f91e1778c1fc2f1f5))
* **matting:** tighten redaction intervals, ROI bounds, camera keys, and path rebasing ([64420b4](https://github.com/dcc-mcp/stagecut/commit/64420b4327d69870b97c900e677c145e94bf6479))
* **matting:** trigger PR head refresh ([b3374a8](https://github.com/dcc-mcp/stagecut/commit/b3374a8655bcb62ade11bd00bf4e6a5a808dfa8c))

## [0.12.0](https://github.com/dcc-mcp/stagecut/compare/v0.11.1...v0.12.0) (2026-12-20)


### Features

* summarize DCC-CUA transport timing offline ([eb6d01c](https://github.com/dcc-mcp/stagecut/commit/eb6d01c0edb46553420e1f0e19400594cd1b1f6a))


### Bug Fixes

* **audit:** detect continuous motion in small screen regions ([4db4152](https://github.com/dcc-mcp/stagecut/commit/4db4152153173ff8229ff6dbb97353771fe08bbe))
* **audit:** detect continuous motion in small screen regions ([53086b1](https://github.com/dcc-mcp/stagecut/commit/53086b1a96bcb4af2d1afa08aae5dc7f7962e55a))
* **audit:** isolate pixel motion checks and tolerate codec residuals ([4199677](https://github.com/dcc-mcp/stagecut/commit/419967763373edcffb228c9d7780ac58d465e986))


### Documentation

* **showcase:** add Antigravity + Gemini Neon Extra High pure Computer-Use Blender showcase ([170a8e1](https://github.com/dcc-mcp/stagecut/commit/170a8e137b6a2e2c37911291f3c077f90a998e1f))
* **showcase:** add pure Computer-Use Blender architecture showcase (Antigravity + Gemini Neon Extra High + DCC-CUA + StageCut) ([86b9153](https://github.com/dcc-mcp/stagecut/commit/86b9153ca3f55e36c44fd09b19b7e250f5caf932))
* **showcase:** fix pure CUA section placement ([8e76a60](https://github.com/dcc-mcp/stagecut/commit/8e76a603d6173fdddfccae87f50fddc048a4bead))
* **showcase:** restore Voxy feature section placement ([2903449](https://github.com/dcc-mcp/stagecut/commit/2903449fd73cd459f6aa03da52b98df8d88f84f2))

## [0.11.1](https://github.com/dcc-mcp/stagecut/compare/v0.11.0...v0.11.1) (2026-12-19)


### Bug Fixes

* keep StageCut releases in draft until assets are verified ([21af886](https://github.com/dcc-mcp/stagecut/commit/21af886981507e71a091e6c7b627066727f7d471))
* keep StageCut releases in draft until assets are verified ([a936663](https://github.com/dcc-mcp/stagecut/commit/a9366638ba3151b06aceb8e830c19ae46b5d9417))

## [0.11.0](https://github.com/dcc-mcp/stagecut/compare/v0.10.0...v0.11.0) (2026-12-19)


### Features

* direct camera movement from native gesture timelines ([bef9bb6](https://github.com/dcc-mcp/stagecut/commit/bef9bb64992fe9491e255d2bbb77a44b2f87b11c))

## [0.10.0](https://github.com/dcc-mcp/stagecut/compare/v0.9.0...v0.10.0) (2026-12-17)


### Features

* **auto-camera:** hybrid framing, clamp-free pan and spotlight budget ([09883ad](https://github.com/dcc-mcp/stagecut/commit/09883ad710b5cbe8c990e402cf94612242c0673b))
* improve recording, camera focus, terminal privacy and skill publishing ([0de7e28](https://github.com/dcc-mcp/stagecut/commit/0de7e282873f21ec99dfef219fb83fc1056ecdd8))


### Bug Fixes

* **update:** descriptive error when a release has no platform assets ([d09b5a8](https://github.com/dcc-mcp/stagecut/commit/d09b5a8f39eda41cfe59a620d37fdd9ad7f8ee40))
* **update:** guard check/apply against releases with missing platform assets ([de94b93](https://github.com/dcc-mcp/stagecut/commit/de94b938278044612ae4263606f049fd3ed948e1))

## [0.9.0](https://github.com/dcc-mcp/stagecut/compare/v0.8.0...v0.9.0) (2026-12-15)


### Features

* direct screen recordings and compare live motion ([02b15fd](https://github.com/dcc-mcp/stagecut/commit/02b15fd88879a5bcb64ad802d5c97feaf8a10caf))


### Bug Fixes

* preserve capture framing and respect timed effects ([c8d6276](https://github.com/dcc-mcp/stagecut/commit/c8d6276d55faf835d316136eb9587e1c1ccd60a6))
* preserve gesture timing and validate recording inputs ([5a24e7a](https://github.com/dcc-mcp/stagecut/commit/5a24e7a779b520294cc75925d81f92cc3914ba08))
* prevent duplicate releases and handle existing demo assets ([#37](https://github.com/dcc-mcp/stagecut/issues/37)) ([75cb7d0](https://github.com/dcc-mcp/stagecut/commit/75cb7d03a3d22e0138ec989536256840ff772dce))
* sample review sheets at exact output frame times ([4931174](https://github.com/dcc-mcp/stagecut/commit/493117444283401d8ed721c1555825077f4d178c))


### Documentation

* show auto camera and magnification in a replayable wind demo ([e0e0873](https://github.com/dcc-mcp/stagecut/commit/e0e08738848d6b9d4469c2ac5af04eff5515350e))

## [0.8.0](https://github.com/dcc-mcp/stagecut/compare/v0.7.1...v0.8.0) (2026-12-15)


### Features

* add reusable product edits and platform delivery profiles ([d862419](https://github.com/dcc-mcp/stagecut/commit/d862419263f11df94af7071335171a9d42a2a3a6))
* **director,audit,analyze-ref,library,compositor,skills:** post-render cadence/LUFS audit, 4-tier reference study, motion library, slice renders & multi-scene parity ([#31](https://github.com/dcc-mcp/stagecut/issues/31)) ([7fc1b7c](https://github.com/dcc-mcp/stagecut/commit/7fc1b7cf1522405f5cb7fb3a5e925aecf83a79bf))

## [0.7.1](https://github.com/dcc-mcp/stagecut/compare/v0.7.0...v0.7.1) (2026-12-14)


### Bug Fixes

* **release:** preserve FFmpeg SONAME symlinks in offline skills bundles ([#29](https://github.com/dcc-mcp/stagecut/issues/29)) ([cd2070a](https://github.com/dcc-mcp/stagecut/commit/cd2070a29af177761366b3ae4553c7b9529652bf))

## [0.7.0](https://github.com/dcc-mcp/stagecut/compare/v0.6.0...v0.7.0) (2026-12-14)


### Features

* **otio,color,stylize,skills:** editable .otiod projects, .cube 3D LUTs, stylized shaders, and mobile delivery presets ([e106fdd](https://github.com/dcc-mcp/stagecut/commit/e106fdd056c87108aa2c16896aac05b1f880f8a2))
* **record,skills:** add --show-pointer Windows capture and bilingual/privacy skill guidance ([#27](https://github.com/dcc-mcp/stagecut/issues/27)) ([d90888d](https://github.com/dcc-mcp/stagecut/commit/d90888d8382670796abdac06c8d5143051188c03))
* **record:** optimize multi-screen WGC framerate, CFR pacing, macOS capture, and sandbox guidance ([#24](https://github.com/dcc-mcp/stagecut/issues/24)) ([0b54b07](https://github.com/dcc-mcp/stagecut/commit/0b54b074f15ecf3420fbccc9615528b095b76810))


### Bug Fixes

* **distribution:** align all 9 canonical skills across updater, release assets, skills.sh, and CI validation ([#26](https://github.com/dcc-mcp/stagecut/issues/26)) ([3b9ec50](https://github.com/dcc-mcp/stagecut/commit/3b9ec501a7c84f44b4ed01fd47f4945549022d4d))

## [0.6.0](https://github.com/dcc-mcp/stagecut/compare/v0.5.0...v0.6.0) (2026-12-13)


### Features

* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([ad7a171](https://github.com/dcc-mcp/stagecut/commit/ad7a171a074e85f12360821ddadd954adad9d229))
* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([bac598e](https://github.com/dcc-mcp/stagecut/commit/bac598e51d655c2c40c78ebb9a8a4d3e82e688e6))
* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([022bae0](https://github.com/dcc-mcp/stagecut/commit/022bae0235dd21611da876064376bee6581ee86c))
* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([dffe8d3](https://github.com/dcc-mcp/stagecut/commit/dffe8d3a6713ded0d527fb1c7e43d3e7cf5ed1c0))
* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([f84f9f9](https://github.com/dcc-mcp/stagecut/commit/f84f9f9afac7427deb80f18e454b8d830ec3ed0e))
* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([ab5cfd4](https://github.com/dcc-mcp/stagecut/commit/ab5cfd41a72e81407146fc895ee75dd013080550))
* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([58123bb](https://github.com/dcc-mcp/stagecut/commit/58123bb35867d195026c61d497508ce20e821a67))
* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([c313a87](https://github.com/dcc-mcp/stagecut/commit/c313a875f43d333912d8a517da9fdefb8c7eef78))
* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([128e3a8](https://github.com/dcc-mcp/stagecut/commit/128e3a81e5e64e3114397cf151e603dfbafb9f73))
* add storyboard highlights, framing and input cues ([watch the demo](https://github.com/dcc-mcp/stagecut/blob/bb397e5c699fa1c1592b4f7b179905271f747026/assets/showcase/browser-tutorial.mp4)) ([d30fdf9](https://github.com/dcc-mcp/stagecut/commit/d30fdf9291a965a6064b6240567bc6948862f8c3))
* **compositor:** add balanced multi-line captions, live PiP insets, and Houdini 22 GUI showcase ([cac7755](https://github.com/dcc-mcp/stagecut/commit/cac7755c5135252f9683f484ded3943966876e0b))
* **compositor:** balanced multi-line captions, live PiP insets (edit.insets), and Houdini 22 GUI showcase ([487de9d](https://github.com/dcc-mcp/stagecut/commit/487de9d0b5e203a295abdd81e43cb491db411980))
* **engine,skills:** add multi-scene editor, explainers, vlog assembly, vibe motion, and multi-provider TTS ([#23](https://github.com/dcc-mcp/stagecut/issues/23)) ([7893f68](https://github.com/dcc-mcp/stagecut/commit/7893f6817a25d3793f4a9d2df83747c1a4ce96dd))
* polish studio effects, offline skills bundles, WGC capture fix & release demos ([#22](https://github.com/dcc-mcp/stagecut/issues/22)) ([99dfecf](https://github.com/dcc-mcp/stagecut/commit/99dfecfb8b475e0cde2836138a51b2551b6d3427))
* update DCC Buddy design sources ([d32b466](https://github.com/dcc-mcp/stagecut/commit/d32b4665282b0d2e85e4d767d65ed18073eb551d))
* **update:** add dcc-mcp-update-policy/v1 canonical CLI, policy, and 17-root skill sync ([#21](https://github.com/dcc-mcp/stagecut/issues/21)) ([9cb3890](https://github.com/dcc-mcp/stagecut/commit/9cb3890d7516463755a64435d46d04e85badb644))


### Bug Fixes

* align capture guidance and default frame rate evidence ([9341b53](https://github.com/dcc-mcp/stagecut/commit/9341b53e6e62982cf4ded1315d40dca33edbbb9d))
* **compositor:** avoid fast-forward pill overlap in top-right watermark ([a1be416](https://github.com/dcc-mcp/stagecut/commit/a1be4167b93fd614393fd3f2586649b1855d61ed))
* **compositor:** harden watermark layout on small and wide canvases ([d66d2b4](https://github.com/dcc-mcp/stagecut/commit/d66d2b4b16473230292b268202f94f8b75f864f6))
* **compositor:** keep top-right watermark clear of bottom chapter bar ([66cfc29](https://github.com/dcc-mcp/stagecut/commit/66cfc2915e2a5ab5e90e39d57e33f09e60c01360))
* **compositor:** prevent inset panic and caption overlap on small canvases ([54c980e](https://github.com/dcc-mcp/stagecut/commit/54c980e544f2790e9e2ec7c9eb1f291673453dd9))
* isolate Windows capture and preserve elapsed time under load ([ad7a171](https://github.com/dcc-mcp/stagecut/commit/ad7a171a074e85f12360821ddadd954adad9d229))
* isolate Windows capture and preserve elapsed time under load ([bac598e](https://github.com/dcc-mcp/stagecut/commit/bac598e51d655c2c40c78ebb9a8a4d3e82e688e6))
* isolate Windows capture and preserve elapsed time under load ([022bae0](https://github.com/dcc-mcp/stagecut/commit/022bae0235dd21611da876064376bee6581ee86c))
* isolate Windows capture and preserve elapsed time under load ([dffe8d3](https://github.com/dcc-mcp/stagecut/commit/dffe8d3a6713ded0d527fb1c7e43d3e7cf5ed1c0))
* isolate Windows capture and preserve elapsed time under load ([f84f9f9](https://github.com/dcc-mcp/stagecut/commit/f84f9f9afac7427deb80f18e454b8d830ec3ed0e))
* isolate Windows capture and preserve elapsed time under load ([ab5cfd4](https://github.com/dcc-mcp/stagecut/commit/ab5cfd41a72e81407146fc895ee75dd013080550))
* isolate Windows capture and preserve elapsed time under load ([58123bb](https://github.com/dcc-mcp/stagecut/commit/58123bb35867d195026c61d497508ce20e821a67))
* isolate Windows capture and preserve elapsed time under load ([c313a87](https://github.com/dcc-mcp/stagecut/commit/c313a875f43d333912d8a517da9fdefb8c7eef78))
* isolate Windows capture and preserve elapsed time under load ([128e3a8](https://github.com/dcc-mcp/stagecut/commit/128e3a81e5e64e3114397cf151e603dfbafb9f73))
* isolate Windows capture and preserve elapsed time under load ([d30fdf9](https://github.com/dcc-mcp/stagecut/commit/d30fdf9291a965a6064b6240567bc6948862f8c3))


### Performance

* reuse held frames and bound overlay rasterization ([ad7a171](https://github.com/dcc-mcp/stagecut/commit/ad7a171a074e85f12360821ddadd954adad9d229))
* reuse held frames and bound overlay rasterization ([bac598e](https://github.com/dcc-mcp/stagecut/commit/bac598e51d655c2c40c78ebb9a8a4d3e82e688e6))
* reuse held frames and bound overlay rasterization ([022bae0](https://github.com/dcc-mcp/stagecut/commit/022bae0235dd21611da876064376bee6581ee86c))
* reuse held frames and bound overlay rasterization ([dffe8d3](https://github.com/dcc-mcp/stagecut/commit/dffe8d3a6713ded0d527fb1c7e43d3e7cf5ed1c0))
* reuse held frames and bound overlay rasterization ([f84f9f9](https://github.com/dcc-mcp/stagecut/commit/f84f9f9afac7427deb80f18e454b8d830ec3ed0e))
* reuse held frames and bound overlay rasterization ([ab5cfd4](https://github.com/dcc-mcp/stagecut/commit/ab5cfd41a72e81407146fc895ee75dd013080550))
* reuse held frames and bound overlay rasterization ([58123bb](https://github.com/dcc-mcp/stagecut/commit/58123bb35867d195026c61d497508ce20e821a67))
* reuse held frames and bound overlay rasterization ([c313a87](https://github.com/dcc-mcp/stagecut/commit/c313a875f43d333912d8a517da9fdefb8c7eef78))
* reuse held frames and bound overlay rasterization ([128e3a8](https://github.com/dcc-mcp/stagecut/commit/128e3a81e5e64e3114397cf151e603dfbafb9f73))
* reuse held frames and bound overlay rasterization ([d30fdf9](https://github.com/dcc-mcp/stagecut/commit/d30fdf9291a965a6064b6240567bc6948862f8c3))


### Documentation

* align DCC Buddy recording and evidence guidance ([f765b55](https://github.com/dcc-mcp/stagecut/commit/f765b5553742eee676a4d85adf3164df7c27dfaf))
* align DCC Buddy recording and evidence guidance ([0447e16](https://github.com/dcc-mcp/stagecut/commit/0447e166a96d62232ff4df7241990b5c0e8008c6))

## [0.5.0](https://github.com/dcc-mcp/stagecut/compare/v0.4.0...v0.5.0) (2026-12-11)


### Features

* add shareable demos and shared CUA workflows ([7691276](https://github.com/dcc-mcp/stagecut/commit/7691276356f26b857267f5891e42d4e9950542c3))
* add StageCut PR demo settings and skills ([#16](https://github.com/dcc-mcp/stagecut/issues/16)) ([e598c8b](https://github.com/dcc-mcp/stagecut/commit/e598c8b9afe6b30353d61d08839c874ab251df8d))
* click ripples, labeled highlights, frosted redaction & homepage Voxy showcase ([#14](https://github.com/dcc-mcp/stagecut/issues/14)) ([58f11eb](https://github.com/dcc-mcp/stagecut/commit/58f11ebddba42bfd0aba51a38c51057ef2a345c2))


### Bug Fixes

* avoid an empty codec search path on Windows ([5d93d0c](https://github.com/dcc-mcp/stagecut/commit/5d93d0c3cec50a0d6198b33a6a3c3400ab4f5d04))
* avoid an empty codec search path on Windows ([c48584e](https://github.com/dcc-mcp/stagecut/commit/c48584e58d68f2223705fd2a5d712e33b4d50e7f))
* harden exports and default to 720p at 24 fps ([c641304](https://github.com/dcc-mcp/stagecut/commit/c64130478d01b05c402b70976b601b1b16e4009d))
* propagate StageCut failures from the Windows skill ([a5f81a4](https://github.com/dcc-mcp/stagecut/commit/a5f81a4b4b1ef88dfdf4b03a9167f3c469675e59))
* propagate StageCut failures from the Windows skill ([46da07c](https://github.com/dcc-mcp/stagecut/commit/46da07c1455d5b52cd4d4cfb6a0d1d2d0f9ad7d8))


### Documentation

* add tool demo recording playbook ([210866e](https://github.com/dcc-mcp/stagecut/commit/210866eaa4c8febe39cfd465b8a804cf27eaeb70))
* bind the host and panel for DCC recordings ([02a1283](https://github.com/dcc-mcp/stagecut/commit/02a1283ae7a26aef47c34da0aa1023bb85ef1c07))
* bind the host and panel for DCC recordings ([66e0fa3](https://github.com/dcc-mcp/stagecut/commit/66e0fa3e6271b05983e5bcf37f376d4963f13322))
* clarify camera key timing and host-only capture fallback ([93baa88](https://github.com/dcc-mcp/stagecut/commit/93baa887873604195cda5e4003b7e615dbe85091))
* frame subjects and ease showcase camera moves ([5f55fd6](https://github.com/dcc-mcp/stagecut/commit/5f55fd6673363dc4f590c6c654488de42cc6e962))
* stage technical showcases around real production edits ([d408eb9](https://github.com/dcc-mcp/stagecut/commit/d408eb93c5585adfb00db87606a7ad614445c4d8))
* stage technical showcases around real production edits ([fb6cdc2](https://github.com/dcc-mcp/stagecut/commit/fb6cdc2f24142cd469a5a29f6782a94df6e39973))
* tie graph capture to native export results ([cc7964b](https://github.com/dcc-mcp/stagecut/commit/cc7964b2543a67f157d3a5f909f025f602ab4e83))
