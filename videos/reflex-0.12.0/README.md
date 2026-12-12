# Reflex 0.12.0

**[Watch the sessions-first release film](renders/Reflex-0.12.0-sessions.mp4)** · [First 12 seconds](proofs/Reflex-0.12.0-sessions-and-fields.mp4) · [Effects-only cut](renders/Reflex-0.12.0-sessions-SFX.mp4) · [Editable projects and notes](SESSIONS.md)

The film opens with browser sessions and the caption “Signed cookies protect your state.” Field-level rendering follows at 00:06. The export benchmark starts at 00:20.

![Browser session ownership in three frames](proofs/session-ownership.png)

## Earlier export-first edit · Nine seconds back

A 30-second release film for Reels, set in a tabletop studio. A stack of 129 pages turns into a chronograph. The hand winds back from 28 to 19 seconds. After the title, a lock snaps shut for browser sessions. Three mechanical counters show field-level rendering. An event stream and a browser width gauge complete the sequence.

![Frames from the release film](renders/Reflex-0.12.0-preview.jpg)

| File | Use |
| --- | --- |
| [Music cut](renders/Reflex-0.12.0.mp4) | Personal preview with the edited instrumental and 82 synchronized effects |
| [Effects cut](renders/Reflex-0.12.0-SFX.mp4) | Same picture, with the foley lifted and no music, for adding a track inside Instagram |
| [Cover](renders/Reflex-0.12.0-cover.png) | Full-size 1080 × 1920 still |
| [Lahza timeline](Reflex-0.12.0.lahza) | Nine scenes, live typography, beat markers and individual audio cues |
| [Lahza effects timeline](Reflex-0.12.0-SFX.lahza) | The version without a music track |
| [Cover layout](Reflex-0.12.0-cover.lahza) | Editable title and a supersampled 3D still |
| [Blender scenes](Blender) | Eight animation files and a camera set for the cover, with packed fonts and textures |

The two films are 1080 × 1920, 30 fps, Rec. 709 H.264 with 48 kHz stereo AAC. Every shot has an independent keyframe. There is no narration. The [storyboard](STORYBOARD.md) describes the choreography. The [cue sheet](build/cue-sheet.tsv) maps each sound to its source recording, action time and frame.

## Music and sound

The music cut uses a personal edit of the [public recording preview](https://music.apple.com/us/album/timeless-instrumental/1812513238?i=1812513441) of [Timeless (Instrumental)](https://www.instagram.com/reels/audio/3669454193355086/) by The Weeknd and Playboi Carti. I selected the track from a [Reels trend chart](https://instagram-trending.snaplytics.io/). The arrangement is specific to this film. It uses fifteen bars at 120 bpm with the main beat arriving at 00:06, when the metal R comes together.

For Instagram, the SFX cut leaves room for the in-app recording. Match a strong downbeat to 00:06 and keep the original video sound audible for the lock at 00:10, the counter clicks at 00:13.5 and 00:16, and the three landing notes at 00:19, 00:20 and 00:21. A continuous music excerpt will sound different from the preview edit.

The 82 foley cues come from 29 recordings under `~/Downloads/Sound Effects`. Each cue is trimmed, tuned, positioned in stereo and mixed individually. The project archive contains the prepared sounds. It needs no access to the original library for playback or export.

## Release context

In the [Reflex 0.12.0 release notes](https://github.com/reflex-dev/reflex/releases/tag/v0.12.0), the 28 s to 19 s export result is for **one 129-page site**. Performance varies by app. See the [compilation change](https://github.com/reflex-dev/reflex/pull/8030).

The first demo shows the switch to [HttpOnly cookies for browser sessions](https://github.com/reflex-dev/reflex/pull/7363). The next shows [field-level rendering](https://github.com/reflex-dev/reflex/pull/7583). When a state field changes, Reflex re-renders the components that read that field. In this example, likes advance from 29 to 30, then saves advance from 07 to 08. Views stay at 86 throughout.

The three numbered values illustrate the [event result stream](https://github.com/reflex-dev/reflex/pull/7761) of a synchronous generator. The [JavaScript example](https://github.com/reflex-dev/reflex/pull/7955) runs in a background handler outside the state lock. See the release notes for migration and breaking changes before upgrading an existing app.

The Reflex wordmark is from the [tagged project artwork](https://github.com/reflex-dev/reflex/blob/v0.12.0/docs/images/reflex_light.svg). The project includes OFL notices for Geist and JetBrains Mono.

## Render the existing edit

The timeline uses Lahza Motion from commit `4c824bc`. `src/render` prefers the repository's release build of `lahza-motion` when available. Its fallback and the other scripts use the original `ignore/master` worktree. Set `LAHZA` to select a compatible binary by absolute path. Run from the directory containing this document.

```sh
src/film check Reflex-0.12.0.lahza --cpu
src/film review Reflex-0.12.0.lahza --cpu -o proofs/review
src/render Reflex-0.12.0.lahza --cpu -o renders/my-edit.mp4
```

`src/render` scopes the delivery settings to a single Lahza command. It sets the Rec. 709 conversion, keyframes, high-quality H.264 and 256 kbps AAC in the FFmpeg process Lahza starts. It does not change the system FFmpeg installation. A plain `lahza motion render` also works with Lahza's standard export settings.

## Rebuild from the source files

The 3D scenes were built in Blender 5.2.3 with Cycles and OptiX. Each file in `Blender/` opens at a selected pose with local timeline markers. Blender counts frames from 1, Lahza counts from 0. Rerendered PNGs from a packed scene go to `Blender/renders/<scene>/`. To use a new take, replace the corresponding sequence in a copy of the Lahza project's `assets/plates/` folder.

The following describes the scripted build on the original workstation. Work in a fresh directory to preserve manual edits. The initial build requires Python 3.12, uv, curl, FFmpeg, Blender and the original sound library. Set `SFX_LIBRARY` if it lives elsewhere. The resources helper checks the original font, wordmark and music sample hashes. The sound and picture projects are self-contained after creation.

```sh
uv venv --python 3.12 .venv
uv pip install -r requirements.txt
.venv/bin/python src/resources.py
.venv/bin/python src/prep.py
.venv/bin/python src/sound.py
src/plates
src/finish
```

`src/plates` resumes missing frames. With unchanged sources, `src/plates --resume` also skips complete shots and the cover based on file names and sizes. `src/finish` assembles the two native edits, renders both movies and the cover, packs Blender files and checks the delivery. It protects an existing timeline from regeneration unless explicitly given `--rebuild`. The local proof files, music and generated media are excluded from Git.

## Portable copy

`.venv/bin/python src/archive.py` bundles the two movies, native timelines, cover, Blender scenes, source, cue sheet and verification report in `renders/Reflex-0.12.0-Studio.tar`. It verifies a fresh extraction against the video checksums and reopens every timeline. Extract the whole archive together. The two edits share their image sequences through hard links to save space.
