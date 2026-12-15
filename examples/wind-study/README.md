# Wind study with SpeedTree and Unreal Engine

To try the editing workflow without host software, use the
[animated wind example](../auto-camera/README.md). The example demonstrates
camera framing and magnification. Use recorded takes for engine measurements.

Use two verified takes of the same tree, each at least 6.6 seconds long.
Keep the camera, render settings, material textures, time scale and wind
direction fixed. Change the intended bend and oscillation controls on both
the bark and foliage materials. Inspect a separate take for direction changes.
Use the [recording guide](../../plugins/stagecut/skills/stagecut/references/recording-director.md)
for capture import, timed readouts and per-clip camera tracks.

## Reproduce the comparison

~~~sh
stagecut template templates/wind-comparison.json --input breeze=breeze.mp4 --input gale=gale.mp4 -o comparison.json
stagecut validate comparison.json --json
stagecut frame comparison.json --at-ms 2200 -o check.png
stagecut render comparison.json -o comparison.mp4 --json
stagecut audit comparison.mp4 --json
~~~

Asset paths are relative to the output JSON. The template expects centered,
clean viewport clips. For a recording of the full editor, add a source-pixel
`crop` to both sides. A matched pair of 1600 × 874 editor recordings in our
test used `{"x":394,"y":96,"width":400,"height":450}`. Each pane fits its
own source exactly once. Never apply that crop blindly to another layout.
Omit automatic trimming on measurements. Do not compare material previews
as if they were synchronized edits when they came from separate takes.

## Reproduce the host workflow

1. Save separate Modeler stages for the trunk, branches, foliage and Games wind.
   Check native generator links, branch weights and wind preview. Record source
   hashes. Label an automated build as stage views, without invented clicks.
2. Export with the Unreal ST9 preset. Keep the mesh, textures and receipt together.
   In Unreal, verify the imported mesh identity, LOD counts, UVs and material
   assignments. Check the foliage Subsurface slot if the leaves look purple.
3. Open the bark and foliage material instances under SpeedTreeShared. Reopen
   stale inspectors and check the values against the actual asset. See the
   [ST9 importer guide](https://docs.unity.com/en-us/speedtree-modeler/10/import-to-unreal)
   and the separate [legacy ST path](https://docs.unity.com/en-us/speedtree-modeler/10/import-to-unreal-legacy).
4. Record matched wind states, then the continuous direction reversal. For our
   sample the shared bend/oscillation pairs were 2.0/3.2 and 11.5/18.4.
   SharedSpeed stayed at 0.18. The two branch levels and leaf motion were also
   adjusted. The directional vector changed from positive Y to negative Y.
   These are example shader inputs for one asset, not physical wind units.
5. Compare the upper crown, tree base and sky on original, unzoomed footage.
   Use matching sampling intervals when capture rates differ. Region statistics
   estimate changed area. They cannot determine a physical branch angle.

~~~sh
stagecut audit breeze.mp4 --region crown=473,110,243,240 --region base=579,468,22,24 --region sky=420,117,65,105 --start-ms 600 --end-ms 6600 --json
~~~

The template contains no host assets, user paths, platform credentials or
recorded input. Keep local capture provenance separate from portable edits.
