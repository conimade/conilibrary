# ConiLibrary real-device test suite (ADB over USB + UIAutomator)

This folder contains only real-device tests. Each test drives the installed
`com.vplib` app on a connected Android phone the way a person uses it:
launch the app, tap/swipe on screen, rotate/lock/background it, read the
UIAutomator accessibility hierarchy, take screenshots and inspect logcat.
There are no Rust/Cargo builds, Gradle unit tests or Windows host checks.

## Run

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File tests\run-tests.ps1
```

Optional parameters:

```powershell
# pick a specific USB device or save artifacts to a fixed folder
powershell.exe -NoProfile -ExecutionPolicy Bypass -File tests\run-tests.ps1 -DeviceId 7e04e251 -ArtifactDir C:\temp\conilibrary-run
```

Requirements on the host:

- `adb` from Android platform-tools (`ANDROID_HOME` or PATH).
- Python 3 with Pillow (used to analyse screenshots).
- Windows PowerShell 5.1 compatible; scripts are ASCII-only.

Requirements on the phone:

- USB debugging authorized, screen unlockable without a secure keyguard
  (the suite never tries to unlock a secure keyguard).
- `com.vplib` installed. The suite starts fresh with `am force-stop`, clears
  only logcat buffers, and never clears app data/uninstalls.

Artifacts for each run are written to
`%TEMP%\opencode\conilibrary\test-runs\<timestamp>\` (or `-ArtifactDir`):
`results.json`, `summary.txt`, screenshots, UIAutomator XML hierarchies and
logcat extracts. The process exits with code 1 when any test fails.

## Tests

| Task | Scenario on the real phone | Driver |
| --- | --- | --- |
| T01 | Launch the app, stay in foreground, expose the full-screen 3D `SurfaceView` | `am start`, UIAutomator hierarchy |
| T06 | 15 cycles of rotate + Home/relaunch + sleep/wake over USB; process stays alive, no crash/ANR/surface-lost logs | `settings`, `input keyevent`, `am start`, logcat |
| T07 | Cold launch renders the first frame with the wgpu backend and warm-wood palette | logcat + screenshot colour analysis (Pillow) |
| T10 | Tap the 3D library scene and see tap feedback change the rendered frame | UIAutomator bounds, `input tap`, screenshot diff, logcat |
| T19 | Service desk: tap the projected desk landmark, type a search query, wait for debounce/results; category index: open 21-category stats drawer and close it | UIAutomator nodes, `input text`, label assertions |
| T20 | Select a book in the scene and check the book detail sheet with the start-reading action | UIAutomator taps/labels |
| T24 | Open the reader, long-press text and check selection toolbar actions | UIAutomator long-press/gesture + labels |
| T25 | Exit the reader and verify return to shelf with pinned shelf/ribbon refresh | UIAutomator labels |
| T32 | Open device-sync panel and pairing dialog from the UI | UIAutomator labels/taps |

All Chinese UI labels are matched as Unicode regex escapes inside the
per-case scripts under `tests\device\cases\` so the scripts stay ASCII-only.

### Adding or editing a real-device test

Each test task has its own script file; do not append new cases to the
runner or to other cases:

- `tests\device\Common.ps1` - shared helpers only (tap coordinates, chrome assertions, etc.)
- `tests\device\cases\<TaskId>_<case_name>.ps1` - one task per file, auto-loaded in filename order
- `tests\device\Run-RealDeviceTests.ps1` - loader that dot-sources `Common.ps1` and every `cases\*.ps1`

To add a task, create a new `tests\device\cases\<TaskId>_<case_name>.ps1` containing a
single `Invoke-TestCase -TaskId ... -Name ... -Body { ... }` block, then run it with
`-Task '^<TaskId> '`.

When a scenario cannot start because the running `MainActivity` does not
mount the expected Compose UI, the test fails with the missing labels and the
UIAutomator hierarchy artifact saved under the run folder. Scenarios that
genuinely need a second physical device or an in-app book fixture report
`SKIP` with the reason.
