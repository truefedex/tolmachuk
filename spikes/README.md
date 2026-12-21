# UI toolkit spike

Throwaway prototypes of the simple app's screens, used to choose its toolkit.
The results and the decision are in `docs/simple-app-plan.md`, section 6
("Toolkit spike"). Nothing here is part of the product.

- `common/`: the fake conversation feed (lines appear word by word, then get
  their translation), the model list, the text samples in 11 scripts, PNG
  saving.
- `slint/`: Slint 1.19 (`ui/app.slint` + `src/main.rs`).
- `egui/`: egui/eframe 0.38, with the same features as the main workspace
  plus `system_fonts`.

Each app has three pages (Conversation, Models, Text test) and a close prompt
shown while "translating". This folder is a Cargo workspace of its own, so the
main build never compiles it.

```sh
cd spikes
cargo build --release
target/release/tolmachuk-slint-spike
target/release/tolmachuk-egui-spike
```

## Measurement modes

These environment variables drive the apps without clicks. Files are written
to the current directory, or to the folder given.

| variable | what it does |
|---|---|
| `SPIKE_SHOT=<dir>` | saves PNGs of each page (the Text test page with and without the per-language fixes), then quits |
| `SPIKE_BENCH=1` | adds 5,000 lines, then switches the language, and writes `spike-bench-<toolkit>.txt` |
| `SPIKE_LIVE=1` | starts "translating" at once |
| `SPIKE_BULK=<n>` | starts with n more lines |
| `SPIKE_EGUI_ALL=1` | egui only: lay out every row every frame instead of only the visible ones |
| `SPIKE_EGUI_CJK=1` | egui only: load Chinese, Japanese and Korean fonts so the Text test can pick one by language. The prototype reads these Windows font files whole, about 47 MB |

CPU and memory were read from outside with PowerShell. Each app was started
with `SPIKE_LIVE=1` and `SPIKE_BULK=5000`. After 6 s, the change in
`TotalProcessorTime` was measured over the next 20 s, together with
`PrivateMemorySize64` and `WorkingSet64`.

The two apps measure timings differently. Slint's come from its rendering
notifier, after the frame is drawn. egui's are taken at the start of the
next frame, plus `frame.info().cpu_usage`.
