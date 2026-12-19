# Follow the wind from a gauge to a tree

[Watch the side-by-side edit](../../assets/showcase/auto-camera.mp4) or
[inspect the original](pine.mp4). The source is a silent, original animation
at 960 × 1080 and 24 fps. The percentage drives the illustration and has no
physical units. The edit uses two authored focus tracks without pointer events.

| Story time | Watch the right pane |
| --- | --- |
| 1.9 s | The camera frames the full gauge as the value rises from 18% to 82%. |
| 5.5 s | The camera pans directly to the moving crown, then returns to the full view. |
| 10.2 s | A 2.2× lens enlarges the percentage as it falls. The tree stays visible. |

## Rebuild the comparison

Build StageCut from this checkout with MP4 support. Run these commands in a
fresh copy of this directory with `stagecut` on your path. All inputs are
relative to this directory. The commands create new files and refuse to
overwrite an existing edit.

~~~sh
stagecut auto-camera source.json --focus-track focus.json --zoom 1.86 --response-ms 900 --dwell-ms 650 -o camera.json --json
stagecut auto-camera camera.json --focus-track lens.json --zoom 2.2 --dwell-ms 500 --magnifier -o directed.json --json
stagecut validate directed.json --json
stagecut lint directed.json --json
stagecut render directed.json -o directed.mp4 --json
stagecut validate compare.json --json
stagecut lint compare.json --json
stagecut review-sheet compare.json -o sheet.png --blind --json
stagecut render compare.json -o compare.mp4 --json
stagecut audit compare.mp4 --json
~~~

The first pass writes seven keyframes. The second keeps those moves and adds
one lens. The archived video uses the earlier spotlight treatment. The current
planner leaves both areas undimmed because their padded rectangles extend
beyond the zoomed view. Try changing the second rectangle in
[focus.json](focus.json) to follow a different branch. Coordinates and
milliseconds refer to the original video. Add `--dry-run` and omit `-o`
to preview a plan.

[compare.json](compare.json) plays both sides at normal speed. The directed
video includes one extra cover frame, so its first story frame starts at
1/24 s. The right pane uses offsets of 42 ms and 9542 ms to match the left
pane at 0 ms and 9500 ms. Check the percentages while they are changing.
The two scenes join without a fade to keep the preview loop continuous.

## Optional web exports

The repository MP4 contains the 360 story frames. To remove the final
comparison's extra cover frame and make a smaller looping preview, run these
commands with FFmpeg and its x264 and animated WebP encoders.

~~~sh
ffmpeg -i compare.mp4 -map_metadata -1 -vf "trim=start_frame=1,setpts=PTS-STARTPTS" -an -pix_fmt yuv420p -c:v libx264 -threads 4 -crf 24 -tune animation -preset slow -color_primaries bt709 -color_trc bt709 -colorspace bt709 -movflags +faststart auto-camera.mp4
ffmpeg -i auto-camera.mp4 -vf "fps=8,scale=768:432:flags=lanczos" -an -c:v libwebp_anim -loop 0 -quality 58 -compression_level 4 auto-camera.webp
~~~

See the [recording guide](../../plugins/stagecut/skills/stagecut/references/recording-director.md)
for other focus sources and the [SpeedTree to Unreal workflow](../wind-study/README.md)
for working with real viewport takes.
