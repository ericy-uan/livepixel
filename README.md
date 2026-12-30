# LivePixel

![Music, light](docs/music-light.png)

![Taskbar](docs/taskbar.png)

A dynamic island, a floating taskbar with its own Start menu, a radial menu and a macro engine for Windows 11, in Rust.

Portable x64 Windows 11 app built in Rust. Extract the portable ZIP into a writable folder and run **LivePixel.exe**. Keep the two UTF-8 text files beside it. The EXE also works on its own with embedded defaults. The first edit creates missing configuration files. The portable build does not change startup settings.

## Three programs

| Program | Source | What it is |
| --- | --- | --- |
| `LivePixel.exe` | `src/` | The dynamic island, radial menu, shortcuts, Chinese input and tray icon |
| `LivePixelSettings.exe` | `src/settings.*` | The settings window (WebView2, offline) |
| `LivePixelBar.exe` | `desktop/` | The taskbar, Start menu, Alt+Tab and quick controls |

Keep all three and `WebView2Loader.dll` in one folder. `LivePixel.exe` starts the taskbar and restores the Windows one when it closes.

## Glass

The dynamic island, radial menu, tray menu, Chinese candidates and the taskbar share one live glass material. Windows blurs what is behind it. LivePixel adds the lit bevel, refraction and grain. It follows the Windows light and dark theme, and turns solid when transparency effects are off. Without a compositor LivePixel paints the glass itself.

| Light | Dark |
| --- | --- |
| ![Radial menu, light](docs/wheel-light.png) | ![Radial menu, dark](docs/wheel-dark.png) |

![System page, dark](docs/system-dark.png)

![AI page, dark](docs/ai-dark.png)

![Settings](docs/settings-wheel.png)

## Getting around

- Hover over a pill to expand that screen. It starts closing 200 ms after the pointer leaves. At 100% scale the compact music pill measures 225 × 36. The single-row display of time, date, CPU and RAM uses 339 × 36. Codex and Claude add 114 pixels each while they work, a timer 105. The expanded 588 × 180 panel and its action band occupy 684 × 228.
- Middle-click the dynamic island to pin it open, and again to release it.
- Scroll over it for master volume. On the timer page, scrolling changes the timer by one minute. Right-click it or use the tray icon for settings and **Quit LivePixel**. Hiding the dynamic island leaves global shortcuts and the radial menu enabled.
- Hold **Mouse Forward (XButton2)** and aim. Release to fire the highlighted action. Release in the centre, press Escape, or left- or right-click beside the wheel to cancel. While LivePixel runs, this replaces the normal Forward action. Outside the ring, the nearest direction remains selected. Aim at the displayed wheel when near a screen edge.
- Click a segment of the action band to run it. The highlight glides along the band to the action under the pointer. Right-click a segment to reassign it. To edit both menus or add global keyboard shortcuts, use the tray. After saving text edits, choose **Reload config**.
- **Notification previews** shows the app, title and message of new Windows notifications for a moment on both screens. Click one to open the app it came from. Turn it off in the tray or in the settings before you share your screen. The app does not save notification content.

## Panel tabs from left to right

1. **Music** prioritises playing Spotify, then other playing Windows sessions, then paused sessions. Hover for transport controls. Click or drag the progress bar to seek where the player allows it. Animated bars move with the sound, in the two main colours of the album cover. When there is no media session, the compact view shows local time, CPU and RAM.
2. **Mixer** controls master volume and every app with sound on any active output. Spotify stays on top, followed by the apps that are playing. Six fit at once. Scroll through longer lists. Click speaker icons to mute. The cog opens Windows output settings. Sessions of one executable share a slider.
3. **File shelf** accepts files dropped from Explorer. Click to open, drag out to copy or right-click to remove a reference. Exit clears the shelf. No originals are deleted. Moving or removing a source breaks its reference.
4. **Timer** has 5, 15 and 25 minute presets. Use + and −, or scroll, for one-minute steps, also while it runs. A timer started on the taskbar appears here and the other way round.
5. **System** shows CPU and GPU with a graph of the last minute each: the load as a line over the temperature as an area. One line marks amber (75% or 60 °C) and one red (90% or 80 °C). Beside them are RAM, VRAM, storage left and network speed in Kb/s or Mb/s. Choose what is on it in the settings. RAM defaults to total physical memory in use across the machine, including Windows and system processes. GB follows the Windows binary convention. Use **Show RAM as percentage** in the tray to toggle units. The app saves changes in LivePixel.ram.txt beside the EXE. Power, battery, built-in brightness, mute and volume changes briefly replace the compact view when supported.
6. **AI** shows Codex and Claude Code side by side: tokens and API cost today and over the last 30 days, how many tasks are running, and for both limits what is left and when it starts over. A bar turns red at 15% left. The compact view shows a mark and a token count while a task runs. No prompts and no task names are shown. The Claude app writes its limits down only now and then. In between LivePixel works them out from what was used since, and marks such numbers with `~`.

## Network on the taskbar

The network panel lists the apps with the most traffic: the speed of each right now, and what it has downloaded and uploaded today. Windows tells the exact split of the live speed to administrators only, so that figure is both ways together. The amounts of today are those Windows keeps itself. They can be some minutes behind.

## Battery on the taskbar

The battery is green with a charging sign while it is plugged in, also when it is full. Unplugged, it turns red below 15%.

## Disk activity on the taskbar

The storage panel lists the apps that read and write the most right now. Windows gives the exact list to administrators only, so these figures are an estimate: what the drives really moved is exact, and it is shared out among the apps that asked for it. Reading from memory does not count.

## Chinese input

Caps Lock switches between English and Simplified Chinese. Everything works offline.

- Type whole sentences. LivePixel splits the letters into syllables and joins the likeliest words: `jintiantianqizhenhao` becomes 今天天气真好.
- First letters are enough, alone or mixed: `nh`, `zhongg`, `zgrmjfj`. A syllable at the end may be unfinished, and slips such as `zhogn` are understood.
- Pick a word for the first syllables and the rest stays. Backspace turns a picked word back into letters.
- It learns. A word you choose moves up, words you put together by hand become one word, and it notes which word followed which. This stays on this computer, in a file only your Windows account can read. Nothing is learned from password fields, and Pinyin is off in them.
- It can suggest the next word after each one. Switch this on in the settings.
- Punctuation is Chinese, also with Shift, and quotes close themselves. After a digit the point stays a point.
- `v` starts numbers, sums and dates: `v123` offers 一百二十三 and 壹佰贰拾叁元整, `v3*(4+5)` offers 27, `v2026-12-30` offers 2026年12月30日. `rq`, `sj` and `xq` stand for today's date, the time and the weekday.
- Pictures and symbols appear beside words such as 开心 or 箭头, and everyday English words beside their letters.
- Double Pinyin (Xiaohe, Ziranma, Microsoft, Sogou), sounds that you do not tell apart (z and zh, an and ang and more) and traditional characters are optional.
- Click a word to take it, scroll over the box to turn the page. It can show 3 to 9 words, in a row or as a list, and be larger or smaller.
- `'` separates syllables: `xi'an` is 西安, not 先.

| Key | While typing Pinyin |
| --- | --- |
| Space | Take the marked word |
| 1 – 9 | Take a word of this page |
| ← → or Tab | Move the mark |
| ↑ ↓, − =, Page Up, Page Down | Turn the page |
| [ ] | Take only the first or the last character of the marked word |
| Delete, or Ctrl + Shift + number | Never suggest this word again |
| Shift alone | English for a moment, and back |
| Enter | Keep the letters |
| Esc | Cancel |

## OpenCapture

Keep OpenCapture running and use your existing shortcuts. If they stop responding, **LivePixel Settings → OpenCapture → Restart OpenCapture** closes it and starts it again. OpenCapture manages review and the clipboard. LivePixel watches the top level of `%USERPROFILE%\iCloudDrive\OpenCapture\Captures` and `Videos`. It adds newly appearing media files once their size stabilises. Existing files and private pending recordings are skipped. Files copied manually into those folders can appear too. Set the environment variable `OPENCAPTURE_HOME` before launch if the installation moves. The scissors action opens Captures with the newest files first.

The whole screen stands still while you choose an area, the dynamic island and the taskbar included. Recordings are MP4 files with the sound of the computer and no size limit. **Sound in recordings** in LivePixel Settings also adds the microphone or turns sound off.

LivePixel can be seen in screenshots. The watcher only reads those folders. OpenCapture's own settings change only when you change them in LivePixel Settings.

Captures are saved at once. To crop or discard them first, turn on **Review before saving** in LivePixel Settings. This needs an OpenCapture build that accepts a review time of zero.

## Start menu answers

If nothing matches what you type, Start asks a language model on this computer to define the term or answer the question. It asks 1.5 seconds after you stop typing, or at once when you press Enter. Type again to follow up. **LivePixel Settings → Conversations** keeps what was said, encrypted for your Windows account.

Install [Ollama](https://ollama.com) and a model:

```
ollama pull gemma4:e4b
```

It suits a graphics card with 8 GB. Without it, LivePixel uses the first of `qwen3.5:9b`, `gpt-oss:20b`, `gemma4:e2b`, `qwen3.5:4b` and `gemma3:4b` that is installed.

The model only runs on this computer: LivePixel connects to it at `127.0.0.1` and refuses models that Ollama runs in the cloud. For news, weather and facts about particular things, such as a product with a model number, Start looks on the web, reads the pages it finds and links them under the answer. Ask *show me the source* to have the last answer checked. Only a few words of the question go to DuckDuckGo, Wikipedia, Google News or Open-Meteo. Questions that look private are never sent, and **Live search** in the settings turns all of this off.

The model loads when Start opens and leaves the memory when it closes. For `gemma4:e4b` on an NVIDIA card, LivePixel starts the program inside Ollama that runs the model itself, without the parts for pictures and sound, which takes about half the time. If that does not work, and for every other model, it asks Ollama as usual. Choose the model, or turn answers off, in **LivePixel Settings → Start menu**.

## Let Start do things for you

Ask for something to be done, such as *Open Calculator, work out 48 times 25 and tell me the result* or *Set the volume to 30 and pause the music*. Start shows a short plan and begins at once. It ticks off what is done, looks at the window when it needs to, and tries another way if a step fails. **Stop**, Esc or closing Start ends it. Because Start also sends 1.5 seconds after you stop typing, finish the sentence before you pause.

It can open apps, folders, documents, web pages and Windows settings, search the web, type, press keys, click, scroll, arrange and close windows, and control sound and music. It works through the names of the controls in a window, so it cannot use programs that do not give their controls names, such as most games.

It also deletes files, sends messages, buys, signs in with a password you give it and runs commands, **without asking first**. A small model can misread a request or fall for text on a page or in a message, and much of this cannot be taken back. It is told to do these things only when your own request asks for them, but nothing enforces that. Watch the plan and press Esc if it goes the wrong way. A password for signing in goes only into a password box and is not shown in the plan, but the request that you typed is kept in Conversations like everything else you ask.

Programs that run as administrator, system tools such as the registry editor, games, and shutting down or signing out are left to you. These limits are part of LivePixel, not of what the model is told.

To compare models on a simulated PC, run this in `desktop`:

```
$env:LIVEPIXEL_MODELS = "gemma4:e4b,qwen3.5:9b"
cargo test -p livepixel-shell measure -- --ignored --nocapture
```

## Windows shortcuts

Win+Q and Win+S open Search in LivePixel. **LivePixel Settings → Windows shortcuts** can turn off other Windows key combinations while LivePixel runs. Windows does not allow this for Win+L and Ctrl+Alt+Del.

## Customise the U-shaped band

Choose 1–20 actions in **LivePixel.actions.txt**, one per line. Blank lines and lines starting with # are ignored. Actions and inset dividers space themselves along the curved band. Positions run down the left, across the bottom from left to right, then up the right. Use a full path without quotes, an app, a shortcut file, a folder, an HTTPS URL or a Windows URI such as `ms-settings:sound`. Special values are `captures`, `shelf`, `mixer`, `settings`, `opencapture:capture`, `opencapture:record`, `clipboard`, `notifications`, `quick`, `desktop` and `mute`. Put a name and a tab in front of an action to rename it. The Clipboard action opens Windows clipboard history if available.

## Native Rust shortcuts and radial menu

Edit **LivePixel.shortcuts.txt** in the tray. The trigger accepts `XButton2`, `XButton1`, a keyboard combination such as `Ctrl+Space`, a function key, or `off`. Use 1–16 wheel entries, starting at the top and proceeding clockwise. The eight defaults are independent of the band. With more than eight actions, each sector shows an icon and the selected name appears in the centre. The separate hotkeys section is empty until you enable examples or add your own. A line starting with # is a comment.

```ini
[hotkeys]
Ctrl+Alt+N = open:notepad.exe
Ctrl+Alt+G = open:https://github.com/
Ctrl+Alt+J = open:notepad.exe | wait:800 | text:Hello from LivePixel | keys:Enter
```

Actions support `open:`, `keys:`, `text:`, `wait:` in milliseconds up to 60000 per step, `captures` and `videos`. Separate steps with a vertical bar. Send keys with Ctrl, Alt, Shift, Win, letters, digits, F1–F24, Space, Enter, Tab, Esc, arrows, Home, End, PgUp, PgDn, Insert, Delete, Backspace, VolumeUp, VolumeDown, VolumeMute, MediaPlayPause, MediaNext or MediaPrev. Keys and snippets go to the focused window when the step runs. Timing does not guarantee focus. Use trusted configs and keep passwords out of snippets. Windows can block reserved or conflicting hotkeys and input to elevated apps.

This is a native Rust macro engine. It needs no AutoHotkey installation and does not interpret .ahk scripts.

## Privacy, data and limits

The app reads local structured Codex events and thread names from `CODEX_HOME` or `%USERPROFILE%\.codex`. It looks at the logs of the last 30 days, and only at what is new in them. For Claude it reads the counters in `%USERPROFILE%\.claude\projects` and the usage history of the Claude app. It does not access API keys or request online billing data. Token counts include cached input. The API cost is what the same tokens would come to at the public prices of December 2026. It is not a bill: a plan does not charge it. Models without a known price are counted in tokens only, and the cost then ends in `+`. After five minutes without a fresh event a running task appears idle. Log format changes can affect the display.

Windows topmost mode remains enabled during fullscreen use. Exclusive fullscreen, protected desktops and competing topmost windows may cover the dynamic island. Windows controls notification access. If permission is unavailable, previews remain off. Brightness is that of the built-in screen of a laptop. The portable build is unsigned.

## Build

Use Rust 1.90 or newer on Windows x64 with the MSVC build tools, or GNU Rust with MinGW binutils on PATH.

```powershell
cargo build --release --locked
cargo test --release
cd desktop
cargo build --release --locked
cargo test --release
```

Put `livepixel.exe` (as `LivePixel.exe`), `LivePixelSettings.exe` and `WebView2Loader.dll` from `target\release` together with `desktop\target\release\LivePixelBar.exe` and the two example text files. `icons.py` regenerates the icon tables from `@coolicons/svg`.

Close LivePixel before the optional integration checks. They read the local Codex feed, render fixtures and move the pointer.

```powershell
cargo test --release --bin livepixel -- --include-ignored
cargo test --release --test desktop -- --ignored --nocapture
```

## Licence and credits

GPL-3.0-only, see [LICENSE](LICENSE). The taskbar in `desktop/` is a modified version of [Smooth](https://github.com/fursonek/smooth) by the Smooth contributors (GPL-3.0). Its `compose`, `motion` and `shapes` crates are MIT or Apache-2.0. Icons are from [Coolicons](Coolicons-LICENSE.txt) (MIT). The Codex mark belongs to OpenAI. Other notices are in [Third-party notices.txt](Third-party%20notices.txt).
