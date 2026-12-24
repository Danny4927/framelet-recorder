#![forbid(unsafe_code)]
//! Restarts the application once under the [`PluginPolicy`] (ADR-0034).
//!
//! GStreamer reads its settings from the environment, which a running process
//! must not change. So the application starts itself again with the prepared
//! environment before it does anything else. The plugin folder is found by
//! fixed rules in both starts and never taken from a setting.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::plugin_policy::{MediaRuntime, PluginPolicy, PolicyError, REGISTRY};

/// Set in the restarted process, so that it never restarts again.
const RESTARTED: &str = "FRAMELET_RESTARTED";
/// Start of the name of the private folder that holds the plugin cache.
const PRIVATE_FOLDER: &str = "framelet-media-";
const REGISTRY_FILE: &str = "registry.bin";

/// How the program goes on after [`prepare_process`].
#[derive(Debug)]
pub enum ProcessStart {
    /// This process may use GStreamer.
    Prepared(PreparedProcess),
    /// A prepared process has taken over; this one has to end now. Only on
    /// systems that cannot replace a process, that is on Windows.
    HandedOver,
}

/// A process whose environment follows the [`PluginPolicy`].
#[derive(Debug)]
pub struct PreparedProcess(PluginPolicy);

impl PreparedProcess {
    /// Starts GStreamer and removes the plugin cache, which is used only
    /// once. Reads every installed plugin, so it may take seconds; do not
    /// call it on the UI thread.
    ///
    /// # Errors
    /// Returns a [`PolicyError`] when GStreamer is incomplete or a plugin
    /// comes from elsewhere.
    pub fn initialize(self) -> Result<MediaRuntime, PolicyError> {
        let runtime = self.0.initialize();
        remove_private_folder(&self.0.registry_file);
        runtime
    }
}

/// Restarts the program under the plugin rules, or reports that this has
/// already happened. Call it first in `main`: on Unix the restarted program
/// replaces this process, so nothing before it is kept.
///
/// # Errors
/// Returns a [`PolicyError`] when no plugin folder exists, the restart fails,
/// or the restarted process does not have the prepared environment. The
/// program can go on, but cannot record.
pub fn prepare_process() -> Result<ProcessStart, PolicyError> {
    let plugin_folder = plugin_folder().ok_or(PolicyError::MissingPluginFolder)?;
    if std::env::var_os(RESTARTED).is_some() {
        let policy = PluginPolicy {
            plugin_folder,
            registry_file: std::env::var_os(REGISTRY).unwrap_or_default().into(),
        };
        policy.check_environment(std::env::vars_os())?;
        if !is_new_private_file(&policy.registry_file) {
            return Err(PolicyError::Environment(REGISTRY.into()));
        }
        return Ok(ProcessStart::Prepared(PreparedProcess(policy)));
    }
    restart(plugin_folder)
}

fn restart(plugin_folder: PathBuf) -> Result<ProcessStart, PolicyError> {
    let failed = |error: io::Error| PolicyError::Restart(error.to_string());
    let program = std::env::current_exe().map_err(failed)?;
    let policy = PluginPolicy {
        plugin_folder,
        registry_file: create_private_folder().map_err(failed)?.join(REGISTRY_FILE),
    };
    let mut command = Command::new(program);
    command.args(std::env::args_os().skip(1));
    policy.apply(&mut command);
    command.env(RESTARTED, "1");
    let result = take_over(command);
    if result.is_err() {
        remove_private_folder(&policy.registry_file);
    }
    result.map_err(failed)
}

/// Returns only when it failed.
#[cfg(unix)]
fn take_over(mut command: Command) -> io::Result<ProcessStart> {
    use std::os::unix::process::CommandExt;
    Err(command.exec())
}

#[cfg(not(unix))]
fn take_over(mut command: Command) -> io::Result<ProcessStart> {
    command.spawn().map(|_| ProcessStart::HandedOver)
}

/// Creates a new folder for the plugin cache that, on Unix, only this user can
/// open. An existing folder is never used.
fn create_private_folder() -> io::Result<PathBuf> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let folder =
        std::env::temp_dir().join(format!("{PRIVATE_FOLDER}{}-{time}", std::process::id()));
    create_folder(&folder)?;
    Ok(folder)
}

#[cfg(unix)]
fn create_folder(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(folder)
}

/// The temporary folder of a Windows user is already closed to other users.
#[cfg(not(unix))]
fn create_folder(folder: &Path) -> io::Result<()> {
    fs::create_dir(folder)
}

/// The folder of `registry_file`, if [`create_private_folder`] names it so.
fn private_folder(registry_file: &Path) -> Option<&Path> {
    registry_file.parent().filter(|folder| {
        folder.parent() == Some(&std::env::temp_dir())
            && folder
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(PRIVATE_FOLDER))
    })
}

/// Whether the cache is still to be written in a private folder. An existing
/// one could name plugins that somebody else chose.
fn is_new_private_file(registry_file: &Path) -> bool {
    private_folder(registry_file).is_some_and(Path::is_dir)
        && fs::symlink_metadata(registry_file)
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// Removes the cache and its folder, but nothing that [`create_private_folder`]
/// did not make. A leftover does no harm: no later start reads it.
fn remove_private_folder(registry_file: &Path) {
    if let Some(folder) = private_folder(registry_file) {
        let _ = fs::remove_file(registry_file);
        let _ = fs::remove_dir(folder);
    }
}

/// The folder of the distribution's GStreamer plugins. These places belong to
/// the system and only administrators can write there.
#[cfg(not(windows))]
fn plugin_folder() -> Option<PathBuf> {
    [
        // Debian and Ubuntu.
        format!("/usr/lib/{}-linux-gnu", std::env::consts::ARCH),
        // Fedora and openSUSE; must come before /usr/lib, which holds the
        // 32-bit libraries there.
        "/usr/lib64".into(),
        // Arch Linux.
        "/usr/lib".into(),
    ]
    .iter()
    .map(|libraries| Path::new(libraries).join("gstreamer-1.0"))
    .find(|folder| folder.join("libgstcoreelements.so").is_file())
}

/// The plugins that belong to the GStreamer library this program was loaded
/// with. Windows looks for the library next to the program first and then in
/// `PATH`; the plugins are as trustworthy as that library.
#[cfg(windows)]
fn plugin_folder() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    let search = std::env::var_os("PATH").unwrap_or_default();
    let folders = program
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .chain(std::env::split_paths(&search));
    plugins_of_library(folders)
}

/// Plugins of the first folder with the GStreamer library: beside it in
/// `gstreamer-1.0`, as Framelet will be packaged, or in `lib` next to it, as
/// GStreamer's own installer puts them.
#[cfg(any(windows, test))]
fn plugins_of_library(folders: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let library = folders
        .into_iter()
        .find(|folder| folder.is_absolute() && folder.join("gstreamer-1.0-0.dll").is_file())?;
    let installed = library
        .parent()
        .map(|root| root.join("lib").join("gstreamer-1.0"));
    std::iter::once(library.join("gstreamer-1.0"))
        .chain(installed)
        .find(|folder| folder.join("gstcoreelements.dll").is_file())
}

#[cfg(test)]
mod tests {
    use std::process::Output;

    use super::*;
    use crate::plugin_policy::SYSTEM_PATH;

    const CHILD: &str = "process::tests::child_process";
    /// Unix reads the first; Windows prefers `TMP` over `TEMP`.
    const TEMPORARY: [&str; 3] = ["TMPDIR", "TMP", "TEMP"];

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("framelet-start-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn is_empty(&self) -> bool {
            fs::read_dir(&self.0).unwrap().next().is_none()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Stands in for the application; does nothing in a normal test run.
    #[test]
    fn child_process() {
        if std::env::var_os("FRAMELET_TEST_START").is_none() {
            return;
        }
        match prepare_process() {
            Ok(ProcessStart::Prepared(process)) => {
                println!(
                    "\nprepared, {:?}, {}",
                    std::env::args().nth(1),
                    std::env::var("GST_PLUGIN_PATH").is_ok()
                );
                println!("format {:?}", process.initialize().map(|_| ()));
            }
            Ok(ProcessStart::HandedOver) => println!("\nhanded over"),
            Err(error) => println!("\nrefused: {error}"),
        }
    }

    fn start(temporary: &Folder, variables: &[(&str, &str)]) -> String {
        let Output { status, stdout, .. } = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CHILD, "--nocapture"])
            .env("FRAMELET_TEST_START", "1")
            .envs(TEMPORARY.map(|name| (name, &temporary.0)))
            .envs(variables.iter().copied())
            .output()
            .unwrap();
        assert!(status.success());
        String::from_utf8_lossy(&stdout).into_owned()
    }

    #[test]
    fn the_program_restarts_itself_once_with_clean_settings() {
        let temporary = Folder::new("restart");
        let output = start(&temporary, &[("GST_PLUGIN_PATH", "/somewhere")]);
        // Arguments are kept, foreign settings are gone.
        assert!(
            output.contains("prepared, Some(\"--exact\"), false"),
            "{output}"
        );
        assert!(output.contains("format Ok(())"), "{output}");
        assert_eq!(
            output.matches("handed over").count(),
            usize::from(cfg!(windows))
        );
        assert!(temporary.is_empty(), "the plugin cache must be removed");
    }

    #[test]
    fn a_restarted_process_with_other_settings_is_refused_and_never_restarts() {
        let temporary = Folder::new("refused");
        let output = start(&temporary, &[(RESTARTED, "1")]);
        assert!(output.contains("refused: "), "{output}");
        assert!(!output.contains("prepared"), "{output}");
        assert!(temporary.is_empty());
    }

    /// Marker, plugin folder, and cache variable are right, but the cache is
    /// not one that this start has prepared.
    #[test]
    fn a_restarted_process_accepts_only_its_own_new_cache() {
        let temporary = Folder::new("cache");
        let private = temporary.0.join(format!("{PRIVATE_FOLDER}1"));
        fs::create_dir(&private).unwrap();
        let start_with = |cache: &Path| {
            start(
                &temporary,
                &[
                    (RESTARTED, "1"),
                    (SYSTEM_PATH, plugin_folder().unwrap().to_str().unwrap()),
                    (REGISTRY, cache.to_str().unwrap()),
                ],
            )
        };
        let refused = format!("refused: unexpected GStreamer setting {REGISTRY}");
        let foreign = start_with(&temporary.0.join(REGISTRY_FILE));
        assert!(foreign.contains(&refused), "{foreign}");
        let cache = private.join(REGISTRY_FILE);
        fs::write(&cache, b"planted").unwrap();
        let planted = start_with(&cache);
        assert!(planted.contains(&refused), "{planted}");
        assert_eq!(fs::read(&cache).unwrap(), b"planted");
        // Control: the same settings with a new cache are accepted.
        fs::remove_file(&cache).unwrap();
        let accepted = start_with(&cache);
        assert!(accepted.contains("prepared"), "{accepted}");
    }

    #[test]
    fn only_the_own_private_folder_is_removed() {
        let temporary = Folder::new("remove");
        let foreign = temporary.0.join("registry.bin");
        fs::write(&foreign, b"foreign").unwrap();
        remove_private_folder(&foreign);
        assert_eq!(fs::read(&foreign).unwrap(), b"foreign");
        let elsewhere = temporary.0.join(format!("{PRIVATE_FOLDER}1"));
        fs::create_dir(&elsewhere).unwrap();
        remove_private_folder(&elsewhere.join(REGISTRY_FILE));
        assert!(elsewhere.exists());
        let own = create_private_folder().unwrap();
        fs::write(own.join(REGISTRY_FILE), b"").unwrap();
        remove_private_folder(&own.join(REGISTRY_FILE));
        assert!(!own.exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_private_folder_is_closed_to_others() {
        use std::os::unix::fs::PermissionsExt;
        let folder = create_private_folder().unwrap();
        let mode = fs::metadata(&folder).unwrap().permissions().mode();
        remove_private_folder(&folder.join(REGISTRY_FILE));
        assert_eq!(mode & 0o777, 0o700);
        assert!(!folder.exists());
    }

    #[test]
    fn windows_plugins_belong_to_the_first_library_found() {
        let root = Folder::new("library");
        let write = |path: &str| {
            let path = root.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"").unwrap();
        };
        write("other/gstreamer-1.0/gstcoreelements.dll");
        write("installed/bin/gstreamer-1.0-0.dll");
        write("installed/lib/gstreamer-1.0/gstcoreelements.dll");
        write("packaged/gstreamer-1.0-0.dll");
        write("packaged/gstreamer-1.0/gstcoreelements.dll");
        write("broken/gstreamer-1.0-0.dll");
        let find =
            |folders: &[&str]| plugins_of_library(folders.iter().map(|folder| root.0.join(folder)));
        let expected = |folder: &str| Some(root.0.join(folder));
        // A plugin folder without the library is no reason to trust it.
        assert_eq!(
            find(&["other", "installed/bin", "packaged"]),
            expected("installed/lib/gstreamer-1.0")
        );
        assert_eq!(
            find(&["packaged", "installed/bin"]),
            expected("packaged/gstreamer-1.0")
        );
        assert_eq!(find(&["broken", "packaged"]), None);
        assert_eq!(plugins_of_library([PathBuf::from("packaged")]), None);
    }
}
