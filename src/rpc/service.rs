//! Only this module starts the Go helper. All chat traffic uses the same RPC socket interface.
use super::*;
use std::{
    fs::{self, DirBuilder, Permissions},
    io::{IsTerminal, Read},
    os::{
        fd::OwnedFd,
        unix::{
            fs::{DirBuilderExt, PermissionsExt},
            process::CommandExt,
        },
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

fn validate_profile_dir(path: &Path) -> Result<PathBuf, &'static str> {
    DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
        .map_err(|_| "Cannot create ~/.keycap.")?;
    let meta = fs::symlink_metadata(path).map_err(|_| "Cannot inspect ~/.keycap.")?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err("~/.keycap must be a private directory (0700).");
    }
    Ok(path.to_path_buf())
}

fn profile() -> Result<PathBuf, &'static str> {
    let path = std::env::home_dir()
        .ok_or("Cannot find home directory.")?
        .join(".keycap");
    validate_profile_dir(&path)
}

#[cfg(any(keycap_bundled, test))]
fn helper_next_to(exe: &Path) -> PathBuf {
    fs::canonicalize(exe)
        .unwrap_or_else(|_| exe.to_path_buf())
        .with_file_name("keycap-service")
}

const SERVICE_ENV_ALLOWLIST: &[&str] = &[
    "PROXY_TYPE",
    "PROXY",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

const LOGIN_ENV_ALLOWLIST: &[&str] = &["LANG", "LC_CTYPE", "LC_ALL"];

fn allowlisted_env(
    mode: &str,
    mut lookup: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> Vec<(&'static str, std::ffi::OsString)> {
    if !matches!(mode, "serve" | "login") {
        return Vec::new();
    }
    let mut vars = Vec::new();
    for &key in SERVICE_ENV_ALLOWLIST {
        if let Some(val) = lookup(key).filter(|v| !v.is_empty()) {
            vars.push((key, val));
        }
    }
    // Keybase's libkb/env.go reads uppercase HTTPS_PROXY/HTTP_PROXY and requires
    // PROXY_TYPE (socks | http_connect) before enabling proxy dialing.
    let get = |vars: &[(&'static str, std::ffi::OsString)], name: &str| {
        vars.iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.clone())
    };
    if get(&vars, "HTTPS_PROXY").is_none()
        && let Some(val) = get(&vars, "https_proxy")
    {
        vars.push(("HTTPS_PROXY", val));
    }
    if get(&vars, "HTTP_PROXY").is_none()
        && let Some(val) = get(&vars, "http_proxy")
    {
        vars.push(("HTTP_PROXY", val));
    }
    if get(&vars, "PROXY_TYPE").is_none()
        && let Some(proxy) = get(&vars, "PROXY")
            .or_else(|| get(&vars, "HTTPS_PROXY"))
            .or_else(|| get(&vars, "HTTP_PROXY"))
    {
        let is_socks = proxy
            .to_str()
            .is_some_and(|s| s.to_ascii_lowercase().starts_with("socks"));
        if !is_socks {
            vars.push(("PROXY_TYPE", std::ffi::OsString::from("http_connect")));
        }
    }
    if mode == "login" {
        for &key in LOGIN_ENV_ALLOWLIST {
            if let Some(val) = lookup(key).filter(|v| !v.is_empty()) {
                vars.push((key, val));
            }
        }
    }
    vars
}

fn command(home: &Path, mode: &str, socket: &Path) -> Result<Command, &'static str> {
    // Packaged builds always use their own helper, even on the build machine.
    #[cfg(keycap_bundled)]
    let helper = helper_next_to(
        &std::env::current_exe().map_err(|_| "Cannot locate the Keycap executable.")?,
    );
    #[cfg(not(keycap_bundled))]
    let helper = concat!(env!("OUT_DIR"), "/keycap-service");
    let mut command = Command::new(helper);
    command
        .env_clear()
        .env("HOME", home)
        .env(
            "KEYBASE_RUN_MODE",
            if mode == "check" { "devel" } else { "prod" },
        )
        .env("TMPDIR", socket.parent().unwrap())
        .current_dir(home)
        .arg(mode)
        .arg(socket);
    for (key, val) in allowlisted_env(mode, |k| std::env::var_os(k)) {
        command.env(key, val);
    }
    Ok(command)
}

fn runtime() -> Result<tempfile::TempDir, &'static str> {
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|_| "Cannot create private service directory.")
}

pub fn login() -> Result<(), &'static str> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("Run --login in an interactive terminal.");
    }
    let dir = runtime()?;
    let mut cmd = command(&profile()?, "login", &dir.path().join("rpc"))?;
    if let Some(term) = std::env::var_os("TERM") {
        cmd.env("TERM", term);
    }
    eprintln!("Keycap uses a separate Keybase device and stores device secrets in ~/.keycap.");
    let status = cmd
        .status()
        .map_err(|_| "Could not start the login helper.")?;
    if !status.success() {
        return Err("Keycap login did not finish.");
    }
    println!("Login complete. Open Keycap normally.");
    Ok(())
}

pub struct Service {
    child: Child,
    control: UnixStream,
    runtime: tempfile::TempDir,
}

impl Service {
    #[cfg(test)]
    pub fn start() -> Result<Self, &'static str> {
        Self::launch(Some(profile()?))
    }

    pub fn spawn() -> Result<Self, &'static str> {
        Self::spawn_in(Some(profile()?))
    }

    pub fn ready_watcher(&self) -> Result<UnixStream, &'static str> {
        let watcher = self.control.try_clone().map_err(|_| TRANSPORT)?;
        watcher
            .set_read_timeout(Some(Duration::from_secs(60)))
            .map_err(|_| TRANSPORT)?;
        Ok(watcher)
    }

    pub fn wait_ready(watcher: &mut UnixStream) -> Result<(), &'static str> {
        let mut ready = [0];
        if watcher.read_exact(&mut ready).is_err() || ready != [1] {
            return Err(
                "Close any other Keycap instance. Run the Keycap executable in a terminal for details. To sign in, add --login.",
            );
        }
        Ok(())
    }

    fn spawn_in(home: Option<PathBuf>) -> Result<Self, &'static str> {
        let runtime = runtime()?;
        let (mode, home) = match home.as_deref() {
            Some(home) => ("serve", home),
            None => ("check", runtime.path()),
        };
        let (control, peer) = UnixStream::pair().map_err(|_| TRANSPORT)?;
        let child = command(home, mode, &runtime.path().join("rpc"))?
            // Isolate from terminal Ctrl+C so parent control-socket EOF drives shutdown.
            .process_group(0)
            .stdin(Stdio::from(OwnedFd::from(peer)))
            .stdout(Stdio::null())
            .spawn()
            .map_err(|_| "Could not start the managed service.")?;
        Ok(Self {
            child,
            control,
            runtime,
        })
    }

    fn launch(home: Option<PathBuf>) -> Result<Self, &'static str> {
        let service = Self::spawn_in(home)?;
        let mut watcher = service.ready_watcher()?;
        Self::wait_ready(&mut watcher)?;
        Ok(service)
    }

    pub fn path(&self) -> PathBuf {
        self.runtime.path().join("rpc")
    }

    fn shutdown(&mut self) -> Result<(), &'static str> {
        let _ = self.control.shutdown(std::net::Shutdown::Both);
        match self.child.wait_timeout(Duration::from_secs(5)) {
            Ok(Some(status)) if status.success() => Ok(()),
            Ok(Some(_)) => Err("The managed service exited unsuccessfully."),
            _ => {
                let _ = self.child.kill();
                let _ = self.child.wait();
                Err("Could not shut down the managed service cleanly.")
            }
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none()
            && let Err(error) = self.shutdown()
        {
            eprintln!("{error}");
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    registered: bool,
    logged_in: bool,
}

async fn probe(path: PathBuf, start: Instant) -> Result<(), &'static str> {
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    let bytes = call(
        &mut socket,
        1,
        "keybase.1.config.getCurrentStatus",
        json!({"sessionID":0}),
    )
    .await?;
    let status: Account = reply(1, &bytes)?;
    if status.registered || status.logged_in {
        return Err("Expected an empty service profile.");
    }
    println!(
        "Service started, signed out ({:.2} ms)",
        start.elapsed().as_secs_f64() * 1000.
    );
    let bytes = inbox(&mut socket, 2).await?;
    if !matches!(reply::<IgnoredAny>(2, &bytes), Err(SIGNED_OUT)) {
        return Err("Expected SCLoginRequired from the chat service.");
    }
    println!("Inbox returned SCLoginRequired (201)");
    updates::register(&mut socket).await?;
    println!("Chat notifications registered");
    Ok(())
}

pub fn check() -> Result<(), &'static str> {
    let start = Instant::now();
    let mut service = Service::launch(None)?;
    futures_lite::future::block_on(futures_lite::future::or(
        probe(service.path(), start),
        async {
            async_io::Timer::after(Duration::from_secs(10)).await;
            Err("Timed out checking the managed service.")
        },
    ))?;
    service.shutdown()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_dir_rejects_group_readable_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let private = dir.path().join("private");
        assert_eq!(validate_profile_dir(&private).unwrap(), private);
        assert_eq!(
            fs::symlink_metadata(&private).unwrap().permissions().mode() & 0o777,
            0o700
        );

        let wide = dir.path().join("wide");
        fs::create_dir(&wide).unwrap();
        fs::set_permissions(&wide, Permissions::from_mode(0o755)).unwrap();
        assert!(validate_profile_dir(&wide).is_err());

        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&private, &link).unwrap();
        assert!(validate_profile_dir(&link).is_err());
    }

    #[test]
    fn bundled_helper_lookup_follows_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("MacOS");
        fs::create_dir(&bundle).unwrap();
        let real_exe = bundle.join("keycap");
        fs::write(&real_exe, b"bin").unwrap();
        let link = dir.path().join("keycap-link");
        std::os::unix::fs::symlink(&real_exe, &link).unwrap();
        assert_eq!(
            helper_next_to(&link),
            fs::canonicalize(&bundle).unwrap().join("keycap-service")
        );
    }

    #[test]
    fn env_allowlist_passes_proxy_certs_and_login_locale_only() {
        use std::ffi::OsString;
        let fake_env = |key: &str| match key {
            "HTTPS_PROXY" => Some(OsString::from("http://proxy:8080")),
            "SSL_CERT_FILE" => Some(OsString::from("/etc/ssl/corp.pem")),
            "HTTP_PROXY" => Some(OsString::from("")),
            "LANG" => Some(OsString::from("en_US.UTF-8")),
            "LC_CTYPE" => Some(OsString::from("UTF-8")),
            "KEYCAP_GITHUB_TOKEN" => Some(OsString::from("secret")),
            _ => None,
        };
        let serve = allowlisted_env("serve", fake_env);
        assert_eq!(
            serve,
            vec![
                ("HTTPS_PROXY", OsString::from("http://proxy:8080")),
                ("SSL_CERT_FILE", OsString::from("/etc/ssl/corp.pem")),
                ("PROXY_TYPE", OsString::from("http_connect")),
            ]
        );
        let login = allowlisted_env("login", fake_env);
        assert_eq!(
            login,
            vec![
                ("HTTPS_PROXY", OsString::from("http://proxy:8080")),
                ("SSL_CERT_FILE", OsString::from("/etc/ssl/corp.pem")),
                ("PROXY_TYPE", OsString::from("http_connect")),
                ("LANG", OsString::from("en_US.UTF-8")),
                ("LC_CTYPE", OsString::from("UTF-8")),
            ]
        );
        // Lowercase https_proxy mirrors to HTTPS_PROXY and enables http_connect.
        let lower = allowlisted_env("serve", |key| match key {
            "https_proxy" => Some(OsString::from("http://lower:3128")),
            _ => None,
        });
        assert_eq!(
            lower,
            vec![
                ("https_proxy", OsString::from("http://lower:3128")),
                ("HTTPS_PROXY", OsString::from("http://lower:3128")),
                ("PROXY_TYPE", OsString::from("http_connect")),
            ]
        );
        // Explicit PROXY_TYPE is preserved, and socks URLs do not force http_connect.
        let socks_explicit = allowlisted_env("serve", |key| match key {
            "PROXY_TYPE" => Some(OsString::from("socks")),
            "PROXY" => Some(OsString::from("127.0.0.1:1080")),
            _ => None,
        });
        assert_eq!(
            socks_explicit,
            vec![
                ("PROXY_TYPE", OsString::from("socks")),
                ("PROXY", OsString::from("127.0.0.1:1080")),
            ]
        );
        let socks_url = allowlisted_env("serve", |key| match key {
            "HTTPS_PROXY" => Some(OsString::from("socks5://127.0.0.1:1080")),
            _ => None,
        });
        assert_eq!(
            socks_url,
            vec![("HTTPS_PROXY", OsString::from("socks5://127.0.0.1:1080"))]
        );
        assert!(allowlisted_env("check", fake_env).is_empty());
    }
}
