use crate::config::BuiltinProfiles;
use crate::i18n::t;
use crate::profile::Profile;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum BuiltinSource {
    Shells,
    Wsl,
    VsDevPrompt,
    SerialPorts,
    Containers,
    SshConfig,
    SshProfilesFile,
    ProfileFiles,
    Extensions,
}

impl BuiltinSource {
    pub(crate) const ALL: [Self; 9] = [Self::Shells, Self::Wsl, Self::VsDevPrompt, Self::ProfileFiles, Self::Extensions, Self::SshConfig, Self::SshProfilesFile, Self::SerialPorts, Self::Containers];

    pub fn of(profile: &Profile) -> Option<Self> {
        profile.builtin.then(|| profile.builtin_source.unwrap_or_else(|| Self::from_builtin_id(&profile.id)))
    }

    pub(crate) fn from_builtin_id(id: &str) -> Self {
        match id.split_once(':') {
            Some(("local", rest)) if rest.starts_with("wsl:") => Self::Wsl,
            Some(("local", rest)) if rest.strip_prefix("vs").and_then(|s| s.split_once(':')).is_some_and(|(version, _)| !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit())) => Self::VsDevPrompt,
            Some(("serial", _)) => Self::SerialPorts,
            Some(("container", _)) => Self::Containers,
            Some(("ssh", _)) => Self::SshConfig,
            Some(("file-config", _)) => Self::SshProfilesFile,
            Some(("file", _)) => Self::ProfileFiles,
            Some(("extension", _)) => Self::Extensions,
            _ => Self::Shells,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Shells => "shells",
            Self::Wsl => "wsl",
            Self::VsDevPrompt => "vs-dev-prompt",
            Self::SerialPorts => "serial-ports",
            Self::Containers => "containers",
            Self::SshConfig => "ssh-config",
            Self::SshProfilesFile => "ssh-profiles-file",
            Self::ProfileFiles => "profile-files",
            Self::Extensions => "extensions",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Shells => t("Shells"),
            Self::Wsl => t("WSL"),
            Self::VsDevPrompt => t("VS Developer Prompt"),
            Self::SerialPorts => t("Serial ports"),
            Self::Containers => t("Containers"),
            Self::SshConfig => t("Hosts from ~/.ssh/config"),
            Self::SshProfilesFile => t("ssh-profiles.yaml"),
            Self::ProfileFiles => t("Profile files"),
            Self::Extensions => t("Extensions"),
        }
    }

    pub(crate) fn set_enabled(self, config: &mut BuiltinProfiles, enabled: bool) {
        let field = match self {
            Self::Shells => &mut config.shells,
            Self::Wsl => &mut config.wsl,
            Self::VsDevPrompt => &mut config.vs_dev_prompt,
            Self::SerialPorts => &mut config.serial_ports,
            Self::Containers => &mut config.containers,
            Self::SshConfig => &mut config.ssh_config,
            Self::SshProfilesFile => &mut config.ssh_profiles_file,
            Self::ProfileFiles => &mut config.profile_files,
            Self::Extensions => &mut config.extensions,
        };
        *field = enabled;
    }

    pub(crate) fn enabled(self, config: &BuiltinProfiles) -> bool {
        match self {
            Self::Shells => config.shells,
            Self::Wsl => config.wsl,
            Self::VsDevPrompt => config.vs_dev_prompt,
            Self::SerialPorts => config.serial_ports,
            Self::Containers => config.containers,
            Self::SshConfig => config.ssh_config,
            Self::SshProfilesFile => config.ssh_profiles_file,
            Self::ProfileFiles => config.profile_files,
            Self::Extensions => config.extensions,
        }
    }
}

#[cfg(test)]
#[path = "../test/builtin_sources.rs"]
mod tests;
