# Reflex 0.12.0 export performance

The browser sessions cut has 900 frames at 1080 × 1920, 30 fps, with
870 Blender PNGs and 87 sound cues. These measurements start with the
plates on disk.

## Results

Generating both versions took **8.16 s of wall time**, down from 70.29 s.
This includes the full CPU music export and a second pass that copies
the picture and replaces the audio. The two totals sum the corresponding
medians below.

Each figure is the median of three CLI runs with release builds on a Ryzen 5
5600 and GeForce RTX 3060 (12 GB). Both builds used the same project,
warmed filesystem and driver caches, FFmpeg 8.0.1, Rec. 709 conversion
and NVENC P6 at CQ 15. The baseline used the renderer at `a8e60d4`.
The 36.13 s music and 36.75 s SFX timings are from an earlier sessions
revision. The table uses fresh exports of the current edit with both
builds on the same machine.

| Export | Before | After | Speedup | Wall time before → after |
| --- | ---: | ---: | ---: | ---: |
| Music, CPU | 34.64 s | 6.92 s | 5.00× | 35.14 → 7.20 s |
| SFX, CPU | 34.61 s | 6.94 s | 4.98× | 35.15 → 7.19 s |
| SFX, reuse music picture | 34.61 s | 0.89 s | 38.91× | 35.15 → 0.96 s |
| Caption, 2–6 s, CPU, no audio | 5.02 s | 1.29 s | 3.88× | 5.54 → 1.56 s |
| Music, GPU | 20.94 s | 7.03 s | 2.98× | 21.84 → 7.52 s |

The first two timing columns use the CLI's `seconds` field. Wall time
includes loading the project, device and encoder setup, and CLI exit.
The CPU music export went from 25.98 to 129.98 fps. The effects-only
shortcut reuses the music cut's picture and re-encodes the project's audio.

For the full CPU export, the median maximum resident set reported by
`/usr/bin/time -v` fell from 1,477 to 709 MiB. This measures the largest
process. In a separate run, sampling the process tree every 30 ms gave a
peak summed RSS of 2,075 → 1,231 MiB. Shared pages can count twice.
On the shorter caption export, the largest process was FFmpeg and its
median peak rose from 561 to 658 MiB. Reading ahead also increases
Lahza's own footprint on short clips. Halving the cache did not improve
short export time and made the 4K loop decode two additional images.

## Where the time went

The original CPU export prepared the same moving frame on submission
and again when reading it back. It reported 1,800 preparations for 900
frames. Using stage totals avoids that incorrect denominator. Preparing
display lists and footage fell from 21.75 to 0.88 seconds. CPU drawing fell from
10.89 to 5.46 seconds. The old export spent 3.6 ms waiting for space in the
encoder queue. Encoding overlapped drawing.

The CPU now draws each prepared frame once. Independent image files
decode ahead on a bounded worker pool, using the actual sampled times
for holds, cuts, loops and remapping. Raster workers reuse memory and
resolve single-sample tiles straight into the encoder's image. Unmodified
opaque pixels can pass through directly. GPU raster jobs avoid starting
the path tracer. The profiler counts 900 output frames and 870 decoded
images on this cut.

## Output checks

- All 900 raw CPU RGBA frame hashes matched the baseline. Full music and
  SFX MP4s matched byte for byte. Each GPU export matched its GPU baseline.
- The stream-copy cut had the same H.264 and AAC hashes as a fresh SFX
  export. The project's verifier found zero blank frames, zero audio
  offset in samples and zero drift across 40 timeline sync points.
- The published 52.74 MB music master joins three encoded sections after
  a text revision. A fresh continuous export is 53.19 MB with either
  build. The revised four-second segment matched the archived segment,
  and reusing the published picture reproduced the published SFX streams.
- A separate test overlaid two 4K sources with alpha, loops and frame
  skips. All 30 output frames matched before encoding.

## Repeat the comparison

With the browser sessions project extracted under `videos/reflex-0.12.0`,
start at the repository root. Use a fresh directory for each run. To
compare a second executable, set `LAHZA` to its absolute path.

```bash
cargo build --release --locked -p lahza-motion-mcp --bin lahza-motion
export LAHZA="$PWD/target/release/lahza-motion"
cd videos/reflex-0.12.0
out=$(mktemp -d)
name=Reflex-0.12.0-sessions
src/render "$name.lahza" --cpu --profile -o "$out/music.mp4" > "$out/music.json"
src/render "$name-SFX.lahza" --cpu --profile -o "$out/sfx.mp4" > "$out/sfx.json"
src/render "$name-SFX.lahza" --video-from "$out/music.mp4" --profile -o "$out/mix.mp4" > "$out/mix.json"
src/render "$name.lahza" --cpu --from 2 --to 6 --no-audio --profile -o "$out/text.mp4" > "$out/text.json"
src/render "$name.lahza" --gpu --profile -o "$out/gpu.mp4" > "$out/gpu.json"
for cut in sfx mix; do
  ffmpeg -v error -i "$out/$cut.mp4" -map 0 -c copy -f streamhash -hash sha256 - > "$out/$cut.hash"
done
cmp "$out/sfx.hash" "$out/mix.hash"
```

Use `--video-from` only when every picture is meant to stay the same.
It checks stream dimensions and timing but ignores visual edits. A
container rewrite may change MP4 headers while preserving both streams.

## Blender

The original 33m 49s for the seven Cycles shots is separate from these
export timings. The Reflex build already used persistent scene data and
GPU denoising. Its sample counts and noise threshold are unchanged.
Keeping that original render time and the 35 s cover, the two new export
times put total production rendering at about 34m 32s. This estimate
excludes discarded revisions.

On nine frames from the browser sessions, field counter and page shots,
disabling PNG compression took 27.59 s versus 28.04 s with the production
settings. Those nine files grew from 18.02 MB to 56.10 MB. Raising the CPU
thread count from seven to twelve took 27.96 s. Neither change was kept.

For an interrupted run with the same inputs, use
`REFLEX_EDIT=sessions src/plates --resume` in the project directory.
On a complete scratch copy this took 0.04 s, compared with 27.81 s to
reopen the scenes and render the cover again. With one frame removed it
took 3.50 s and left the other PNGs untouched. This shortcut trusts file
names and sizes. Regenerate changed shots explicitly.

The general Lahza `blender_run` tool now enables these Cycles defaults
too. In a separate four-frame transparent cube test at 12 samples, summing
the frame timers gave 32.92 s before and 2.69 s after. Alpha matched
exactly and GPU denoising changed RGB values by at most 2 out of 255.
This fixture measures the tool defaults. It does not predict a similar
change for the Reflex scenes.
