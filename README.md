# Keycap

[![CI](https://github.com/vmunix/keycap/actions/workflows/ci.yml/badge.svg)](https://github.com/vmunix/keycap/actions/workflows/ci.yml)

Keycap is an unofficial, keyboard-first Keybase chat client for macOS and
Linux. It’s built with Rust and GPUI Kit and talks directly to the local
Keybase service.

## Build

Install rustup and Go 1.26 or newer. The repo pins Rust 1.100.1.
On macOS, install Xcode with the Metal toolchain. On Linux, you need a
working Vulkan driver and the development packages below (Debian 12).

```sh
sudo apt install build-essential pkg-config libclang-dev libxkbcommon-x11-dev \
  libwayland-dev libfontconfig-dev libxcb1-dev libx11-xcb-dev libvulkan-dev \
  libasound2-dev fonts-dejavu-core ca-certificates cmake
```

If you already run Keybase, you can skip Go and the bundled service with
`cargo run --locked --release --no-default-features`.
Install FFmpeg and FFplay for video and audio.

## Run

```sh
# Try fictional chats offline.
cargo run --locked --release -- --preview

# Connect to your running, signed-in Keybase service.
cargo run --locked --release
```

Quit Keycap before switching Keybase accounts. By default, a focused chat
is marked read after one second at the bottom. You can turn this off in
Preferences. Keycap’s external link previews are opt-in.

### Run without a Keybase installation

The [bundled service](STANDALONE.md) is experimental. **Login can add a
device to your account.** Use a test account and keep `~/.keycap` private.

```sh
cargo run --locked --release -- --login       # Once, in a terminal
cargo run --locked --release -- --standalone  # Each launch
```

## Shortcuts

| Action | macOS | Linux |
| --- | --- | --- |
| Command palette | ⌘Shift+P | Ctrl+Shift+P |
| Find a chat | ⌘K | Ctrl+K |
| Find a message | ⌘F | Ctrl+F |
| Preferences | ⌘, | Ctrl+, |

## Contributing

[Development and tests](CONTRIBUTING.md) · [Local release builds](packaging/README.md) · [Private security reports](SECURITY.md)

## License

Choose [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
Dependencies retain their own licenses.
