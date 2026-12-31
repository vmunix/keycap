# Keycap

[![CI](https://github.com/vmunix/keycap/actions/workflows/ci.yml/badge.svg)](https://github.com/vmunix/keycap/actions/workflows/ci.yml)

Keycap is an unofficial, keyboard-first Keybase chat client for macOS and
Linux. It uses Rust and GPUI Kit and runs its own [Keybase service](STANDALONE.md).
You don’t need to install Keybase on this computer.

## Build

Install rustup and Go 1.26 or newer. The repo pins Rust 1.100.1.
On macOS, install Xcode with the Metal toolchain. On Linux, you need a
working Vulkan driver and the development packages below (Debian 12).

```sh
sudo apt install build-essential pkg-config libclang-dev libxkbcommon-x11-dev \
  libwayland-dev libfontconfig-dev libxcb1-dev libx11-xcb-dev libvulkan-dev \
  libasound2-dev fonts-dejavu-core ca-certificates cmake
```

Install FFmpeg and FFplay for video and audio.

## Run

**Login adds a separate Keybase device.** Approve it from an existing device
and keep `~/.keycap` private. If you already used standalone mode, skip login.

```sh
cargo run --locked --release -- --login    # Once, in a terminal
cargo run --locked --release               # Each launch
cargo run --locked --release -- --preview  # Fictional chats, no login
```

By default, a focused chat is marked read after one second at the bottom.
You can turn this off in Preferences. External link previews are opt-in.

Type `:` and a name or open the emoji picker for stock and current-team emoji.

## Shortcuts

| Action | macOS | Linux |
| --- | --- | --- |
| Command palette | ⌘Shift+P | Ctrl+Shift+P |
| Back / forward | ⌘[ / ⌘] | Alt+← / Alt+→ |
| Recent chats and filter | ⌘K | Ctrl+K |
| Find a message | ⌘F | Ctrl+F |
| Search all chats | ⌘Shift+F | Ctrl+Shift+F |
| Conversation inspector | ⌘. | Ctrl+. |
| Find next / previous | ⌘G / ⌘Shift+G | Ctrl+G / Ctrl+Shift+G |
| Needs me | ⌘Shift+I | Ctrl+Shift+I |
| Next unread chat | Alt+Shift+↓ | Alt+Shift+↓ |
| Preferences | ⌘, | Ctrl+, |

Choose **Catch up** in Needs me to see unread activity by conversation. Press Enter to open the first unread post. Muted chats stay out of this view.

Needs me includes unread GitHub review requests from bots when the requested handle matches your Keybase username.
In Needs me, use J/K to move, Enter to open, S to save or remove and V to switch to Saved.
You can also save from message actions. Saved references stay on this device.

Use **People only** in the Inspector or command palette to hide routine bot posts until you switch chats. Replies, mentions, review requests for you, reactions, attachments and saved posts stay visible. Automatic read receipts pause while the filter is on.

Turn on **Compact bots** in the conversation inspector to group consecutive updates from the same bot. A single recognized update shows its status, reference and title. Click a group or press Space to see the latest update per recognized GitHub PR or Linear issue. Click a title for the original post or choose **Posts** for the full group. Groups stop at unread and day boundaries. Click **@YOU** to jump to the first review request for you. Expand **DEPS** for Dependabot and Renovate PRs or **AUTO** for consecutive `Auto-update … to <revision>` PRs.

## Contributing

[Development and tests](CONTRIBUTING.md) · [Local release builds](packaging/README.md) · [Private security reports](SECURITY.md)

## License

Choose [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
Dependencies retain their own licenses.
