# Chess

*Version 10 · © 2026 MAN Corporation*

A 3D chess game written in Rust with GTK 4 and libadwaita, modelled on
macOS Chess: a wooden board viewed at an angle, pieces you pick up and drag,
a "thinking" computer opponent, hints, take-backs and a game log.

## Features

- Real-time 3D board (OpenGL in a `GtkGLArea`): shadow mapping, 4× MSAA,
  tone-mapped lighting. The background follows the light/dark style.
- Animations: pieces arc between squares (knights jump higher), captured
  pieces sink and fade, pawns shrink and regrow on promotion, rooks slide
  during castling, pieces drop in at the start and fly home on a new game,
  the checkmated king topples, and the camera turns smoothly to face the
  side to move in two-player games.
- Click-to-move or drag-and-drop, with outlined legal-move squares (red for captures),
  last-move and check highlights, and the selected piece glows in the
  system accent colour.
- Computer opponent at five strengths (an alpha-beta search with
  iterative deepening, a transposition table, quiescence search and
  PeSTO evaluation). It runs on a background thread.
- Hints (a green arrow plus a toast), take back, and a game log sidebar.
- libadwaita UI: header bar, `AdwOverlaySplitView` log, `AdwAlertDialog`
  for new game, promotion and game over, `AdwPreferencesDialog`,
  `AdwAboutDialog`. The window adapts to narrow sizes.

## Controls

| Action | Input |
| --- | --- |
| Move a piece | Click the piece, then a square, or drag it |
| Orbit the camera | Right-drag, or drag on the background |
| Zoom | Scroll or pinch |
| New game | Ctrl+N |
| Take back | Ctrl+Z |
| Hint | Ctrl+Shift+H |
| Rotate board | Ctrl+R |
| Game log | F9 |

On macOS, Ctrl is ⌘.

## Building

You need Rust 1.85 or newer, GTK ≥ 4.12 and libadwaita ≥ 1.6.

```sh
# Fedora
sudo dnf install gtk4-devel libadwaita-devel
# Debian / Ubuntu
sudo apt install libgtk-4-dev libadwaita-1-dev
# macOS
brew install gtk4 libadwaita adwaita-icon-theme

cargo run --release
```

To install on Linux, copy `target/release/chess` into your `PATH`,
`data/com.mancorporation.Chess.desktop` into `~/.local/share/applications/`, and
`data/icons/hicolor/scalable/apps/com.mancorporation.Chess.svg` into
`~/.local/share/icons/hicolor/scalable/apps/`.

## Credits

- 3D chess piece and board models by **Steek Stook**, CC0 1.0
  ("Chess Pieces Asset Pack V1"); see `assets/LICENSE-assets.txt`.
- The board texture is based on "Chess game Staunton No. 6" by
  **Wilfredor**, CC0 1.0.

## Packages

All packages are written to `dist/`.

| Package | Command | Where it runs |
| --- | --- | --- |
| macOS app | `packaging/macos/build-app.sh` | macOS with Homebrew `gtk4 libadwaita librsvg adwaita-icon-theme` |
| AppImage | `packaging/appimage/build-appimage.sh` | Linux with GTK/libadwaita dev packages |
| Flatpak | `flatpak-builder --user --install --force-clean build-dir packaging/flatpak/com.mancorporation.Chess.yml` | Linux with flatpak-builder |
| AppImage/Flatpak from macOS | `packaging/linux/build-in-docker.sh appimage\|flatpak [linux/amd64]` | Docker (e.g. Colima) |

`Chess.app` is self-contained: GTK, libadwaita, the Adwaita icons and image
loaders are copied into the bundle, so it runs without Homebrew. It is signed
ad-hoc, so the first launch on another Mac needs right-click → Open.

The GitHub Actions workflow in `.github/workflows/packages.yml` builds all
three packages (x86_64 Linux, Apple Silicon macOS) when you push a `v*` tag.
