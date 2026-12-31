# Keycap service

Keycap starts its own Go service for live chat. The Rust UI sends
MessagePack RPC requests through [Backend](src/backend.rs) over a private
Unix socket. The offline preview uses fictional data and starts no service.

## Lifecycle

Cargo builds [the helper](service/main.go) with
Go’s production tag. [go.mod](service/go.mod) pins the Keybase service
to [5004df86d540](https://github.com/keybase/client/tree/5004df86d540/go).
Cargo puts the helper in its build directory. Copying the Rust binary
alone will break login and live chat. [Release packages](packaging/README.md)
put the matching helper beside the app executable. Build on each target OS.

- `--service-check` starts a development profile under a private temporary
  directory. It skips login and background sync. The check requires an
  unregistered, signed-out device, an inbox error of `SCLoginRequired`
  (201), and successful notification registration.
- `--login` runs Keybase’s login engine and terminal prompts in the Go
  helper. The helper checks for an active device before reporting success.
  It uses the production service and can provision a new device.
- Launching Keycap without arguments opens the persistent profile in `~/.keycap`. The Go
  service takes Keybase’s profile lock and runs its normal background
  operations, including login, synchronization and account maintenance.
  Upstream also starts its local HTTP listener. Keycap exposes only chat.

Keycap creates its profile directory with mode 0700. It clears the child
environment, pins the home directory, and forwards only an explicit
allowlist of proxy and TLS certificate variables (`PROXY_TYPE`, `PROXY`,
`HTTPS_PROXY`/`HTTP_PROXY`/`NO_PROXY` and lowercase variants,
`SSL_CERT_FILE`, `SSL_CERT_DIR`) for `serve` and `login` (plus
`LANG`/`LC_CTYPE`/`LC_ALL` for `login`; `check` stays completely
isolated). When an HTTP/HTTPS proxy is set without `PROXY_TYPE`, Keycap
sets `PROXY_TYPE=http_connect` so Keybase's `ProxyDial` honors it (note
that Keybase's custom `ProxyDial` does not consult `NO_PROXY`). A custom home alone would still
share the [production keychain name](https://github.com/keybase/client/blob/5004df86d540/go/libkb/env.go#L1839-L1867).
The helper forces Keybase’s file store on both platforms. It does not
import your existing device or require the Keybase executable.

The helper signals readiness over a private control socket. Chat RPC uses
a separate Unix socket in a private temporary directory. Closing the
control socket stops the listener, including when the parent exits
unexpectedly. On normal quit Keycap waits for the helper and removes the
temporary directory. The device profile persists.

## Messaging

The Rust client uses [framed MessagePack](https://github.com/keybase/client/blob/5004df86d540/shared/docs/communication.md)
and [Keybase’s local chat protocol](https://github.com/keybase/client/blob/5004df86d540/protocol/avdl/chat1/local.avdl).
Each request owns a connection. Cancelling a read drops that connection.
The notification subscription has its own connection. Registration
precedes the initial inbox read. Refresh restarts a stopped listener.

Reads use `getInboxAndUnboxUILocal` and `getThreadLocal`. Sending first
resolves the selected conversation ID with `getInboxAndUnboxLocal`.
Keycap uses its exact triple, name and visibility in a blocking `postLocal`
call. Only a positive message ID confirms delivery. A lost reply leaves
the draft in memory. Keycap never retries a post automatically.

Opening a member card requests the profile from Keybase with `userCard`.
**Message** opens an existing private chat. **Start DM** calls
`newConversationLocal` after the profile loads and shows no user block.
Keybase can create a chat or restore a hidden, blocked or reported
conversation before you send anything. Closing the card cancels navigation
but cannot undo a request the service has already processed.

File sends use blocking `postFileAttachmentLocal` with the resolved
conversation ID, name and visibility. Keycap passes the service a private
snapshot path. It waits for a nonzero message ID before posting the next
file. A versioned batch tag and position in attachment metadata let
Keycap group pictures without changing individual message IDs.

History requests use `markAsRead: false`. In live mode, a separate
`markAsReadLocal` call advances the read position after one second at the
bottom of a focused chat. The request specifies the message ID visible
when the timer started. The service owns synchronization. Opted-in sender
badges use `keybase.1.avatars.loadUserAvatars` and the service avatar cache.

Older pages use the opaque
pagination cursor. A refresh can span several pages to reach a saved
message ID. Keycap reads the account name and frequently used emoji from
`getBootstrapStatus`. The bundled service ranks emoji for each account and
sends the updated list with reaction notifications. Media downloads use
`DownloadAttachmentLocal` and stream callbacks on a separate socket.
Custom emoji in messages and reactions use the same call. The service
names the attachment that holds each image. Keycap shows the emoji's name
until the image loads, or when inline Keybase images are off.

## Verification

Quit Keycap before running this optional test. It starts the bundled
service with your provisioned profile, registers for notifications, lists
the inbox and reads the first thread without marking it read. It prints
timings and sends no messages. Set `KEYCAP_TEST_CHANNEL` to a unique
channel name without the leading # to include an older page if available.

```sh
KEYCAP_TEST_SIGNED_IN=1 cargo test --locked signed_in_reads -- --ignored --nocapture
```

Before distribution, test provisioning and restart with a disposable
account, delivery between two devices, and coexistence with the stock
app. Check [legacy KBFS chats](https://github.com/keybase/client/blob/5004df86d540/go/chat/tlf.go#L38-L46)
separately. They can depend on the filesystem service. Public distribution still
needs platform signing, an update path and a review of upstream licenses
and notices.
