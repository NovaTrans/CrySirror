# Unity Mono title memory and interpreter measurements, 2026-12-06

Two installed Windows Mono players ran through the release desktop `play` entry point on
an Apple M4 Max, macOS 27.2, using Metal offscreen with audio disabled. KKS rendered at
1280×720 and AI Syoujyo at 1920×1080. The baseline is the local release with the preceding
frame-loop optimizations, SHA-256 `37113afb305ad72f3aeb531d8f49bbfa9a4019652b28260ac93a5961eefc8377`.
Both updated configurations used the same binary,
`629cc18bdb9350cde68382bbd77450e12fc549fec126017a18d01f7a7db76d08`.

## Matched 1800-frame title runs

The previous local release ran once per title. The updated release ran in order
off, on, on, off in fresh processes with separate empty save directories. Numbers
for each updated configuration are arithmetic means of two runs. Steady memory is
the median process footprint during the 70–85% elapsed interval, before the final
capture. Peak is the largest kernel-reported high-water mark observed by the
sampler during the entire run. VM step P95 and P99 use nearest rank over the
desktop trace's retained tail (1,363 events for KKS and 1,232 for AI). They exclude
the earlier loading ticks, GPU frame time and window presentation.

| Game | Player | Wall s | Steady MiB | Peak MiB | VM P95 ms | VM P99 ms | JIT code bytes |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| KKS | Previous release | 25.72 | 1732.0 | 2365.4 | 8.948 | 9.435 | 0 |
| KKS | Updated interpreter | 25.72 | 1667.8 | 2302.7 | 9.140 | 9.618 | 0 |
| KKS | Updated + leaf JIT | 25.60 | 1664.2 | 2301.0 | 9.056 | 9.556 | 65,536 |
| AI | Previous release | 35.41 | 3126.0 | 7491.8 | 10.722 | 11.245 | 0 |
| AI | Updated interpreter | 33.14 | 2418.1 | 6782.6 | 11.033 | 11.568 | 0 |
| AI | Updated + leaf JIT | 33.26 | 2405.4 | 6766.3 | 11.066 | 11.663 | 32,768 |

All five title PNGs per game were byte-identical. KKS executed 119,705–120,163
native leaf calls per run and AI executed 77,678–77,680. This prototype changes
KKS P95 by less than a tenth of a millisecond. AI is slightly slower on average;
its hot rendering and text paths remain. The memory changes reduced steady footprint
with the default interpreter by about 708 MiB for AI and 64 MiB for KKS. The old
release had a lower VM P95 for both games in this sample. The isolated comparison
supports a memory improvement, without establishing an overall frame-rate gain.

## Fresh process startup

Separate runs measured wall time through process exit and the Darwin lifetime peak
footprint using `/usr/bin/time -l`. Each started from empty QA state with the
filesystem cache left alone. One set stopped after the first tick, another at a
fixed frame with a visually confirmed title. The latter includes all intervening ticks,
final capture and shutdown, so earliest interactive title time remains unmeasured.
All three builds/settings produced identical PNGs at each game's matched checkpoint.
Each cell is a single observation; raw values are in `startup.csv`.

| Game | Mode | First tick s | First tick peak MiB | Title frame | Title checkpoint s | Title checkpoint peak MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| KKS | before | 1.1 | 809.9 | 600 | 15.18 | 2358.9 |
| KKS | off | 1.12 | 785.4 | 600 | 15.24 | 2293.2 |
| KKS | on | 1.11 | 785.7 | 600 | 15.25 | 2297.8 |
| AI | before | 5.47 | 1141.5 | 900 | 26.92 | 7530.1 |
| AI | off | 5.48 | 1150.5 | 900 | 23.69 | 6728.1 |
| AI | on | 5.48 | 1134.8 | 900 | 23.66 | 6707.1 |

## Allocation and residency

AI's static world builder retained decoded RGBA material textures in the runtime pixel
store after publishing the encoded model. At the title, live malloc stacks through
model texture decode accounted for 833,273,856 bytes. Two allocation stacks accounted
for 803,094,528 bytes of that total. Other mutually exclusive stack groups included
711,113,856 bytes for deserialized Unity fields, 475,683,296 bytes for registering
generated host assets and 86,696,624 bytes for UI pixel buffers.

The builder now checks its encoded image cache by source ID, material usage and pixel
revision before requesting a decode. During a cache miss it takes temporary ownership of
the serialized image's decoded pixels. Guest-created or modified textures still use the
live pixel store. The GLB regression checks decode counts and identical output for reuse,
then changes the revision and pixels and checks that the output changes. A second AI snapshot at the same particle-initialization
marker had zero attributed live bytes at the model-texture decode intersection.
The UI pixel group remained at 86,697,904 bytes and the serialized fields at
710,737,024. Apple's malloc_history reported one unidentified stack on this second
snapshot. These are identified stack totals at a point in time.

In independent KKS title allocation snapshots, live allocations for managed instance
field-map creation fell from 237,522,944 to 175,219,712 bytes. The CLR now collects
the unique fields directly into an exactly sized vector, avoiding both repeated
duplicate searches and leftover capacity. These allocations back managed objects.

Separate heap censuses reported 590,616,207 logical payload bytes for 433,938
live KKS objects and 322,867,032 bytes for 411,999 AI objects. KKS's largest group
was Unity TextCore glyphs. In the pre-change 23-second vmmap samples, malloc zones
had about 1.5 GiB resident for KKS and 3.0 GiB for AI. The file-mapping category was
295.4 MiB virtual in each, with just over 4 MiB resident. This category excludes
other mappings such as executable text. The separately reported read-only library
regions had 644.1 MiB resident for KKS and 647.0 MiB for AI, including shareable pages. CPU heap, malloc and texture reports describe
overlapping storage. Darwin physical footprint is the process total used below;
RSS, mappings, and wired or graphics memory on this unified-memory machine cannot
be added to it. The offscreen peak includes final render and image readback. Its
full allocation breakdown is still unknown.

## Execution and scope

KKS's managed sample attributed 4.04 s of self time to UI raycasting and counted
2,195,185 calls to the indexed-set getter. AI attributed 11.84 s to Graphics.Blit,
4.57 s to TextMeshPro mesh generation and 3.79 s to one weather noise-volume load.
The method profiler includes native work performed by a managed wrapper. Native
samples and allocation snapshots were collected separately from timing runs.

An opt-in Darwin arm64 prototype recognizes two complete CIL comparison/selection
shapes for single-precision floats or 32-bit integers. It shares generated code by
shape within a domain. The interpreter remains the default and handles other
methods, unsupported platforms, executable-memory failures and budget/scheduler
boundaries. The prototype keeps the ordinary call frame and return path. A test
using each installed UnityEngine assembly checks both operand orders, NaN payload,
signed zero and infinity, with and without JIT. Four separate fixture runs passed.
The release Unity library suite passed 107 tests (72 ignored). The three selected
CLR integration suites passed 28 tests.

KKS opened and closed Settings twice by pointer input. Frame 600 shows Title,
800 Settings, 1000 Title, 1200 Settings and 1600 Title. The active and loaded Unity
scene was Title throughout these interactions. The first visit grew the unique
CPU RGBA cache from 96,803,896 to 173,044,280 bytes. The second visit ended at
the same size and 12,673 world objects. In this separate census run, median physical
footprint within 350 ms of the first and second observed returns was 2,262.8 and
2,029.0 MiB. Peak was 2,619.2 MiB. The route captured intermediate frames, which
also affects its process footprint. A separate replay clicked Start. The census showed
Logo, Title, then OpeningScene, with Title unloaded. OpeningScene remained active
to frame 1800. Process footprint had a median of 2,069.2 MiB across frames
1300–1600 and peaked at 2,527.0 MiB during this run. The scene held 41 unique pixel
buffers (164,609,912 bytes) at its final census. AI loaded Title and map_title after Logo.
Opening Options hit the existing engine-batch limit on both players, with the
updated run last reporting its scene census at frame 1500 (2,461.2 MiB near that frame). There is no measured
repeated Unity level unload/reload or long-play leak result.

## Reproduction

```sh
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo build --release --locked -p crysirror-desktop --bin crysirror
game="$HOME/Downloads/game-illusion-AI-Syoujyo/AI-Syoujyo.exe"
# For KKS use "$HOME/Downloads/game-illusion-Koikatsu-Sunshine/KoikatsuSunshine.exe".
qa=$(mktemp -d)
CRYSIRROR_CLR_LEAF_JIT=0 ./target/release/crysirror play "$game" \
  --headless --no-audio --frames 1800 --data-dir "$qa/state" \
  --capture "$qa/title.png" >"$qa/run.json" 2>"$qa/run.log"
```

Repeat with a fresh QA directory and `CRYSIRROR_CLR_LEAF_JIT=1` for the native leaves.
In this checkout the local raw runs are under `target/unity-memory-20261206`.
`bench.py` and the Darwin sampler `foot.c` record fresh-process elapsed time and
100 ms physical footprint samples. `report.py` rebuilds `measurements.csv` from raw
process reports and profiler events. Each final run has its own PNG, JSON, log and
footprint CSV. For example, with `d=target/unity-memory-20261206`:

```sh
cc -O2 "$d/foot.c" -o "$d/foot"
CRYSIRROR_CLR_LEAF_JIT=0 python3 "$d/bench.py" repeat-ai-off ai ./target/release/crysirror
CRYSIRROR_CLR_LEAF_JIT=1 python3 "$d/bench.py" repeat-ai-on ai ./target/release/crysirror
python3 "$d/report.py"
```

The four `alloc-*` directories retain malloc stack snapshots. `diag-ai` and
`diag-kks` retain managed methods, heap census, vmmap and native samples.
`cycle-*` contains the separate UI navigation captures and scene censuses.
