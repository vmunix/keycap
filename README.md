# Keycap

[![CI](https://github.com/vmunix/keycap/actions/workflows/ci.yml/badge.svg)](https://github.com/vmunix/keycap/actions/workflows/ci.yml)

A keyboard-first Keybase chat client for macOS and Linux. Keycap talks
directly to the Keybase service over a Unix socket.

Keycap is an unofficial client under active development. Try
[`--preview`](#run) with fictional chats before connecting your account.

For a relocatable build with the Go helper, see [Local release builds](packaging/README.md).

## Build

Install rustup and Go 1.25 or newer. The repository pins Rust 1.100.1.
On macOS use Xcode with the Metal toolchain. On Debian 12, start with
the following build dependencies.

```sh
sudo apt install build-essential pkg-config libclang-dev libxkbcommon-x11-dev \
  libwayland-dev libfontconfig-dev libxcb1-dev libx11-xcb-dev libvulkan-dev \
  libasound2-dev fonts-dejavu-core
```

Linux needs a working Vulkan driver. In a Debian 12 VM with Xvfb, the
stock Mesa software driver gave a black window. Mesa 25.0.7 from
bookworm-backports rendered the chats correctly.

## Run

```sh
# Use your running, signed-in Keybase service.
cargo run --locked --release

# Browse fictional chats offline.
cargo run --locked -- --preview

# Check the managed service without an account.
cargo run --locked -- --service-check
```

The default paths are `~/Library/Caches/Keybase/keybased.sock` on macOS
and `$XDG_RUNTIME_DIR/keybase/keybased.sock` on Linux. With no
`XDG_RUNTIME_DIR`, Linux uses `~/.config/keybase/keybased.sock`. Set
`KEYBASE_SOCKET_FILE` to use a different trusted socket. For read-only
access with manual refresh use `cargo run --locked -- --rpc SOCKET`.

The default build includes the Go service. To use only the Rust client
with a running service, omit Go and run `cargo run --locked --no-default-features`.

### Run without a Keybase installation

This path is experimental. **Login can add a device to your account.**
Keycap uses Keybase’s file-based secret store in `~/.keycap`. Treat that
directory as private device data. Use a test account until provisioning
and restart have been verified together.

```sh
cargo run --locked -- --login
cargo run --locked -- --standalone
```

Run the first command in an interactive terminal. Follow the upstream
prompts. The second command starts a private service for that profile
and opens Keycap. Use `--standalone` on subsequent runs. Running without
arguments always selects the installed service. See [Service details](STANDALONE.md).

## Shortcuts

| Action | macOS | Linux |
| --- | --- | --- |
| Commands | ⌘Shift+P | Ctrl+Shift+P |
| Preferences | ⌘, | Ctrl+, |
| Find messages in a chat | ⌘F | Ctrl+F |
| Jump to latest | ⌘End | Ctrl+End |
| Find a chat by name | ⌘K | Ctrl+K |
| Next or previous match | Ctrl+Tab or Ctrl+Shift+Tab | Ctrl+Tab or Ctrl+Shift+Tab |
| Open the match while search has focus | Enter | Enter |
| Clear the focused search field | Esc | Esc |
| Insert a newline in the composer | Shift+Enter | Shift+Enter |
| Send the draft | Enter or ⌘Enter | Enter or Ctrl+Enter |
| Refresh inbox and open thread | ⌘R | Ctrl+R |
| Quit | ⌘Q | Ctrl+Q |

### Organize conversations

The left menu below the name filter puts **Channels first** or **DMs first**.
Direct messages include group DMs. Drag the divider to resize the two
sections. They scroll independently. Keycap remembers the channel share
even if you reverse the order. Choose **Combined** for a single list.
The right menu sorts each section by **Recent** activity, **Unread first**
(most recent within each group), or **A–Z** by displayed name.

Click the star on any row to pin or unpin it without opening the chat.
**Pinned** stays first in the order you added conversations. Pins, grouping
and sorting are local to Keycap and persist across restarts. You can also
type `pin`, `sort`, `group` or `combine` in the command palette.

On startup, Keycap reopens the last live chat or opens the first chat. If you
start typing a search while the inbox loads, Keycap waits for your selection.
The sidebar filters chat names locally. Type parts of the team and channel
name in any order. Click a row or press Enter to open it. For message text,
use **Find** in the open chat (⌘F or Ctrl+F).
Ctrl+Tab opens a chat immediately. A blue dot means unread.

## Messaging

**Quit Keycap before switching Keybase accounts.** Each request uses
the service’s active account. A running window retains messages and drafts
by conversation ID. Two accounts can share the same channel.

Keycap listens for incoming messages and new conversations. Notifications
refresh the inbox and, when affected, the open thread. Use **Refresh** to resync and
restart a stopped listener after a disconnect.

Each chat keeps its own draft. Press Enter to send and Shift+Enter for a
new line. Turn off **Enter sends messages** in Preferences to use Enter
for new lines. ⌘Enter on macOS and Ctrl+Enter on Linux work in either mode.

Switching chats leaves a pending send addressed to the original conversation.
Keycap clears that draft when the service confirms a message ID. If delivery is
unconfirmed, Keycap refreshes the chat and keeps the text. Check the chat
before sending again. There is no automatic resend.

Keycap sends plain text with payment processing disabled. Keybase can
execute messages that begin with `/` as commands. Add a leading space or
use a code block to send a path or command as text.

Quitting discards drafts. If you quit during a send, the service might
already have accepted it. Refresh the chat after restarting to check.

### Reading and replying

Keycap starts with 40 events. Scroll up or select **Older** to load earlier
messages. The list renders visible rows and a small margin. It follows new
messages at the bottom and keeps your place when you scroll up. On normal
quit, Keycap saves the last live chat ID and reading position.

After one continuous second at the bottom of a focused live chat, Keycap
updates your read position through the Keybase service. This can clear
unread badges on other devices. Scrolling up, switching chats or opening
Find cancels the timer. When caught up, you can still jump to the first message
that was unread when you opened the chat. New unread messages take
priority. Turn off **Mark read after 1s at
bottom** in **Preferences** to leave the Keybase read position unchanged.

Once Keycap identifies your account, your name and initials use Keycap green.
Other senders get distinct colors within each chat until all eight colors
are in use. Keycap remembers those colors until you quit.

Click a badge to load that person's Keybase avatar across chats.
Click again to use initials.
Keycap saves the usernames you choose in preferences. If a picture is
unavailable, the badge keeps the initials. Hover for details.

Open **Commands** with the keyboard or the button beside the app name.
Type a filter, use the arrow keys and press Enter. **Jump to first unread**
loads earlier pages if necessary. **Find** matches a case-insensitive substring in message text and author
names in this chat. Enter moves to the previous match, Shift+Enter to the next.
**Search older** requests earlier pages until a match or the start of history.
Use **Stop** to cancel. The query stays in Keycap. The match count covers
loaded messages. Live refreshes keep the current viewport through the latest
message and can drop older results. Use **Search older** to fetch them again.

Select **…** beside a message to reply or react. Click a reaction to
toggle it. You can edit your own text or delete your own messages after
confirmation. Finish an existing draft before you edit. Exploding messages
stay hidden.

### Developer tools

Keycap formats fenced code, mixed prose and unified diffs. **Copy** copies
a code block without its fences. Syntax highlighting runs in the background
for tagged blocks up to 32 KiB. TypeScript and JSX use the JavaScript grammar.

Click a web link or a GitHub reference such as `owner/project#42`,
`owner/project!42` or `owner/project@abc1234` to open it in your browser.
Set a default GitHub repository in **Preferences** to use `#42`, `!42`
or a short commit hash. The default applies across conversations.

### Send photos and videos

Use **+**, drop files on the chat, or paste an image into the composer.
Attach up to five PNG, JPEG, WebP, GIF, MP4, MOV or WebM files, up to 24 MiB
each. Use **×** to remove a file before sending. An optional caption goes
on the first attachment. Finish any reply or edit before attaching files.

Keycap stages private temporary copies so a later edit to the source file
cannot change what you send. It removes a copy when you remove the file,
the service confirms the post, or Keycap quits normally.

One Send posts the files in order. Keybase stores each as a separate
message. Keycap displays adjacent photos from the batch as a gallery.
It also groups photos from the same sender within a minute of each
other when there is no batch tag. A new caption starts a new group.
Double-click any picture to enlarge it. Each tile has its own message
actions. Other clients may show individual attachments.

If a post fails, Keycap stops the batch and keeps the unconfirmed and
remaining files. Check the chat before sending again. Remove any file
that already arrived.

### Media and integrations

| Capability | Default | Behavior |
| --- | --- | --- |
| Inline Keybase images | On | Fetch visible thumbnails through the Keybase service. Use **Load image** for a still without a thumbnail. |
| GIF and video autoplay | Off | Enable animated GIFs and short silent video previews. |
| Website titles | Off | Request a public HTTPS page on port 443. Redirects are disabled. |
| GitHub issues and PRs | Off | Fetch title and state from `api.github.com`. |
| Use GitHub CLI login | Off | Use the signed-in `gh` account for GitHub previews. |
| Linear issues | Off | Fetch title and state from `api.linear.app`. |
| Desktop notifications | Off | Skip muted chats and the focused chat while following new messages. Alerts omit message content and names. |

Double-click an inline image to open a resizable window. Keycap shows the
thumbnail while it requests the original through the Keybase service.
**Fit** follows window size. **100%** maps image pixels to display pixels.
At **100%** and **200%**, drag or scroll to pan. Esc and ⌘W (Ctrl+W on
Linux) close the viewer. The viewer shows a still frame for GIFs.
Originals are limited to 24 MiB, 8192 pixels per side and 96 MiB of decoded
pixel data. If the original cannot load, the preview stays visible.

A GIF without a thumbnail can download the original to show its first
frame. Inline files have a 24 MiB limit. Larger files can show a Keybase
thumbnail.

Select **Play video** for full inline playback. Use **Pause**, **Resume**,
**Replay**, **Stop** and **Unmute** in the chat. Playback starts muted.
Switching chats stops it. Play and Replay reuse the video while it is cached. Optional
autoplay uses a silent preview of up to six seconds.

Video needs FFmpeg. Audio needs FFplay. Install them on PATH or set
`KEYCAP_FFMPEG` and `KEYCAP_FFPLAY` to their executable paths. FFmpeg
can temporarily cache decrypted video on disk to seek through it.

Preview controls show the destination host. **Load once** fetches that
card. **Always allow** remembers a website host. **Enable GitHub** and
**Enable Linear** apply across chats. Clear allowed hosts and change
integration settings in **Preferences**. Automatic previews disclose
visible link destinations to the relevant site or API. Keycap disables
outgoing link previews in its managed service. An installed service can
still fetch previews when sending URLs, according to Keybase’s settings.

For private GitHub repositories, select **Use GitHub CLI login** in
**Preferences** or on a failed card. This runs `gh api` using the account
configured by `gh auth login`. It takes precedence over
`KEYCAP_GITHUB_TOKEN`. With the option off, Keycap uses that environment
variable if present and otherwise requests public data. The login choice
does not enable automatic previews.

Linear requires `KEYCAP_LINEAR_API_KEY`. Launch from
the configured shell if your desktop launcher lacks those variables.
Keycap does not store API keys in preferences. The preview and read-only
modes do not load media or integration cards.

### Preferences and local state

Open **Preferences** with the gear or ⌘, (Ctrl+, on Linux). Select an
installed message font, set the message size from 12 to 22 px and adjust
UI scale from 80% to 120%. Code stays monospace. The sample updates as
you change the settings. Changes save automatically.
Keycap stores `settings.json` and `session.json` under
`~/Library/Application Support/Keycap` on macOS and
`$XDG_CONFIG_HOME/keycap` (default `~/.config/keycap`) on Linux.
Use `KEYCAP_CONFIG_DIR` for separate settings and session state.
These files contain no message bodies or drafts. The Keybase service
manages its own cache.

Keycap keeps the following caches in memory across chat switches.

| Content | Limit | Reuse |
| --- | --- | --- |
| Avatars | 256 pictures at 64 × 64 | Recheck visible badges after an hour. Keybase manages the disk cache. |
| Inline media and cards | 128 entries and 72 MiB of decoded images and video sources | Reuse attachments by conversation and message. Approved links share a request and title across chats. Titles expire after five minutes on refresh or navigation. |
| Full-size images | Four recent originals or 96 MiB of decoded pixels, whichever fills first | Windows for the same image share the download and decoded picture. |

**Load once** applies to that card for the current chat visit. Disabling a
preview integration clears its automatic cards. Chat history still comes
from the Keybase service when you open a chat.

## Measure a slow load

Run `KEYCAP_TIMINGS=1 cargo run --locked --release`. Compare the first
load with a few refreshes. Use the same conversation and a similar page
size. Debug builds can overstate the cost of parsing and rendering.

Keycap writes local timing lines to stderr for inbox, history, send, upload and action responses.
Each line includes success, response bytes and the count of displayable
items or confirmed sends. No chat names, IDs, message text or service diagnostics are
included.

| Field | What it measures |
| --- | --- |
| `transport_ms` | Connect to the socket and exchange RPC frames, including destination lookup for sends |
| `decode_ms` | Decode MessagePack and build the Rust chat data |
| `view_ms` | Build the top-level GPUI view, excluding virtual row layout |
| `to_view_ms` | Request start through that render, including scheduling and waiting |

These are wall times. The total includes the other stages. It excludes
layout, paint and display latency. Responses delivered together share
one view measurement. Cancelled requests have no timing line.

## Testing

Run `cargo test --locked` for offline tests. The service test needs permission
to bind a local Unix socket. Run `cargo test --locked --no-default-features`
to test the Rust client alone.

With FFmpeg and FFplay installed, run
`cargo test --locked video -- --ignored` for video and audio playback.
See [service verification](STANDALONE.md#verification) for the optional
signed-in, read-only timing test.

## Contributing

See the [contribution guide](CONTRIBUTING.md) for local checks and pull
requests. [Report security issues privately](SECURITY.md).

## License

You can use Keycap under either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE). Dependencies, including the
Keybase service, retain their own licenses.
