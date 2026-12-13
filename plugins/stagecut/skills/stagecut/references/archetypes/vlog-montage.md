# Travel & Lifestyle Vlog Montage Archetype (15–60 s)

Use when the user provides a folder of travel clips, photos, and/or background music and wants a rhythmic, color-graded vlog montage.

## Automated Beat-Synced Assembly
1. If background music (`--bgm`) is supplied, inspect its tempo first or pass it straight to `vlog-assemble`:
   ```bash
   stagecut detect-beats bgm.mp3 --json
   stagecut vlog-assemble --input-dir ./clips --bgm bgm.mp3 --preset youtube --look cinematic_teal_orange --title "Weekend Trip" --location "Tokyo" -o vlog.json --json
   ```
2. `vlog-assemble` automatically:
   - Snaps each clip/photo shot duration to musical beat multiples (2–4 beats per cut);
   - Selects `cover` for same-orientation footage and `blur_fill` for mixed-orientation footage (zero ugly black bars);
   - Applies `ken_burns` (`zoom_in`, `pan_right`, `zoom_out`, `pan_left`) to still photos;
   - Alternates rhythmic `crossfade`, `whip_pan`, and `zoom_through` transitions;
   - Adds a `VlogStamp` location/date badge and BGM ducking (`duck_db: -14`).

## Color Looks & Polish
Choose `edit.color.preset` to match mood:
- `cinematic_teal_orange`: travel & urban evening look
- `warm_sunset`: golden hour, beaches, cafes
- `fuji_film`: soft nostalgic film tones with subtle `grain: 0.10`
- `vivid_pop`: bright sunny scenery and food
- `moody_dark` / `bw_film`: atmospheric street/night clips

Add `TimedCard` (`VlogStamp`, `LowerThird`) and `edit.captions` for story beats, then run `stagecut lint` and `stagecut review-sheet`.
