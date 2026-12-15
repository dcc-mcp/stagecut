# StageCut templates

Start with [Launch Cut](launch-cut.json) for a small two-input edit. Use the [full generator](../examples/product-reel/README.md) to build the media, titles, sound and slot assignments for the 60-second and social editions.

| File | Canvas | Story | Inputs |
| --- | --- | --- | --- |
| launch-cut.json | 1920 × 1080 | 8 s | hero and detail |
| film-en.template.json | 3840 × 2160 | 60 s | generated English bindings |
| film-zh.template.json | 3840 × 2160 | 60 s | generated Chinese bindings |
| en-1920.template.json | 1080 × 1920 | 24 s | generated English vertical bindings |
| zh-1920.template.json | 1080 × 1920 | 24 s | generated Chinese vertical bindings |
| zh-1440.template.json | 1080 × 1440 | 24 s | generated Chinese 3:4 bindings |

## Author a template

The JSON envelope has exactly three keys. Set version to 1, choose a short name and put a normal version 1 screenplay under screenplay. Replace all filesystem fields (path, image, logo, font_path, lut_path and directory) with slot:NAME. Names allow ASCII letters, digits, hyphens and underscores. Repeat a slot to reuse its asset. The command reports required names in deterministic order. Placeholders cannot substitute arbitrary JSON, expressions or command lines.

~~~sh
stagecut template templates/launch-cut.json --json
stagecut template templates/launch-cut.json --input hero=hero.mp4 --input detail=detail.mp4 -o my-cut.json
stagecut validate my-cut.json --json
stagecut review-sheet my-cut.json -o my-cut.png
stagecut render my-cut.json -o my-cut.mp4
~~~

## HTTPS distribution

Publish the slot-only file at a stable HTTPS URL under your control. Distribute its SHA-256 through a trusted channel. Digest the exact bytes being served, including line endings. URLs must return the JSON itself with no redirect. Files are limited to 2 MiB, with a 20-second request timeout. Use a direct URL without credentials. Fetch only from a trusted origin. Use a fresh output name.

~~~sh
stagecut template "$URL" --json
stagecut template "$URL" --sha256 "$EXPECTED_SHA256" --input hero=hero.mp4 --input detail=detail.mp4 -o remote-cut.json
stagecut validate remote-cut.json --json
~~~

Inspection does not publish, cache or execute the template. Materialization fetches again, verifies the digest, rejects missing or extra bindings and saves only JSON. Local bindings are interpreted relative to the new screenplay. Rendering opens the bound inputs, so review those paths and any visible text before proceeding. Keep local binding manifests out of public template distribution. Rebinding is a local operation that does not install or run code from the remote template.

## Library projects

The original library command remains available. It writes an editable OTIO project instead of a bound screenplay.

~~~sh
stagecut template instantiate tpl_product_launch_3beat --var hook_media=hook.mp4 --var hero_demo=hero.mp4 --var result_clip=result.mp4 -o edit.otiod
~~~
