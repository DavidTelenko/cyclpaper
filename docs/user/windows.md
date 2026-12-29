# Windows Guide

This guide covers installing **cyclpaper** on **Windows 10 & Windows 11**, running animated color-cycling wallpapers with `cyclpaper-windows`, and configuring automatic startup at logon.

`cyclpaper-windows` embeds per-monitor animated wallpaper surfaces behind the Windows desktop icons (`Progman`/`WorkerW` on Windows 10 & Windows 11 ≤ 23H2, and layered `Progman` child Z-order on Windows 11 24H2+), supports multi-monitor DPI scaling and hotplug, pauses when occluded by fullscreen apps (`--pause-on-fullscreen`), and restores your static desktop wallpaper cleanly on shutdown.

---

## 1. Installation

Building from source requires Rust **1.90+** (Edition 2024). By default, `cargo install` places binaries in `%USERPROFILE%\.cargo\bin` (automatically added to your `PATH` by `rustup`).

```powershell
git clone https://github.com/davidtelenko/cyclpaper.git
cd cyclpaper

# Install the controller CLI and Windows desktop wallpaper host
cargo install --path crates/cyclpaper
cargo install --path crates/cyclpaper-windows

# Optional: install the offline authoring & preview CLI
cargo install --path crates/cycl
```

Installing both `cyclpaper` and `cyclpaper-windows` with `cargo install` places `cyclpaper.exe` and `cyclpaper-windows.exe` in the same directory so `cyclpaper daemon` discovers the host automatically.

---

## 2. Configuration (`config.json`)

Create `%APPDATA%\cyclpaper\config.json` so manual starts and logon tasks do not hardcode pack paths or flags:

```json
{
  "pack": "C:/Users/you/wallpapers/jungle_waterfall_clear",
  "variant": "day",
  "fps_cap": 60,
  "pause_on_fullscreen": true
}
```

- Use forward slashes (`C:/Users/...`) or escaped backslashes (`C:\\Users\\...`) in JSON paths.
- All fields are optional (`socket`, `pack`, `scene`, `variant`, `fps_cap`, `pause_on_fullscreen`); CLI flags always override `config.json`.
- Default paths on Windows:
  - **Config file:** `%APPDATA%\cyclpaper\config.json` (overridable via `--config` or `XDG_CONFIG_HOME`)
  - **IPC socket:** `%LOCALAPPDATA%\cyclpaper\cyclpaper.sock` (overridable via `--socket` or `XDG_RUNTIME_DIR`)

See [CLI Reference](../../CLI.md#configuration-file--environment-variables) for all keys and environment variables.

---

## 3. Manual Start & Runtime Control

```powershell
# Start cyclpaper-windows.exe detached in the background (no console window; reads config.json)
cyclpaper daemon

# Or pass a pack directly without config.json
cyclpaper daemon --pack "C:\Users\you\wallpapers\jungle_waterfall_clear" --pause-on-fullscreen

# Or run attached to the terminal for live diagnostics
cyclpaper daemon --foreground --verbose
```

When invoked without `--foreground`, `cyclpaper daemon` spawns `cyclpaper-windows.exe` detached (`CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW`), waits until the IPC socket is ready, and exits.

Control playback at runtime over the IPC socket:

```powershell
# Check PID, active pack, variant, override state, and next scheduled boundary
cyclpaper status

# Crossfade to a specific variant
cyclpaper apply --variant dusk --transition 4s

# Hold a variant for 30 minutes, then return to clock schedule
cyclpaper apply --variant night --for 30m

# Hold a variant indefinitely until the next apply or reload
cyclpaper apply --variant dawn --sticky

# Adjust playback speed, blend mode, or pause/resume
cyclpaper set --speed 0.75 --blend blend
cyclpaper set --pause
cyclpaper set --resume

# Sync to current wall-clock time (one-shot or continuous)
cyclpaper clock
cyclpaper clock --watch 60000

# Reload manifests/PNGs from disk without resetting cycle phase
cyclpaper reload --hot

# Stop the worker and restore your static desktop wallpaper
cyclpaper stop
```

---

## 4. Autostart at Logon

Configure `%APPDATA%\cyclpaper\config.json` first so changing your active wallpaper later only requires editing `config.json` (or running `cyclpaper apply`) without touching your scheduled tasks or shortcuts.

### Option A: Windows Task Scheduler (Recommended)

Register a logon task in PowerShell so the worker starts automatically when you sign in (no Administrator privileges required):

```powershell
$cyclpaper = (Get-Command cyclpaper.exe).Source

$action = New-ScheduledTaskAction -Execute $cyclpaper -Argument "daemon"
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit (New-TimeSpan -Minutes 1)

Register-ScheduledTask `
    -TaskName "CyclePaperDaemon" `
    -Description "Start the Cycle Paper animated wallpaper worker at logon" `
    -Action $action `
    -Trigger $trigger `
    -Settings $settings `
    -Force
```

Test the task immediately without signing out:

```powershell
Start-ScheduledTask -TaskName "CyclePaperDaemon"
cyclpaper status
```

To remove the scheduled task later:

```powershell
Unregister-ScheduledTask -TaskName "CyclePaperDaemon" -Confirm:$false
```

#### Optional: Automatic Time-of-Day Sync

For packs with `schedule_hints.clock`, register a companion periodic task that invokes `cyclpaper clock` every 5 minutes (it exits immediately on each tick, so no extra background process is needed):

```powershell
$cyclpaper = (Get-Command cyclpaper.exe).Source

$action = New-ScheduledTaskAction -Execute $cyclpaper -Argument "clock"
$trigger = New-ScheduledTaskTrigger -Once -At (Get-Date) `
    -RepetitionInterval (New-TimeSpan -Minutes 5)
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit (New-TimeSpan -Minutes 1)

Register-ScheduledTask `
    -TaskName "CyclePaperClockSync" `
    -Description "Sync Cycle Paper wallpaper variant with local wall-clock time" `
    -Action $action `
    -Trigger $trigger `
    -Settings $settings `
    -Force
```

### Option B: Windows Startup Folder (`shell:startup`)

If you prefer a simple Startup shortcut instead of Task Scheduler, run this PowerShell snippet to create a minimized shortcut in your per-user Startup folder:

```powershell
$cyclpaper = (Get-Command cyclpaper.exe).Source
$startupDir = [Environment]::GetFolderPath("Startup")
$shortcutPath = Join-Path $startupDir "CyclePaper.lnk"

$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$shortcut.TargetPath = $cyclpaper
$shortcut.Arguments = "daemon"
$shortcut.WindowStyle = 7  # Minimized so no console window flashes
$shortcut.Description = "Start Cycle Paper wallpaper worker"
$shortcut.Save()
```

To disable autostart later, delete `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\CyclePaper.lnk`.

---

## 5. Troubleshooting

- **Worker exits immediately on startup:** Run `cyclpaper daemon --foreground --verbose` in PowerShell to inspect the exact error (commonly an unescaped backslash in `config.json`, a missing pack path, or `cyclpaper-windows.exe` not installed alongside `cyclpaper.exe`).
- **`IPC socket is already in use`:** Another wallpaper worker is already running. Check `cyclpaper status` or stop it first with `cyclpaper stop`.
- **Connection refused on `cyclpaper status`:** Verify the daemon is running and inspect the resolved socket path with `cyclpaper status --verbose` (default: `%LOCALAPPDATA%\cyclpaper\cyclpaper.sock`).
- **Windows desktop icons or Explorer restarted:** `cyclpaper-windows` listens for the `TaskbarCreated` message and display topology changes (`WM_DISPLAYCHANGE`) and re-attaches automatically. If needed, restart the worker with `cyclpaper stop` followed by `cyclpaper daemon`.
