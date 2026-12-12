# DCC Host Capture Recipes

## Framing guidelines by host

- **Maya / Blender / 3ds Max**: Maximize the primary shaded/rendered 3D viewport or keep a clean 70/30 split with Outliner / Properties. Apply a `edit.redactions` mask over any sensitive path visible in the captured frame.
- **Houdini**: Zoom `1.4x`–`1.7x` briefly on the SOP/LOP network pane when adding or wiring nodes, then zoom back to `1.0x` on the Solaris / Scene View.
- **Unreal Engine**: Use clean Game View (`G`) for final hero beats; avoid capturing personal Fab/Epic account indicators.
- **Photoshop / Nuke**: Show layer/node changes clearly with `highlights` around the updated panel and capture matched Before / After PNGs (`stagecut screenshot` + `stagecut annotate`) for pixel-level inspection.

## Presentation and capture

Use [Artwork 0.2.0-rc.1](https://github.com/dcc-mcp/artwork/tree/93d5f7b55ddb6877c1e3857d3e64252e6b17d667).
Resolve the paths below from that revision’s repository root, even when the
skill is installed separately. Verify the source bytes against the
[bundled SHA-256 list](artwork.lock.json).

Before designing or changing a DCC-MCP interface or visual, read `README.md`,
`studio/system.json`, `studio/ui/README.md`, `studio/ui/tokens.css` and
`studio/brand/README.md` in **dcc-mcp/artwork**. Reuse shared components and
semantic tokens across desktop, mobile, web and embedded DCC panels. Adapt the
layout to actual space, DPI and input method. Pin the source version and file
SHA-256 values downstream.

For an embedded panel, use the native controls and live theme first.
Resolve `studio/ui/hosts/profiles.json` by `hosts[].id`, `aliasIds` or a
verified `aliases` match. Use that host's `defaultTheme` and explicit
light or dark defaults only for missing values. Match native color, hover,
focus, selection, density and DPI. Respect `reserve` and `submitMode` in
their keyboard scope. Restore `focus` on exit. Require a documented profile
and native comparison before claiming support for another host.

Use **DCC Buddy** for product names in UI, docs, service labels and package
captions. Use `dcc-buddy`, `DCC_BUDDY` or `DccBuddy` for new product identifiers.
Preserve existing CLI, IPC, package, repository, schema and environment names.
Keep DCC-MCP for the protocol and organization. Pair the Studio companion mark
with original workflow art and a plain host name. Omit vendor marks by default.
Use Buddy Ink Display for covered short titles, system fonts for controls and
body text, and semantic theme colors with visible labels.

Record the actual bound host with StageCut. Inspect the raw sample for
unrelated windows and the presence or absence of the intended overlay.
For an explicitly dispatched MCP or CUA task, retain real session roles
and keep a hidden companion out of the claim. Mark any separately recorded
layer, imported OBS footage or choreography replay as such. Preserve raw
takes and the verified edit separately.

## Model and scene review

For every 3D model, accessory and assembled scene, follow
[`studio/production/ORBIT.md`](https://github.com/dcc-mcp/artwork/blob/93d5f7b55ddb6877c1e3857d3e64252e6b17d667/studio/production/ORBIT.md)
at the revision in the [bundled Artwork lock](artwork.lock.json).
Reopen the actual deliverable and render a full 360° baseline movie before
making changes.
Rotate a single asset at fixed orthographic scale or orbit the camera around
the intact, frozen scene. Keep occluders and add separate passes for hidden
parts. Check the encoded movie with FFprobe, then decode at least 12 views
with FFmpeg at 30° intervals from 0° to 330° without a duplicate end frame.
Inspect 90° and 270° at full resolution. Compare every angle with the
reference for silhouette, assembly, contact, intersections, occlusion and
lighting. Mark inferred views. If a previous version exists, compare it at
the same angles too. For a first version, keep the baseline for later reviews.

After any fix, export from the editable source, reopen the result, render
a new movie and repeat the decoded review at matching angles. Keep the
baseline and every revised movie with settings, per-angle notes, source and
export hashes, and a list of unverified receivers. Geometry changes invalidate
prior evidence. A hero frame or process recording cannot establish this review.
