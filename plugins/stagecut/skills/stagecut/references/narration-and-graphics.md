# Narration, Subtitles, and Graphics

## Record or synthesize dialogue

Use `stagecut render screenplay.json --narration narration.json -o demo.mp4 --json`.
The manifest's cue times are milliseconds on the edited story clock. Paths are
relative to the narration manifest. A single render can combine multiple speakers,
languages, and recordings. Subtitle-only cues can omit `audio`.

~~~json
{
  "version": 1,
  "source_audio_gain": 0.25,
  "cues": [
    {
      "start_ms": 400,
      "end_ms": 3600,
      "audio": { "kind": "recorded", "path": "host.wav", "offset_ms": 0 },
      "subtitles": { "en": "Let's open the material controls.", "zh-CN": "我们来打开材质面板。" }
    },
    {
      "start_ms": 3800,
      "end_ms": 7000,
      "audio": { "kind": "edge_tts", "voice": "zh-CN-XiaoxiaoNeural", "text": "现在可以调整材质。", "rate": 0 },
      "subtitles": { "en": "Now we can adjust the material.", "zh-CN": "现在可以调整材质。" }
    },
    {
      "start_ms": 7200,
      "end_ms": 9600,
      "audio": { "kind": "piper", "model": "voices/en_US-lessac-medium.onnx", "text": "Save the updated material." },
      "subtitles": { "en": "Save the updated material.", "zh-CN": "保存更新后的材质。" }
    }
  ]
}
~~~

- Use a mono or stereo recording per human speaker. Each cue can set a linear
  `gain` from 0 to 2. Set `source_audio_gain` to lower the existing
  `edit.audio` soundtrack during the whole edit. Set cue lengths to fit the speech.
- For Edge TTS, install `edge-tts` separately and run `edge-tts --list-voices`
  to select a voice for each language. Text from `edge_tts` cues goes to Microsoft's
  online speech service. [Edge TTS CLI](https://github.com/rany2/edge-tts)
- For offline synthesis, put the Piper CLI on PATH and provide the local ONNX
  voice model and its matching config file. A multi-speaker model can use
  `speaker` with a numeric ID. [Piper CLI](https://github.com/OHF-Voice/piper1-gpl/blob/main/docs/CLI.md)
- Supply translations in `subtitles` using language tags. StageCut writes UTF-8
  files such as `demo.mp4.en.srt` and `demo.mp4.zh-cn.srt`, with timing shifted past the
  initial cover frame. Upload the SRT with the video on platforms that accept
  subtitle files. For a chat video that carries captions in its pixels, render
  the selected language in a transparent graphic with a font that supports it.

## Add fitting background music (BGM)

To add ambient or lo-fi background music to a silent screen recording without
requiring microphone input, place a `"recorded"` cue spanning `[0, story_duration_ms]`
with gentle linear gain (`0.30`–`0.45`) and smooth fade-in / fade-out inside the WAV file:

~~~json
{
  "version": 1,
  "source_audio_gain": 0.0,
  "cues": [
    {
      "start_ms": 0,
      "end_ms": 18000,
      "gain": 0.4,
      "audio": { "kind": "recorded", "path": "bgm.wav", "offset_ms": 0 }
    }
  ]
}
~~~

Render with `stagecut render screenplay.json --narration narration.json -o demo-bgm.mp4 --json`,
then verify `"audio_streams": 1` via `stagecut inspect demo-bgm.mp4 --json`.

## Add artwork and motion

Use existing approved assets or create original shapes and graphics locally.
When the user authorizes generation and an image-generation tool is available,
use ImageGen for the part that benefits from generated artwork. Save or export a
local asset and review it at final video size. Use a transparent PNG for a
cutout, logo, or graphic placed over footage.

For motion graphics, use a Remotion composition with the intended frame rate.
Use `<Sequence>` for local timing, drive animation from `useCurrentFrame()`,
and use `interpolate()` or `spring()` for motion. Keep the background
transparent and export a dedicated PNG sequence directory.

~~~bash
npx remotion render src/index.ts LowerThird assets/lower-third --sequence --image-format=png --overwrite=false
~~~

Add the following entries to the screenplay's `edit.graphics` array. These
paths are relative to the screenplay. Rectangles use output canvas pixels.
Items later in the array paint over earlier items, under StageCut's
annotations and final privacy masks.

~~~json
[
  {
    "start_ms": 0,
    "end_ms": 2000,
    "rect": { "x": 40, "y": 40, "width": 160, "height": 90 },
    "source": { "kind": "image", "path": "assets/title.png" }
  },
  {
    "start_ms": 2000,
    "end_ms": 5000,
    "rect": { "x": 40, "y": 540, "width": 680, "height": 140 },
    "source": { "kind": "sequence", "directory": "assets/lower-third", "fps": 30 }
  }
]
~~~

A sequence starts at the lowest numbered PNG and needs consecutive frame
numbers and enough frames to fill its cue. Here, the three-second cue needs
90 PNGs. Review `stagecut frame` at the start, during the transition, and after
the animation before exporting. [Remotion sequence](https://www.remotion.dev/docs/sequence)
[Remotion PNG export](https://www.remotion.dev/docs/cli/render#--sequence)
