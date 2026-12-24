# Local release builds

Run `scripts/package-release.sh` from the repository on each target OS.
Install the [build prerequisites](../README.md#build) and Python 3.
The script writes the archive to `target/dist/`. It includes both the Rust
client and its matching Go helper. Keep the executables together.

On macOS, unzip the archive and move Keycap.app to Applications.
The app has an ad hoc signature for local testing. Public distribution
still needs Developer ID signing and notarization.

On Linux, extract the archive and run `keycap/bin/keycap`. To use the
desktop launcher, install both binaries in the same directory on your
desktop session's PATH. Copy the contents of `keycap/share/` into
`~/.local/share/` to install the launcher and icon. Remove the old
`keycap.desktop` launcher if you installed it previously.

The binaries use the system libraries and Vulkan driver on the target machine. HTTPS previews and remote avatars
use the system certificate store. On Debian and Ubuntu, install
`ca-certificates`.

Check the extracted package without logging in.

```sh
# macOS
Keycap.app/Contents/MacOS/keycap --service-check

# Linux
keycap/bin/keycap --service-check
```

Before your first launch, provision the device in a terminal. Skip this
step if you already have a provisioned `~/.keycap` profile.

```sh
# macOS
Keycap.app/Contents/MacOS/keycap --login

# Linux
keycap/bin/keycap --login
```

Then open Keycap normally. It starts its bundled service.

The packaging script sets `KEYCAP_BUNDLED_SERVICE=1` for its Cargo build.
Packaged binaries locate the helper next to the executable. Run
`cargo build --locked --release` again to use the normal build-directory
helper with `target/release/keycap`.
