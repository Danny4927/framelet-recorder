#![forbid(unsafe_code)]
//! Where GStreamer may load plugins from (REQ-SEC-03, ADR-0031).
//!
//! By default GStreamer also scans a folder in the user's home directory and
//! trusts a plugin cache there. Scanning runs code from every plugin file, so
//! the restriction must be in place *before* `gst::init`. GStreamer is
//! configured through environment variables only, and changing the environment
//! of the running process is `unsafe`. The process that uses GStreamer is
//! therefore started with a prepared environment, and refuses to initialize
//! GStreamer when that environment is not present.

use std::{
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
    process::Command,
};

use gstreamer as gst;

use crate::format::{MicrophoneFormat, VideoFormat};

pub(crate) const SYSTEM_PATH: &str = "GST_PLUGIN_SYSTEM_PATH_1_0";
pub(crate) const REGISTRY: &str = "GST_REGISTRY_1_0";
/// Every GStreamer setting starts with this prefix, including plugin paths,
/// the scanner program, and preset folders.
const PREFIX: &str = "GST_";

/// A plugin rule that is not met.
#[derive(Debug, PartialEq, Eq)]
pub enum PolicyError {
    /// GStreamer would use a setting that the policy did not make.
    Environment(String),
    /// No folder with GStreamer's plugins was found.
    MissingPluginFolder,
    /// The program could not be started again with the prepared environment.
    Restart(String),
    /// GStreamer could not be initialized.
    Initialization(String),
    /// A plugin outside the allowed folder is registered.
    ForeignPlugin(PathBuf),
    /// A required element does not exist in the allowed folder.
    MissingElement(String),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Environment(name) => write!(formatter, "unexpected GStreamer setting {name}"),
            Self::MissingPluginFolder => formatter.write_str("no GStreamer plugin folder found"),
            Self::Restart(reason) => write!(formatter, "the restart failed: {reason}"),
            Self::Initialization(reason) => write!(formatter, "GStreamer did not start: {reason}"),
            Self::ForeignPlugin(path) => {
                write!(
                    formatter,
                    "plugin outside the allowed folder: {}",
                    path.display()
                )
            }
            Self::MissingElement(name) => write!(formatter, "missing GStreamer element {name}"),
        }
    }
}

impl std::error::Error for PolicyError {}

/// The only folder plugins may come from, and a private plugin cache.
///
/// The folder must be writable by administrators only; the installer is
/// responsible for that. The cache must be a new file for every start.
#[derive(Debug, Clone)]
pub struct PluginPolicy {
    /// Installation folder of the GStreamer plugins.
    pub plugin_folder: PathBuf,
    /// Plugin cache of this start; must not exist yet.
    pub registry_file: PathBuf,
}

impl PluginPolicy {
    /// Prepares the environment of a process that will use GStreamer.
    pub fn apply(&self, command: &mut Command) {
        for (name, _) in std::env::vars_os().filter(|(name, _)| is_gstreamer_setting(name)) {
            command.env_remove(name);
        }
        command.env(SYSTEM_PATH, &self.plugin_folder);
        command.env(REGISTRY, &self.registry_file);
    }

    /// Checks that exactly the settings made by [`Self::apply`] are present.
    ///
    /// # Errors
    /// Returns [`PolicyError::Environment`] for the first difference.
    pub fn check_environment(
        &self,
        variables: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Result<(), PolicyError> {
        let (mut folder, mut registry) = (false, false);
        for (name, value) in variables {
            if !is_gstreamer_setting(&name) {
                continue;
            }
            if name == SYSTEM_PATH && value == self.plugin_folder.as_os_str() {
                folder = true;
            } else if name == REGISTRY && value == self.registry_file.as_os_str() {
                registry = true;
            } else {
                return Err(PolicyError::Environment(
                    name.to_string_lossy().into_owned(),
                ));
            }
        }
        match (folder, registry) {
            (true, true) => Ok(()),
            (false, _) => Err(PolicyError::Environment(SYSTEM_PATH.into())),
            (_, false) => Err(PolicyError::Environment(REGISTRY.into())),
        }
    }

    /// Initializes GStreamer only under this policy and checks the result.
    ///
    /// # Errors
    /// Returns a [`PolicyError`] when the environment differs, a plugin came
    /// from elsewhere, or an element is missing.
    pub fn initialize(&self) -> Result<MediaRuntime, PolicyError> {
        self.check_environment(std::env::vars_os())?;
        gst::init().map_err(|error| PolicyError::Initialization(error.to_string()))?;
        for path in registered_plugin_files() {
            if !is_inside(&path, &self.plugin_folder) {
                return Err(PolicyError::ForeignPlugin(path));
            }
        }
        MicrophoneFormat::installed()
            .map(|microphone| MediaRuntime {
                microphone,
                video: VideoFormat::installed(),
            })
            .map_err(|name| PolicyError::MissingElement(name.to_owned()))
    }
}

/// Proof that GStreamer runs under a [`PluginPolicy`] with a usable format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaRuntime {
    microphone: MicrophoneFormat,
    video: Option<VideoFormat>,
}

impl MediaRuntime {
    /// Format of microphone recordings on this system. On Windows, WebM means
    /// that the system's AAC encoder is missing; the user has to be told
    /// before recording (ADR-0030).
    #[must_use]
    pub const fn microphone_format(self) -> MicrophoneFormat {
        self.microphone
    }

    /// Format of recordings with a picture, or `None` when no video encoder
    /// works on this system. Microphone recordings are then still possible.
    #[must_use]
    pub const fn video_format(self) -> Option<VideoFormat> {
        self.video
    }

    /// Whether the encoder that normally belongs to this system is missing,
    /// so that recordings have the other format.
    #[must_use]
    pub const fn is_fallback(self) -> bool {
        cfg!(windows) && matches!(self.microphone, MicrophoneFormat::WebmOpus)
    }

    /// The same for recordings with a picture.
    #[must_use]
    pub const fn is_video_fallback(self) -> bool {
        cfg!(windows) && matches!(self.video, Some(VideoFormat::Webm))
    }
}

/// Files of all registered plugins; built-in plugins have no file.
fn registered_plugin_files() -> Vec<PathBuf> {
    gst::Registry::get()
        .plugins()
        .iter()
        .filter_map(|plugin| plugin.filename())
        .collect()
}

fn is_gstreamer_setting(name: &OsStr) -> bool {
    // Windows treats variable names as case-insensitive.
    name.to_string_lossy()
        .to_ascii_uppercase()
        .starts_with(PREFIX)
}

fn is_inside(file: &Path, folder: &Path) -> bool {
    match (
        file.parent().and_then(|parent| parent.canonicalize().ok()),
        folder.canonicalize(),
    ) {
        // GStreamer scans subfolders too; they belong to the same owner.
        (Some(parent), Ok(folder)) => parent.starts_with(folder),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const CHILD: &str = "plugin_policy::tests::child_process";

    fn policy() -> PluginPolicy {
        PluginPolicy {
            plugin_folder: "/allowed".into(),
            registry_file: "/private/registry.bin".into(),
        }
    }

    fn variables(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs.iter().map(|(n, v)| (n.into(), v.into())).collect()
    }

    #[test]
    fn only_the_prepared_environment_is_accepted() {
        let good = [
            (SYSTEM_PATH, "/allowed"),
            (REGISTRY, "/private/registry.bin"),
        ];
        let mut with_home = good.to_vec();
        with_home.push(("HOME", "/home/someone"));
        assert_eq!(policy().check_environment(variables(&with_home)), Ok(()));

        for extra in [
            "GST_PLUGIN_PATH",
            "GST_PLUGIN_PATH_1_0",
            "GST_PLUGIN_SCANNER",
            "gst_registry",
        ] {
            let mut bad = good.to_vec();
            bad.push((extra, "/home/someone"));
            assert_eq!(
                policy().check_environment(variables(&bad)),
                Err(PolicyError::Environment(extra.into()))
            );
        }
    }

    #[test]
    fn missing_or_changed_settings_are_refused() {
        for bad in [
            &[][..],
            &[(SYSTEM_PATH, "/allowed")],
            &[(REGISTRY, "/private/registry.bin")],
            &[(SYSTEM_PATH, "/other"), (REGISTRY, "/private/registry.bin")],
            &[(SYSTEM_PATH, "/allowed"), (REGISTRY, "/other")],
        ] {
            assert!(
                policy().check_environment(variables(bad)).is_err(),
                "{bad:?}"
            );
        }
    }

    /// Helper process of the tests below; checks nothing by itself and does
    /// nothing in a normal test run.
    #[test]
    fn child_process() {
        if std::env::var_os("FRAMELET_TEST_CHILD").is_none() {
            return;
        }
        if let Some(folder) = std::env::var_os("FRAMELET_TEST_PLUGIN_FOLDER") {
            let policy = PluginPolicy {
                plugin_folder: folder.into(),
                registry_file: std::env::var_os("FRAMELET_TEST_REGISTRY").unwrap().into(),
            };
            match policy.initialize() {
                Ok(runtime) => println!("policy accepted: {runtime:?}"),
                Err(error) => println!("policy refused: {error}"),
            }
            if policy.check_environment(std::env::vars_os()).is_err() {
                return; // GStreamer was never initialized.
            }
        } else {
            gst::init().unwrap();
        }
        for path in registered_plugin_files() {
            println!("plugin {}", path.display());
        }
    }

    #[test]
    fn only_webm_on_windows_is_a_fallback() {
        let runtime = |microphone| MediaRuntime {
            microphone,
            video: Some(VideoFormat::Webm),
        };
        assert_eq!(
            runtime(MicrophoneFormat::WebmOpus).is_fallback(),
            cfg!(windows)
        );
        assert!(!runtime(MicrophoneFormat::M4a).is_fallback());
    }

    struct Sandbox {
        root: PathBuf,
        planted: PathBuf,
        allowed: PathBuf,
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// A home directory with a planted copy of a real plugin.
    fn sandbox(name: &str) -> Sandbox {
        gst::init().unwrap();
        let registry = gst::Registry::get();
        let file = |plugin: &str| registry.find_plugin(plugin).unwrap().filename().unwrap();
        let root =
            std::env::temp_dir().join(format!("framelet-plugins-{name}-{}", std::process::id()));
        let planted = root.join(".local/share/gstreamer-1.0/plugins");
        let allowed = file("coreelements").parent().unwrap().to_path_buf();
        fs::create_dir_all(&planted).unwrap();
        let source = file("vorbis");
        fs::copy(&source, planted.join(source.file_name().unwrap())).unwrap();
        Sandbox {
            root,
            planted,
            allowed,
        }
    }

    impl Sandbox {
        fn command(&self) -> Command {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", CHILD, "--nocapture"])
                .env("FRAMELET_TEST_CHILD", "1")
                .env("HOME", &self.root)
                .env_remove("XDG_DATA_HOME")
                .env_remove("XDG_CACHE_HOME");
            command
        }

        fn policy(&self) -> PluginPolicy {
            PluginPolicy {
                plugin_folder: self.allowed.clone(),
                registry_file: self.root.join("private-registry.bin"),
            }
        }

        #[cfg(windows)]
        fn guarded_in_new_folder(&self) -> Command {
            fs::create_dir_all(&self.root).unwrap();
            self.guarded()
        }

        fn guarded(&self) -> Command {
            let policy = self.policy();
            let mut command = self.command();
            policy.apply(&mut command);
            command
                .env("FRAMELET_TEST_PLUGIN_FOLDER", &policy.plugin_folder)
                .env("FRAMELET_TEST_REGISTRY", &policy.registry_file);
            command
        }

        // Windows has no per-process setting for the user's plugin folder;
        // `poc/encoder-matrix/plugin_paths.py` covers it there.
        #[cfg(target_os = "linux")]
        fn loads_planted_plugin(&self, output: &str) -> bool {
            output.contains(&*self.planted.to_string_lossy())
        }
    }

    fn output(mut command: Command) -> String {
        let done = command.output().unwrap();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        String::from_utf8_lossy(&done.stdout).into_owned()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_plugin_in_the_home_directory_is_never_registered() {
        let sandbox = sandbox("home");
        // Control: without the policy GStreamer does use the planted file, and
        // writes a plugin cache into the home directory that points to it.
        assert!(sandbox.loads_planted_plugin(&output(sandbox.command())));

        let guarded = output(sandbox.guarded());
        assert!(guarded.contains("policy accepted"), "{guarded}");
        assert!(!sandbox.loads_planted_plugin(&guarded), "{guarded}");
    }

    #[test]
    fn a_plugin_path_added_later_is_refused_before_gstreamer_starts() {
        let sandbox = sandbox("path");
        let mut command = sandbox.guarded();
        command.env("GST_PLUGIN_PATH", &sandbox.planted);
        let refused = output(command);
        assert!(
            refused.contains("policy refused: unexpected GStreamer setting GST_PLUGIN_PATH"),
            "{refused}"
        );
        assert!(
            !sandbox.policy().registry_file.exists(),
            "GStreamer must not have scanned"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_cache_from_an_unguarded_start_does_not_bring_the_plugin_back() {
        let sandbox = sandbox("cache");
        // The cache of an unguarded run, reused as if it were the private one.
        let mut unguarded = sandbox.command();
        unguarded.env(REGISTRY, sandbox.policy().registry_file);
        assert!(sandbox.loads_planted_plugin(&output(unguarded)));
        let guarded = output(sandbox.guarded());
        assert!(guarded.contains("policy accepted"), "{guarded}");
        assert!(!sandbox.loads_planted_plugin(&guarded), "{guarded}");
    }

    #[test]
    fn a_missing_element_is_reported_by_name() {
        let sandbox = sandbox("missing");
        let empty = sandbox.root.join("empty");
        fs::create_dir_all(&empty).unwrap();
        let mut command = sandbox.guarded();
        command
            .env(SYSTEM_PATH, &empty)
            .env("FRAMELET_TEST_PLUGIN_FOLDER", &empty);
        let refused = output(command);
        assert!(
            refused.contains("missing GStreamer element appsrc"),
            "{refused}"
        );
    }

    /// The Windows package ships only the plugins of `plugins.txt`; one that is
    /// missing there is found here and not by the users.
    #[cfg(windows)]
    #[test]
    fn the_plugins_of_the_windows_package_are_enough_for_every_format() {
        let sandbox = sandbox("package");
        let shipped = sandbox.root.join("shipped");
        fs::create_dir_all(&shipped).unwrap();
        for line in include_str!("../../../packaging/windows/plugins.txt").lines() {
            let name = line.split('#').next().unwrap_or_default().trim();
            if !name.is_empty() {
                let file = format!("gst{name}.dll");
                fs::copy(sandbox.allowed.join(&file), shipped.join(&file)).unwrap();
            }
        }
        let guarded = output(
            Sandbox {
                root: sandbox.root.join("run"),
                planted: sandbox.planted.clone(),
                allowed: shipped,
            }
            .guarded_in_new_folder(),
        );
        assert!(
            guarded.contains("microphone: M4a, video: Some(Mp4)"),
            "{guarded}"
        );
    }
}
