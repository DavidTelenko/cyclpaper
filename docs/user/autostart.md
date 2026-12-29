# Starting the Wallpaper Worker (Linux & Windows)

This guide explains how to start the **cyclpaper** wallpaper worker manually and configure it to launch automatically when you log in on **Linux** (Wayland & KDE Plasma 6) and **Windows 10/11**.

> **Tip:** Configure a `config.json` file first so your startup entries do not hardcode pack paths or flags. Updating your active pack later only requires editing `config.json` (or running `cyclpaper apply`) without touching your system services or scheduled tasks.

---

## 1. Shared Configuration (`config.json`)

Create your user configuration file in the platform default location:

| Platform    | Default Path                                                                             |
| ----------- | ---------------------------------------------------------------------------------------- |
| **Linux**   | `$XDG_CONFIG_HOME/cyclpaper/config.json` (defaults to `~/.config/cyclpaper/config.json`) |
| **Windows** | `%APPDATA%\cyclpaper\config.json`                                                        |

Example `config.json`:

```json
{
  "pack": "/path/to/packs/jungle_waterfall_clear",
  "fps_cap": 60,
  "pause_on_fullscreen": true
}
```

On Windows, use escaped backslashes or forward slashes in JSON paths (for example, `"C:/Users/you/wallpapers/jungle_waterfall_clear"`).

See [CLI Reference](../../CLI.md#configuration-file--environment-variables) for all supported keys (`pack`, `scene`, `variant`, `socket`, `fps_cap`, `pause_on_fullscreen`).

---

## 2. Linux Startup

Ensure `cyclpaper` and `cyclpaper-wayland` (or `cyclpaper-kde`) are installed in the same directory on your `$PATH` (for example `~/.cargo/bin`, `~/.local/bin`, or `/usr/local/bin`):

```sh
cargo install --locked --path crates/cyclpaper
cargo install --locked --path crates/cyclpaper-wayland
```

### Wayland (`wlr-layer-shell`: Sway, Hyprland, Niri, River, Wayfire)

#### Manual Start

```sh
# Start detached in the background (reads config.json automatically)
cyclpaper daemon

# Or start attached to the terminal with diagnostics
cyclpaper daemon --foreground --verbose
```

#### Option A: `systemd --user` Service (Recommended)

An example service unit is included at [examples/systemd/cyclpaper.service](../../examples/systemd/cyclpaper.service). Install and enable it for your user session:

```sh
mkdir -p ~/.config/systemd/user
cat > ~/.config/systemd/user/cyclpaper.service <<'EOF'
[Unit]
Description=Cycle Paper Wallpaper Daemon
PartOf=graphical-session.target
After=graphical-session.target

[Service]
Type=simple
ExecStart=%h/.cargo/bin/cyclpaper daemon --foreground
ExecReload=%h/.cargo/bin/cyclpaper reload --hot
Restart=on-failure
RestartSec=2

[Install]
WantedBy=graphical-session.target
EOF

systemctl --user daemon-reload
systemctl --user enable --now cyclpaper.service
```

> Adjust `ExecStart` / `ExecReload` if you installed `cyclpaper` in `/usr/local/bin` or `~/.local/bin`.

To keep time-of-day packs synced automatically (including after suspend/resume or timezone changes), add a companion clock watcher service:

```sh
cat > ~/.config/systemd/user/cyclpaper-clock.service <<'EOF'
[Unit]
Description=Cycle Paper Wall-Clock Sync
PartOf=cyclpaper.service
After=cyclpaper.service

[Service]
Type=simple
ExecStart=%h/.cargo/bin/cyclpaper clock --watch 60000
Restart=on-failure
RestartSec=5

[Install]
WantedBy=graphical-session.target
EOF

systemctl --user daemon-reload
systemctl --user enable --now cyclpaper-clock.service
```

#### Option B: Compositor Autostart

If your compositor does not use `systemd --user`, launch the worker directly from your compositor configuration:

- **Sway** (`~/.config/sway/config`):
  ```text
  exec cyclpaper daemon
  ```
- **Hyprland** (`~/.config/hypr/hyprland.conf`):
  ```text
  exec-once = cyclpaper daemon
  ```
- **Niri** (`~/.config/niri/config.kdl`):
  ```kdl
  spawn-at-startup "cyclpaper" "daemon"
  ```
- **River** (`~/.config/river/init`):
  ```sh
  cyclpaper daemon &
  ```

### KDE Plasma 6 (Wayland & X11)

On KDE Plasma 6, **do not** start `cyclpaper daemon`. Once you install the native Plasma plugin (`cyclpaper kde install` — see [Getting Started](getting-started.md#4-running-on-kde-plasma-6-wayland--x11)) and select **Cycle Paper** in **Desktop and Wallpaper** settings, `plasmashell` starts and manages the wallpaper worker automatically at every login.

If you use a time-of-day pack on KDE Plasma 6, you can still enable the `cyclpaper-clock.service` unit above (pointing `PartOf=plasma-plasmashell.service` and `After=plasma-plasmashell.service`) to trigger periodic `cyclpaper clock` ticks over the shared IPC socket.

### Managing & Verifying on Linux

```sh
cyclpaper status                              # Check PID, active pack, variant, and phase
systemctl --user status cyclpaper.service     # Check systemd service health
journalctl --user -u cyclpaper.service -f     # Stream daemon logs
cyclpaper reload --hot                        # Reload manifests/PNGs preserving phase
cyclpaper stop                                # Stop the worker cleanly
```

---

## 3. Windows 10 & 11 Startup

Ensure `cyclpaper.exe` and `cyclpaper-windows.exe` are installed in the same directory on your `PATH` (for example via `cargo install`):

```powershell
cargo install --locked --path crates/cyclpaper
cargo install --locked --path crates/cyclpaper-windows
```

### Manual Start

```powershell
# Start cyclpaper-windows.exe detached in the background (no console window)
cyclpaper daemon

# Or pass a pack directly without config.json
cyclpaper daemon --pack "C:\Users\you\wallpapers\jungle_waterfall_clear" --pause-on-fullscreen

# Or run attached to the terminal for troubleshooting
cyclpaper daemon --foreground --verbose
```

When invoked without `--foreground`, `cyclpaper daemon` spawns `cyclpaper-windows.exe` detached (`CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW`), waits until the IPC socket (`%LOCALAPPDATA%\cyclpaper\cyclpaper.sock`) is ready, and exits.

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

Test the task immediately without logging out:

```powershell
Start-ScheduledTask -TaskName "CyclePaperDaemon"
cyclpaper status
```

To remove the scheduled task later:

```powershell
Unregister-ScheduledTask -TaskName "CyclePaperDaemon" -Confirm:$false
```

#### Optional: Automatic Time-of-Day Sync on Windows

For packs with `schedule_hints.clock`, register a companion periodic task that calls `cyclpaper clock` every 5 minutes (it exits immediately on each tick, so no extra background process is needed):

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

### Managing & Verifying on Windows

```powershell
cyclpaper status                                  # Check PID, active pack, variant, and phase
cyclpaper apply --variant t_20_15 --transition 4s # Switch variant with crossfade
cyclpaper set --blend blend                       # Enable smooth palette blending
cyclpaper reload --hot                            # Reload manifests/PNGs preserving phase
cyclpaper stop                                    # Stop the worker and restore static desktop
```

---

## 4. Troubleshooting Startup

- **Worker exits immediately on startup:** run `cyclpaper daemon --foreground --verbose` in a terminal to see the exact error (most commonly a typo in `config.json`, a missing pack path, or `cyclpaper-wayland` / `cyclpaper-windows.exe` not in the same directory as `cyclpaper`).
- **`IPC socket is already in use`:** another wallpaper worker is already running. Check `cyclpaper status` or stop it first with `cyclpaper stop`.
- **Windows desktop icons or Explorer restarted:** `cyclpaper-windows` listens for the `TaskbarCreated` message and display topology changes (`WM_DISPLAYCHANGE`) and re-attaches automatically. If needed, restart the worker with `cyclpaper stop` followed by `cyclpaper daemon`.
