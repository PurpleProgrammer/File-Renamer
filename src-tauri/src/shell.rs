//! The entry in the context menu of the Windows Explorer: a right click on a
//! folder opens it in File Renamer. It lives in the registry of the current
//! user, so no administrator rights are needed.

#[cfg(windows)]
mod windows {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    /// One key for a click on a folder, one for a click into an open folder.
    const KEYS: [(&str, &str); 2] = [
        (r"HKCU\Software\Classes\Directory\shell\FileRenamer", "%1"),
        (
            r"HKCU\Software\Classes\Directory\Background\shell\FileRenamer",
            "%V",
        ),
    ];
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn reg(args: &[&str]) -> Result<String, String> {
        let output = Command::new("reg")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }

    const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_NAME: &str = "FileRenamer";

    /// True when Windows starts this copy of the program at sign-in.
    pub fn autostart() -> bool {
        let Ok(exe) = program() else { return false };
        reg(&["query", RUN_KEY, "/v", RUN_NAME])
            .is_ok_and(|out| out.to_lowercase().contains(&exe.to_lowercase()))
    }

    pub fn set_autostart(enabled: bool) -> Result<(), String> {
        if !enabled {
            if reg(&["query", RUN_KEY, "/v", RUN_NAME]).is_ok() {
                reg(&["delete", RUN_KEY, "/v", RUN_NAME, "/f"])?;
            }
            return Ok(());
        }
        let command = format!("\"{}\" {}", program()?, super::HIDDEN);
        reg(&["add", RUN_KEY, "/v", RUN_NAME, "/d", &command, "/f"])?;
        Ok(())
    }

    fn program() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(exe.to_string_lossy().into_owned())
    }

    /// True when the entry exists and starts this copy of the program.
    pub fn enabled() -> bool {
        let Ok(exe) = program() else { return false };
        KEYS.iter().all(|(key, _)| {
            reg(&["query", &format!(r"{key}\command"), "/ve"])
                .is_ok_and(|out| out.to_lowercase().contains(&exe.to_lowercase()))
        })
    }

    pub fn set(enabled: bool, label: &str) -> Result<(), String> {
        if !enabled {
            for (key, _) in KEYS {
                // A key that is not there counts as removed.
                if reg(&["query", key]).is_ok() {
                    reg(&["delete", key, "/f"])?;
                }
            }
            return Ok(());
        }
        let exe = program()?;
        for (key, path) in KEYS {
            reg(&["add", key, "/ve", "/d", label, "/f"])?;
            reg(&["add", key, "/v", "Icon", "/d", &exe, "/f"])?;
            let command = format!("\"{exe}\" \"{path}\"");
            reg(&[
                "add",
                &format!(r"{key}\command"),
                "/ve",
                "/d",
                &command,
                "/f",
            ])?;
        }
        Ok(())
    }
}

/// Started with this argument the app shows no window, only its icon beside
/// the clock.
pub const HIDDEN: &str = "--hidden";

/// Whether the app starts when the user signs in; `None` where this program
/// cannot arrange that.
pub fn autostart() -> Option<bool> {
    #[cfg(windows)]
    {
        Some(windows::autostart())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::set_autostart(enabled)
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("unsupported".into())
    }
}

/// Whether the entry is switched on; `None` where there is no such menu.
pub fn context_menu() -> Option<bool> {
    #[cfg(windows)]
    {
        Some(windows::enabled())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn set_context_menu(enabled: bool, label: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::set(enabled, label)
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, label);
        Err("unsupported".into())
    }
}

/// Opens a web address in the user's browser. Only for addresses the app itself names.
pub fn open_url(url: &str) -> Result<(), String> {
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    } else if cfg!(target_os = "macos") {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    } else {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}
