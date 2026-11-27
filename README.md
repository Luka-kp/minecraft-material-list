# Material List

A Windows app for checking off Minecraft material lists (Litematica schematics and
material list exports), with real item icons rendered in 3D like the inventory, an
always-on-top overlay for playing, and a phone page that stays in sync.

## Download

### [⬇ Download Material List Setup.exe](https://github.com/Luka-kp/minecraft-material-list/releases/latest/download/Material-List-Setup.exe)

1. Click the link above. Your browser downloads **Material-List-Setup.exe**.
2. Open the downloaded file and click **Install**.
3. Windows may say **"Windows protected your PC"**, because the app isn't signed by a
   big company. Click **More info**, then **Run anyway**.
4. Material List opens. You can find it later in the Start menu and on your Desktop.

No admin rights needed. To uninstall, use Settings → Apps.

**Updates are automatic.** The app checks for new versions, downloads them in the
background and installs them the next time you close it (or click **Restart now** in the
green bar). Your lists and progress are kept. Turn this off in Settings → Updates.
Version 1.1.0 and older can't update themselves: download the setup above once.

Prefer no installer? Every [release](https://github.com/Luka-kp/minecraft-material-list/releases/latest)
also has **Material-List-portable.exe**, which runs without installing.

The item icons come from Minecraft itself, so you need Minecraft (Java Edition)
installed and the version you play launched at least once.

## Use it on your phone

Check items off on your phone while you play. Works on **iPhone and Android**, nothing
to install on the phone.

1. In the app on your PC, click **📱 Phone**, then **Turn on phone access**.
2. If Windows asks whether to allow Material List on your network, click **Allow**.
3. Make sure your phone is on the **same Wi-Fi** as your PC.
4. Point your phone's camera at the QR code and tap the link (or type the address shown).

Your phone shows the open list with icons. Tap an item to check it off, or tap its count
to enter how many you have (+1 stack, +1 shulker box…). Everything syncs both ways
instantly: what you tick on the phone shows on the PC and in the overlay, and the other
way round. You can also switch lists and turn the PC overlay on or off from the phone.

Tip: on the phone, use **Add to Home Screen** (iPhone: Share button; Android: ⋮ menu) to
open it like an app. The address stays the same every time.

**Phone can't connect?**
- Phone and PC must be on the same Wi-Fi (not mobile data, not a guest network).
- In the 📱 Phone window, open "Phone can't connect?" and click
  **Allow through Windows Firewall…** (asks for admin rights).
- The app must be open on the PC (minimized is fine).

Phone access only works on your local network, and the address contains a random key,
so other people on the network can't use it without the link from your PC. It stays off
until you turn it on.

## What it opens
- `.litematic` schematics directly. Blocks are converted to items like Litematica
  does (double slabs ×2, doors and beds once, waterlogged blocks → water buckets,
  entities → spawn eggs or items).
- Material list `.json` exports (`{ "name": ..., "items": [{ "id", "count" }] }`)
- Litematica `.txt` / `.csv` material list exports
- Drop a file on the window, use **Open file…**, double-click a `.litematic` (Open with),
  or pick one from the schematic folders in the sidebar (your `.minecraft\schematics`
  folder and Ember launcher instances are found automatically; add others in Settings).

## Library
Every list you open is copied into the app's library with its own progress, so it
is still there after a restart even if the original file is moved or deleted. The
sidebar shows each list's percentage and what's left. Right-click an entry to show
the original file or remove it. If the original file changes (re-exported), the
list reloads automatically. Data lives in `%APPDATA%\mc-material-list\`.

## Using it
- **Click a row** (or its box) to check it off. Type or drag in the **have** field to
  enter a partial count. Right-click for +1 stack, +1 shulker box, have all.
- **List / Grid** switches between rows and an inventory-style slot grid.
- The small text under each item shows what's left, stacks + leftover, shulker boxes
  and double chests. Pick which ones in **Settings**.
- **Overlay**: an always-on-top window with what you still need. Toggle it in game with
  **F8** (changeable in Settings). Drag it to move it. Minecraft must run windowed or
  borderless, not exclusive fullscreen.
- Only one window runs at a time. Opening a file again hands it to the open window.

Textures come from your Minecraft client jar (newest vanilla version found in
`.minecraft\versions` or the Ember launcher). Pick another jar in Settings.

## Building from source
Needs [Rust](https://rustup.rs) on Windows.
```
.\build-installer.ps1      # app + dist\Material List Setup.exe
cargo build --release      # app only
cargo test
```
Developer helpers (debug build, which has a console): `--render-sheet out.png <ids…>`,
`--dump <files…>`, `--make-icon assets/icon.ico`. Set `MCML_CONFIG_DIR` to use a separate
data folder for testing, and `MCML_PHONE_LOCAL_ONLY=1` to keep the phone server on this PC.

### Project layout
- `src/` — the app (Rust, [egui](https://github.com/emilk/egui))
  - `phone.rs` + `phone.html` — the phone web server and page
  - `litematic.rs`, `list.rs` — reading schematics and list files
  - `assets.rs`, `itemdef.rs`, `model.rs`, `render.rs` — 3D item icons from the game jar
  - `update.rs` — auto-update from GitHub Releases
- `installer/` — `setup.exe`, which carries the app inside it

### Releasing a new version
1. Raise `version` in `Cargo.toml` and `installer/Cargo.toml`.
2. Run `.uild-installer.ps1`.
3. Create a GitHub release tagged `vX.Y.Z` with the setup uploaded as
   `Material-List-Setup.exe` (exact name: installed apps look for it to update).
