# Building Mappie on Linux

Mappie doesn't ship a Linux download yet, but it builds from source with a
single command. The result is one self-contained `mappie` binary.

## What you need to build it

- **Rust 1.95 or newer.** Install it with [rustup](https://rustup.rs). Distro
  packages of Rust are often too old.
- **A C compiler.** One of the libraries (the TLS used by the AI assistant)
  compiles a little C.
- **git**, to get the source.

You don't need cmake, pkg-config or any `-dev` packages for graphics or
windowing.

Debian, Ubuntu and Mint:

```sh
sudo apt install git gcc libc6-dev curl
```

Fedora:

```sh
sudo dnf install git gcc curl
```

Arch and Manjaro:

```sh
sudo pacman -S --needed git gcc curl
```

Then Rust:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Open a new terminal afterwards (or run `. "$HOME/.cargo/env"`) so `cargo` is
on your `PATH`. If you already have rustup, `rustup update stable` brings it
up to date.

## Build

```sh
git clone https://github.com/codewithkyle/mappie.git
cd mappie
cargo build --release --locked -p mappie
```

The first build downloads its dependencies and takes a few minutes. The
binary ends up at `target/release/mappie`. Run it from there:

```sh
./target/release/mappie
```

`--locked` builds with the exact dependency versions in `Cargo.lock`, the same
ones the Windows release uses.

To build a particular release instead of the latest code, check out its tag
first, for example `git checkout v0.7.1`.

## Install it (optional)

Copy the binary anywhere on your `PATH`:

```sh
install -Dm755 target/release/mappie ~/.local/bin/mappie
```

To get Mappie in your app launcher, add the icon and a desktop entry:

```sh
install -Dm644 assets/mappie-icon.png ~/.local/share/icons/hicolor/1024x1024/apps/mappie.png
cat > ~/.local/share/applications/mappie.desktop <<EOF
[Desktop Entry]
Type=Application
Name=Mappie
Comment=Battle map designer
Exec=$HOME/.local/bin/mappie %f
Icon=mappie
Categories=Graphics;
EOF
```

## What you need to run it

Most desktop installs already have everything below.

- **An X11 or Wayland desktop session.**
- **A graphics driver with Vulkan support.** On Intel and AMD this comes from
  Mesa (`mesa-vulkan-drivers` on Debian, Ubuntu and Fedora, `vulkan-radeon`
  or `vulkan-intel` on Arch). NVIDIA's own driver
  includes Vulkan.
- **The usual windowing and keyboard libraries**, which Mappie loads when it
  starts. On Debian and Ubuntu, a minimal system may need:

  ```sh
  sudo apt install libvulkan1 mesa-vulkan-drivers libxkbcommon0 libxkbcommon-x11-0 \
    libx11-6 libx11-xcb1 libxcursor1 libxi6 libxrandr2 libwayland-client0
  ```

- **A desktop portal** (`xdg-desktop-portal` plus the one for your desktop,
  such as `xdg-desktop-portal-gtk`, `-gnome`, `-kde` or `-hyprland`) for the
  Open and Save dialogs.
- **A Secret Service keyring**, such as GNOME Keyring or KWallet, if you want
  Mappie to remember API keys for the AI assistant. Without one, Mappie can
  read the keys from `ANTHROPIC_API_KEY` or `OPENAI_API_KEY` instead. Ollama
  needs no key.

Settings are kept in `~/.config/mappie/settings.json` (or under
`$XDG_CONFIG_HOME` if you set it).

## Updating

```sh
cd mappie
git pull
cargo build --release --locked -p mappie
```

Then copy the new binary over the old one if you installed it.

## Troubleshooting

**`rustc 1.xx is not supported by the following packages`**: your Rust is
too old. Run `rustup update stable`.

**`linker 'cc' not found`**: install the C compiler from
[What you need to build it](#what-you-need-to-build-it).

**`neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set`**: Mappie
was started outside a desktop session, for example over SSH. Run it from a
terminal inside your desktop.

**`opening library failed (libXcursor.so.1 ...)`** or another `.so` it can't
open: a windowing library is missing. Install the packages listed in
[What you need to run it](#what-you-need-to-run-it).

**The window doesn't open and the error mentions an adapter or Vulkan**:
check your Vulkan driver with `vulkaninfo --summary` (from `vulkan-tools`).
