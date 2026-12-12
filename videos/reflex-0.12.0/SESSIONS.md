# Reflex 0.12.0 · Browser sessions

A 30-second release film for Reels. The lock closes on the downbeat. The caption reads **Signed cookies protect your state.** Field-level rendering follows at 00:06.

[Music cut](renders/Reflex-0.12.0-sessions.mp4) · [Effects-only cut](renders/Reflex-0.12.0-sessions-SFX.mp4) · [Cover](renders/Reflex-0.12.0-sessions-cover.png) · [First 12 seconds](proofs/Reflex-0.12.0-sessions-and-fields.mp4)

![Nine frames in order](renders/Reflex-0.12.0-sessions-preview.jpg)

## Feature sequence

| Time | What happens |
| --- | --- |
| 00–06 | Signed cookies protect your state. Reflex checks that the [browser session](https://reflex.dev/docs/api-routes/sessions/) owns the tab’s client token. |
| 06–12 | The three counters read different fields. At 00:07.5, the heart key advances likes from 29 to 30. At 00:10, the bookmark key advances saves from 07 to 08. With [field-level rendering](https://github.com/reflex-dev/reflex/pull/7583), changing one field only updates the components that read it. Views stay at 86. |
| 12–16 | A Python generator yields twice and returns a final value. The three [streamed results](https://github.com/reflex-dev/reflex/pull/7761) land one second apart. |
| 16–20 | A gauge follows a browser from 390 to 768 to 1080 pixels. A [background event](https://github.com/reflex-dev/reflex/pull/7955) can await a JavaScript result outside the state lock. |
| 20–26 | Pages fan out into a time scale. The chronograph runs from 28 to 19 seconds. [Reflex measured this export](https://github.com/reflex-dev/reflex/pull/8030) on one 129-page site. Results vary by app. |
| 26–30 | The violet mark resolves into the release number and upgrade command. Read the [migration notes](https://github.com/reflex-dev/reflex/releases/tag/v0.12.0) before upgrading an existing app. |

## Reel caption

Reflex 0.12.0 is out. Signed cookies protect your state.

Watch the counters. Change likes and only likes move. That’s field-level rendering.

This release also brings streamed event results, JavaScript calls you can await in background events, and faster exports. One 129-page site went from 28 seconds to 19.

reflex.dev

## Sound and delivery

Both exports are 1080 × 1920 at 30 fps, H.264 Rec. 709, with 48 kHz stereo AAC. They have identical pictures and no narration. The [cue sheet](build/sessions/cue-sheet.tsv) identifies the original recording, clip start, transient time and frame for 87 sound effects drawn from 32 files in the supplied sound library.

The personal music cut uses a 15-bar edit of the [Apple Music preview](https://music.apple.com/us/album/timeless-instrumental/1812513238?i=1812513441) of *Timeless (Instrumental)* by The Weeknd and Playboi Carti. The [Instagram recording](https://www.instagram.com/reels/audio/3669454193355086/) can be added in Reels with the effects-only version. Align a strong downbeat with the latch at 00:02. Keep the original sound audible for the dial, counters and chimes. The full recording has a different arrangement from this edit.

## Edit and re-export

Extract the whole Studio archive together. The projects share hard-linked images. Replace individual files with new copies to change one cut independently. Both Lahza projects contain the fonts, wordmark, prepared audio and rendered image sequences. The [cover project](Reflex-0.12.0-sessions-cover.lahza) contains its own supersampled plate. The [Blender files](Blender-sessions) have packed resources and timeline markers, with a separate still camera in `seal.blend`.

Run the following from this folder. `src/render` prefers the repository's release build of `lahza-motion` when available. Its fallback and the other scripts use the original build at commit `4c824bc`. Set `LAHZA` to an absolute executable path to select one build for every step. The renderer also uses FFmpeg. Blender and the original audio library are only needed to regenerate source media.

```sh
src/film check Reflex-0.12.0-sessions.lahza --cpu
src/film review Reflex-0.12.0-sessions.lahza --cpu -o proofs/sessions
src/render Reflex-0.12.0-sessions.lahza --cpu --profile -o renders/my-edit.mp4
src/render Reflex-0.12.0-sessions-SFX.lahza --cpu -o renders/my-edit-SFX.mp4
```

When only the mix differs, the current Lahza build can copy the first export's H.264 pictures and mix the effects from their timeline. This ignores all visual edits in the SFX project. Use the full export above if its pictures have changed.

```sh
src/render Reflex-0.12.0-sessions-SFX.lahza --video-from renders/my-edit.mp4 -o renders/my-remix.mp4
```

The [verification report](build/sessions/delivery.json) includes stream hashes, frame counts, loudness and audio synchronization. The opening wordmark comes from [Reflex’s tagged artwork](https://github.com/reflex-dev/reflex/blob/v0.12.0/docs/images/reflex_light.svg). The font folders include the Geist and JetBrains Mono OFL notices.

### Rebuild from scratch

Start with a fresh copy of `src`, `requirements.txt` and `SESSIONS.md`. Use Python 3.12, uv, Blender 5.2.3 with Cycles and OptiX, FFmpeg, curl, Lahza and the source recordings at `~/Downloads/Sound Effects`. Set `SFX_LIBRARY` if that folder lives elsewhere. The download script checks the hashes of the original music preview, wordmark and font files.

```sh
uv venv --python 3.12 .venv
uv pip install -r requirements.txt
.venv/bin/python src/resources.py
.venv/bin/python src/prep.py
(
  export REFLEX_EDIT=sessions
  .venv/bin/python src/sound.py
  src/plates
  src/finish
  .venv/bin/python src/archive.py
)
```

For an interrupted build with unchanged sources, `REFLEX_EDIT=sessions src/plates --resume` skips Blender startup for complete shots and the cover. It trusts existing files by name and size. Use `src/shot` to regenerate a changed shot.

The build refuses to replace an existing timeline unless `src/finish --rebuild` is explicitly requested. The two regenerated projects have the same visuals, so the second export can reuse the first picture. To keep manual changes, export the edited project directly with `src/render`.
