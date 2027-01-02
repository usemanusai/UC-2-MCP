//! Virtual display for headful Chrome.
//!
//! Cloudflare's managed challenge clears for a headful browser and does not
//! clear for `--headless=new`, so the server has to be able to run Chrome with
//! a real window even inside a container. `Xvfb` supplies that window; this
//! module starts one on demand and points `DISPLAY` at it.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// First display number tried when `DISPLAY` is unset.
const FIRST_DISPLAY: u32 = 99;

/// How long to wait for the X socket to appear.
const SOCKET_TIMEOUT: Duration = Duration::from_secs(10);

/// Screen geometry handed to Xvfb, matching a common desktop viewport.
const SCREEN: &str = "1920x1080x24";

/// The Xvfb child and the display value it serves, kept alive for the process.
static XVFB: Mutex<Option<(Child, String)>> = Mutex::new(None);

/// Outcome of [`ensure_display`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Display {
    /// `DISPLAY` was already set by the environment.
    Inherited(String),
    /// A new Xvfb was started on this display.
    Started(String),
}

impl Display {
    /// The `DISPLAY` value Chrome should use.
    pub fn value(&self) -> &str {
        match self {
            Display::Inherited(value) | Display::Started(value) => value,
        }
    }
}

/// Make sure a display is available for a headful Chrome.
///
/// Returns the inherited display when `DISPLAY` is already set, otherwise
/// starts `Xvfb` and sets `DISPLAY` for this process and every child it spawns.
pub fn ensure_display() -> Result<Display, String> {
    if let Some(existing) = std::env::var_os("DISPLAY") {
        let existing = existing.to_string_lossy().trim().to_string();
        if !existing.is_empty() {
            return Ok(Display::Inherited(existing));
        }
    }

    let mut guard = XVFB
        .lock()
        .map_err(|_| "display lock poisoned".to_string())?;
    if let Some((child, value)) = guard.as_mut() {
        if let Ok(None) = child.try_wait() {
            let value = value.clone();
            std::env::set_var("DISPLAY", &value);
            return Ok(Display::Started(value));
        }
    }

    let number = free_display_number()?;
    let value = format!(":{number}");
    let child = Command::new("Xvfb")
        .arg(&value)
        .args(["-screen", "0", SCREEN, "-nolisten", "tcp"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            format!(
                "headful mode needs a display and Xvfb could not be started ({error}); \
                 install xvfb in the image or launch with headless_mode=true"
            )
        })?;

    let socket = Path::new("/tmp/.X11-unix").join(format!("X{number}"));
    let deadline = Instant::now() + SOCKET_TIMEOUT;
    while Instant::now() < deadline {
        if socket.exists() {
            std::env::set_var("DISPLAY", &value);
            *guard = Some((child, value.clone()));
            return Ok(Display::Started(value));
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let mut child = child;
    let _ = child.kill();
    Err(format!(
        "Xvfb did not create {} within {}s",
        socket.display(),
        SOCKET_TIMEOUT.as_secs()
    ))
}

/// Stop the Xvfb child started by this process, if any.
pub fn shutdown_display() {
    if let Ok(mut guard) = XVFB.lock() {
        if let Some((mut child, _)) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Lowest display number whose socket is not held by a live X server.
///
/// Container restarts can leave stale X sockets and locks behind after the
/// Xvfb process is gone. A stale socket makes Xvfb fail to claim the display,
/// so drop it when the lock PID is no longer an Xvfb.
fn free_display_number() -> Result<u32, String> {
    for number in FIRST_DISPLAY..FIRST_DISPLAY + 16 {
        let socket = Path::new("/tmp/.X11-unix").join(format!("X{number}"));
        let lock = Path::new("/tmp").join(format!(".X{number}-lock"));
        // A dangling symlink or stale socket does not satisfy `exists()`, yet
        // Xvfb refuses to bind over it, so test the path itself and clean it.
        if std::fs::symlink_metadata(&socket).is_err() && !lock.exists() {
            return Ok(number);
        }
        if display_in_use(&lock) {
            continue;
        }
        let _ = std::fs::remove_file(&socket);
        let _ = std::fs::remove_file(&lock);
        // The stale path may live in a sticky directory owned by another user,
        // where the removal is refused; only claim the number when it is gone.
        if std::fs::symlink_metadata(&socket).is_err() && !lock.exists() {
            return Ok(number);
        }
    }
    Err("no free X display number in the 99-114 range".to_string())
}

fn display_in_use(lock: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(lock) else {
        return false;
    };
    let Ok(pid) = raw.trim().parse::<u32>() else {
        return false;
    };
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    comm.trim() == "Xvfb"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inherited_display_is_reported_verbatim() {
        assert_eq!(Display::Inherited(":0".to_string()).value(), ":0");
        assert_eq!(Display::Started(":99".to_string()).value(), ":99");
    }

    #[test]
    fn free_display_numbers_skip_existing_sockets() {
        let number = free_display_number().expect("a free display number");
        assert!((FIRST_DISPLAY..FIRST_DISPLAY + 16).contains(&number));
        let socket = Path::new("/tmp/.X11-unix").join(format!("X{number}"));
        assert!(!socket.exists());
        assert!(std::fs::symlink_metadata(&socket).is_err());
    }
}
