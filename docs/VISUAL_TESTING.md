# Visual regression testing

Framelet uses headless Slint rendering through slint-snapshot, without a physical display server.

## Coverage

- Fixed 880 × 660 logical-pixel screenshots of eight main-window states: `default` (before settings and devices are loaded), the modes `screen`, `microphone`, `webcam`, and `screen-webcam`, `recording`, `interrupted` (recordings to restore), and `messages` (every message at once). One run checks all states and reports every difference.
- Deterministic software rendering.
- Checked-in PNG reference image and pixel comparison.
- Expected, actual, and diff artifacts when comparison fails.

## Checked-in reference image

The PNGs were rendered from the compiled Slint UI and reviewed. They are stored in `apps/desktop/tests/snapshots/main-window/`.

CI runs the visual test explicitly with `FRAMELET_RUN_VISUAL_TESTS=1` and
`SLINT_SNAPSHOT_MODE=verify`. It never creates or accepts a new baseline automatically.

## Normal verification

```bash
FRAMELET_RUN_VISUAL_TESTS=1 cargo test -p framelet-desktop --test visual_regression
```

Inspect artifacts under target/slint-snapshots/. For intentional UI changes, regenerate explicitly
with SLINT_SNAPSHOT_MODE=accept, review the PNG, and commit the reference.

Keep dimensions, scale factor, renderer, fonts, and embedded resources fixed. Create a new window for
each state: changing a shown window starts colour transitions and makes the picture depend on time.

For intentional UI changes, render a candidate, inspect it, then explicitly accept it with
`SLINT_SNAPSHOT_MODE=accept`. Never accept a changed reference without reviewing the PNG.


## Baseline update status for the storage/recovery UI

The storage/recovery UI changes intentionally alter the default window, so the checked-in default PNG must be regenerated with `SLINT_SNAPSHOT_MODE=accept` and reviewed before the visual regression gate can pass. CI uploads the generated expected, actual, and diff images as the `slint-visual-regression` artifact, including when verification fails. Inspect the actual image before updating the checked-in baseline. Do not switch CI to accept mode or weaken verification.

## Baseline update for the settings startup UI (C2 composition)

The SPEICHERORT box gained the output-origin explanation, a settings warning line (hidden when there is no problem), and a scan button that is disabled until the startup report arrives. `default.png` was regenerated with `SLINT_SNAPSHOT_MODE=accept` on Linux, with fontconfig resolving `sans-serif` to DejaVu Sans as on the CI runner, and reviewed (initial state: "Noch nicht ermittelt", disabled scan button). No separate snapshot for the warning state exists yet.

## Baseline update for microphone recording (C1)

The window was redesigned for microphone recording and grew to 760 × 680. All three references were accepted on 23 December 2026 with `sans-serif` resolving to DejaVu Sans, after the previous baseline from `main` had verified in the same environment, and reviewed. The CI step runs the whole test file instead of naming one test, because a renamed test would silently match nothing.

## Baseline update for the video modes (open)

The window was redesigned on 27 December 2026 for all four modes. The change was made on Windows, where the fonts differ from the CI runner, so **the checked-in references are out of date and the CI step fails until they are replaced**. To replace them, download the artifact `slint-visual-regression` of the CI run, review the actual images of all eight states, and commit them to `apps/desktop/tests/snapshots/main-window/`. The states were reviewed on Windows.

## Rendering environment for baselines

The renderer uses the system `sans-serif` font through fontconfig. CI (`ubuntu-24.04`) resolves it to DejaVu Sans. A machine that resolves it to another font (for example Inter) renders a different baseline, and CI then fails with several percent of differing pixels. Before accepting a baseline, check `fc-match sans-serif`; if it is not DejaVu Sans, point `FONTCONFIG_FILE` at a configuration that prepends `DejaVu Sans`, and confirm that the unchanged `main` baseline still verifies in that environment.
