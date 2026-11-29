# Renderer frame times

Measured on 29 November 2026 on Intel Arc integrated graphics (Meteor Lake), Vulkan, Mesa 23.2.1, using a release build and a 960 × 540 sRGB offscreen target. Frame time starts before world and drawing preparation and ends after GPU submission completes. The test excludes initial loading, presentation, readback and the mini-map. Each view uses the same deterministic yaw motion in every build.

Each row includes the preceding changes. Entries are **median / p95 milliseconds per frame**. For each view, each of five runs discarded 12 warm-up frames and measured 40 frames. The table reports the median of the five run medians and the median of the five run p95s. The five saved binaries ran sequentially in different orders on the same GPU.

| Cumulative build | Exterior | Inside hall | Noon | Distant Suns |
| --- | ---: | ---: | ---: | ---: |
| Original single-pass shells and analytic Suns | 1.01 / 5.55 | 2.05 / 6.71 | 1.27 / 5.55 | 1.07 / 5.39 |
| Split exterior mesh and interior shader | 1.00 / 5.25 | 1.82 / 6.52 | 1.27 / 5.60 | 1.09 / 5.37 |
| Enable interiors and fog only within range | 0.85 / 4.76 | 1.73 / 6.48 | 1.09 / 5.82 | 0.91 / 4.85 |
| Fade distant Sun surface lighting | 0.85 / 4.75 | 1.66 / 5.92 | 1.05 / 5.40 | 0.88 / 4.85 |
| Switch distant solar atmosphere to sprites | 0.88 / 5.16 | 1.84 / 6.54 | 1.11 / 5.47 | 0.89 / 4.81 |

The complete renderer reduced the median in all four views in this run. The largest gains came before the atmosphere sprite step. Adding sprites to the lighting cutoff gave similar or higher medians, including a higher median inside the hall. Run-to-run variation limits conclusions about small differences. The p95 measurements include driver scheduling and the wait for GPU completion.

[Per-run measurements](frame-times.json) · [Measured scene and configuration](scene.toml)

To repeat the final build, run from the project root on the desired hardware adapter.

```sh
WGPU_BACKEND=vulkan cargo test --release --locked render_frame_times -- --ignored --nocapture --test-threads=1
```

The test prints the adapter and both percentiles for each view. Set `HYPERGAME_BENCH_CONFIG` to use another scene and its configured resolution and field of view. The first shell supplies the exterior view. The third supplies the inside-hall and doorway views.

## Distant openings and the two-sided close shader

The doorway cameras look into the central opening of the third shell. One sits 0.35 curvature radii outside the reference horoball and the other sits 0.6 radii beyond its interior cutoff. The hall camera sits 0.48 radii inside.

The following comparison used the same Intel Arc GPU and frame timer. To reproduce the scene, copy `benchmarks/scene.toml`, set `view.window_size` to `[1920, 1080]`, and set `start_distance = 1.0` and `transition_width = 2.0` in both horosphere fog blocks. Point `HYPERGAME_BENCH_CONFIG` at that copy. Each build ran eight times with the run order balanced across builds. Entries are medians of the eight run medians and p95s, in milliseconds.

| Cumulative build | Near doorway, median / p95 | Inside hall, median / p95 | Distant doorway, median / p95 |
| --- | ---: | ---: | ---: |
| Split draws, transparent distant openings | 13.64 / 20.78 | 14.14 / 19.01 | 1.20 / 5.90 |
| Fill distant openings with cached fog radiance | 12.18 / 18.27 | 14.14 / 20.52 | 1.19 / 5.14 |
| Draw both sides together nearby (final) | 12.11 / 16.31 | 14.00 / 18.67 | 1.16 / 5.28 |
| Trial returning at the first solid facet on separated branches | 12.21 / 15.98 | 13.85 / 20.41 | 1.21 / 5.37 |

The largest median improvement came at the doorway. Combining the passes changed the median there by 0.07 ms after the distant-fill change. The trial increased the inside-hall p95 from 18.67 to 20.41 ms, so the final shader retains the existing nearest-hit search. At 960 × 540 with the original constant-density fixture, six interleaved runs put the doorway medians between 1.87 and 1.90 ms for the first three builds.

The raw data includes all six camera views. Each pair contains one run's median and p95 in milliseconds. [Per-run opening measurements](horosphere-openings.json)
