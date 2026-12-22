use crate::app::{App, Effect};
use crate::config::Config;
use crate::i18n::t;
use crate::keymap::Action;
use crate::overlay::{OverlayKind, Pick, PickAction, CLEAR_RECENT, MANAGE};
use crate::profile::{Profile, ProfileKind};

type Badge = (std::borrow::Cow<'static, str>, u32);
pub(crate) type BadgeCache = std::cell::RefCell<std::collections::HashMap<usize, Badge>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Role { Saved, Recent, Quick, System, Group, Manage, Clear, More }

impl Role {
    fn id(self, value: &str) -> Option<&str> {
        match self {
            Self::Saved => Some(value),
            Self::Recent => value.strip_prefix(RECENT),
            _ => None,
        }
    }
}

impl Pick {
    pub(crate) fn profile_id(&self) -> Option<&str> {
        let PickAction::Profile(role) = self.action else { return None };
        role.id(&self.value)
    }
}

pub(crate) const SYSTEM_SHELL: &str = "system-shell:";
pub const RECENT: &str = "recent:";
pub(crate) const MORE_PROFILES: &str = "more-profiles:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProfileSection {
    Own,
    BuiltIn,
    SshConfig,
    SshFile,
    SerialPorts,
    Containers,
    Ssh,
    Telnet,
    Tcp,
    Serial,
    Local,
}

impl ProfileSection {
    const ALL: [Self; 11] = [Self::Own, Self::BuiltIn, Self::SshConfig, Self::SshFile, Self::SerialPorts, Self::Containers, Self::Ssh, Self::Telnet, Self::Tcp, Self::Serial, Self::Local];

    pub fn id(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::BuiltIn => "built-in",
            Self::SshConfig => "ssh-config",
            Self::SshFile => "ssh-file",
            Self::SerialPorts => "serial-ports",
            Self::Containers => "containers",
            Self::Ssh => "ssh",
            Self::Telnet => "telnet",
            Self::Tcp => "tcp",
            Self::Serial => "serial",
            Self::Local => "local",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|section| section.id() == id)
    }

    pub(crate) fn source_label(self) -> &'static str {
        match self {
            Self::Own => "My profiles",
            Self::BuiltIn => "Built-in",
            Self::SshConfig => "From ~/.ssh/config",
            Self::SshFile => "From ssh-profiles.yaml",
            Self::SerialPorts => "Serial ports",
            Self::Containers => "Containers",
            Self::Serial => "Serial profiles",
            Self::Ssh => "SSH",
            Self::Telnet => "Telnet",
            Self::Tcp => "TCP",
            Self::Local => "Local shells",
        }
    }

    pub(crate) fn matches_quick(self, target: &crate::quick_connect::QuickTarget) -> bool {
        use crate::quick_connect::QuickTarget;
        match self {
            Self::Ssh => matches!(target, QuickTarget::Ssh(_)),
            Self::Serial => matches!(target, QuickTarget::Serial { .. }),
            Self::Tcp => matches!(target, QuickTarget::Socket(a) if a.protocol == aster_proto::address::Protocol::Raw),
            Self::Telnet => matches!(target, QuickTarget::Socket(a) if a.protocol == aster_proto::address::Protocol::Telnet),
            Self::Local => false,
            _ => true,
        }
    }

    fn of(p: &Profile) -> Self {
        use crate::builtin_sources::BuiltinSource;
        match BuiltinSource::of(p) {
            None => Self::Own,
            Some(BuiltinSource::SshConfig) => Self::SshConfig,
            Some(BuiltinSource::SshProfilesFile) => Self::SshFile,
            Some(BuiltinSource::Containers) => Self::Containers,
            Some(BuiltinSource::SerialPorts) => Self::SerialPorts,
            Some(_) => Self::BuiltIn,
        }
    }

    fn rank(self) -> u32 {
        match self {
            Self::Own => 2,
            Self::BuiltIn => 4,
            Self::SshConfig => 5,
            Self::SshFile => 5,
            Self::SerialPorts => 6,
            Self::Containers => 8,
            Self::Ssh | Self::Telnet | Self::Tcp | Self::Serial | Self::Local => 7,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ProfileFilter<'a> {
    All,
    TabMenu,
    SinglePane,
    Section(ProfileSection),
    Group(&'a str),
}

impl ProfileFilter<'_> {
    fn includes(self, p: &Profile, config: &Config) -> bool {
        match self {
            Self::All | Self::TabMenu => true,
            Self::SinglePane => p.layout.is_none(),
            Self::Section(ProfileSection::Local) => p.is_local(),
            Self::Section(ProfileSection::Ssh) => p.kind() == ProfileKind::Ssh,
            Self::Section(ProfileSection::Serial) => p.kind() == ProfileKind::Serial,
            Self::Section(section @ (ProfileSection::Tcp | ProfileSection::Telnet)) => {
                let protocol = if section == ProfileSection::Tcp { aster_proto::address::Protocol::Raw } else { aster_proto::address::Protocol::Telnet };
                p.socket.as_deref().filter(|_| p.kind() == ProfileKind::Socket).and_then(|s| aster_proto::address::parse(s).ok()).is_some_and(|a| a.protocol == protocol)
            }
            Self::Section(section) => ProfileSection::of(p) == section,
            Self::Group(id) => p.group.as_deref().is_some_and(|name| {
                crate::profile::group_chain(name.trim(), config).iter().any(|group| group.id == id)
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProfileAction {
    pub action: Action,
    pub name: Option<String>,
}

pub fn badge(p: &Profile) -> (std::borrow::Cow<'static, str>, u32) {
    let fallback = match p.kind() {
        ProfileKind::Ssh => ("SSH", 0x2F8F83),
        ProfileKind::Serial => ("COM", 0x8A6D3B),
        ProfileKind::Socket if p.socket.as_deref().is_some_and(|s| s.starts_with("tcp:")) => ("TCP", 0x5A6B7D),
        ProfileKind::Socket => ("TN", 0x5A6B7D),
        ProfileKind::Layout | ProfileKind::Local => ("$", 0x3C7A3C),
    };
    let (text, color) = match p.icon.as_deref() {
        Some("powershell") => ("PS", 0x2671BE),
        Some("cmd") => ("C:", 0x4D4D4D),
        Some("linux") => ("WSL", 0xE95420),
        Some("git") => ("Git", 0xF05032),
        Some("cygwin") => ("Cy", 0x4B8B3B),
        Some("msys2") => ("M2", 0x7B4FA0),
        Some("vs") => ("VS", 0x68217A),
        Some("ssh") => ("SSH", 0x2F8F83),
        Some(icon) if !icon.is_empty() => return (std::borrow::Cow::Owned(icon.to_owned()), tint(p, fallback.1)),
        _ if p.layout.is_some() => ("▦", 0x5A6B7D),
        _ => fallback,
    };
    (std::borrow::Cow::Borrowed(text), tint(p, color))
}

fn tint(p: &Profile, color: u32) -> u32 {
    p.color.as_deref().and_then(aster_vt::schemes::parse_hex).map(|c| u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)).unwrap_or(color)
}

pub fn detail(p: &Profile) -> String {
    if ProfileSection::of(p) == ProfileSection::Containers {
        return p.id.rsplit(':').next().unwrap_or_default().into();
    }
    if p.layout.is_some() {
        return t("Layout").to_owned();
    }
    p.ssh.clone().or_else(|| p.serial.clone()).or_else(|| p.socket.clone()).unwrap_or_else(|| p.command.clone())
}

fn group_of(p: &Profile, paths: &mut crate::group_index::Paths) -> (u32, String) {
    if let Some(group) = crate::group_index::assigned(p.group.as_deref()) {
        return (3, paths.name(group));
    }
    let section = ProfileSection::of(p);
    (section.rank(), t(section.source_label()).to_owned())
}

fn pick(p: &Profile, group: String, rank: u32, value: String) -> Pick {
    let (badge, tint) = badge(p);
    Pick { action: PickAction::Profile(Role::Saved), label: p.name.clone(), hint: detail(p), value, group, rank, badge: badge.into_owned(), tint: Some(tint), ..Pick::default() }
}

pub(crate) fn explicit_default<'a>(profiles: &'a [Profile], key: &str) -> Option<&'a Profile> {
    if key.is_empty() { return None; }
    profiles.iter().find(|p| p.id == key).or_else(|| profiles.iter().find(|p| p.name == key))
}

impl App {
    pub(crate) fn profile_badge(&self, index: usize) -> Badge {
        self.profile_badges.borrow_mut().entry(index).or_insert_with(|| {
            badge(&crate::profile::effective(&self.profiles[index], &self.config))
        }).clone()
    }

    pub(crate) fn profile_actions(&self) -> Vec<ProfileAction> {
        let sections = ProfileSection::ALL.into_iter().map(|section| ProfileAction { action: Action::SelectProfileSection(section), name: None });
        let mut paths = crate::group_index::Paths::new(&self.config.groups);
        let groups = self.config.groups.iter().filter(|g| !g.id.is_empty()).flat_map(|g| {
            let name = Some(paths.name(&g.name));
            [ProfileAction { action: Action::SelectProfileGroup(g.id.clone()), name: name.clone() }, ProfileAction { action: Action::OpenProfileGroup(g.id.clone()), name }]
        });
        let profiles = self.profiles.iter().filter(|p| !p.id.is_empty() && !self.config.profile_hidden(p)).map(|p| ProfileAction {
            action: Action::OpenProfile(p.id.clone()), name: Some(p.name.clone()),
        });
        sections.chain(groups).chain(profiles).collect()
    }

    pub(crate) fn open_profile_by_id(&mut self, id: &str) {
        if let Some(p) = self.profiles.iter().find(|p| p.id == id).cloned() {
            self.note_recent(id);
            self.open_tab(p);
        }
    }

    pub(crate) fn selected_profile(&self, role: Role, value: &str) -> Option<Profile> {
        if role == Role::System { return self.system_shell().cloned(); }
        if role == Role::Quick {
            let text = value.strip_prefix(crate::overlay::QUICK)?;
            return crate::quick_connect::QuickTarget::parse(text, None, self.quick_ssh().is_some())?.0.profile(self.quick_ssh());
        }
        let id = role.id(value)?;
        self.profiles.iter().find(|p| p.id == id).cloned()
    }

    pub(crate) fn choose_profile_row(&mut self, kind: OverlayKind, role: Role, value: &str) {
        self.overlay = None;
        self.dirty = true;
        if let OverlayKind::PaneProfile(pane) = kind {
            if let Some(id) = role.id(value) { self.request_pane_profile(pane, id.to_owned()); }
            return;
        }
        match role {
            Role::Saved | Role::Recent => {
                if let Some(id) = role.id(value) { self.open_profile_by_id(id); }
            }
            Role::Quick | Role::System => {
                if let Some(profile) = self.selected_profile(role, value) { self.open_tab(profile); }
            }
            Role::Group => {
                if let Some(key) = value.strip_prefix(crate::profile_group::OPEN) { self.request_profile_group(key); }
            }
            Role::Manage => self.run(Action::ManageProfiles),
            Role::Clear => self.run(Action::ClearRecentProfiles),
            Role::More => self.open_overlay(OverlayKind::Profiles),
        }
    }

    pub(crate) fn refresh_profile_choices(&mut self) {
        let Some(overlay) = &self.overlay else { return };
        let items = match overlay.kind {
            OverlayKind::Profiles => {
                let filter = overlay.profile_group.as_deref().map(ProfileFilter::Group)
                    .or_else(|| overlay.profile_section.map(ProfileFilter::Section)).unwrap_or(ProfileFilter::All);
                self.filtered_profile_picks(filter)
            }
            OverlayKind::TabProfiles => self.filtered_profile_picks(ProfileFilter::TabMenu),
            OverlayKind::PaneProfile(_) => self.filtered_profile_picks(ProfileFilter::SinglePane),
            OverlayKind::WorkspaceProfile => self.workspace_profile_picks(),
            OverlayKind::Commands => return self.refresh_dynamic_commands(),
            _ => return,
        };
        let selected = overlay.selected_pick().filter(|p| overlay.shown.len() != 1 || p.action != PickAction::Profile(Role::Quick))
            .map(|p| (p.action.clone(), p.value.clone()));
        let overlay = self.overlay.as_mut().unwrap();
        overlay.replace_results(items);
        if let Some(at) = overlay.shown.iter().position(|(i, _)| selected.as_ref().is_some_and(|(action, value)| &overlay.items[*i].action == action && &overlay.items[*i].value == value)) { overlay.select(at); }
    }

    pub(crate) fn profile_picks(&self) -> Vec<Pick> {
        self.filtered_profile_picks(ProfileFilter::All)
    }

    pub(crate) fn filtered_profile_picks(&self, filter: ProfileFilter<'_>) -> Vec<Pick> {
        let visible = |p: &Profile| self.config.profile_in_picker(p) && filter.includes(p, &self.config);
        if matches!(filter, ProfileFilter::TabMenu) && !self.config.picker.new_tab_menu.is_empty() {
            return self.custom_tab_menu(&visible);
        }
        let mut picks = Vec::new();
        let recent: Vec<&Profile> = self.recent.iter().filter_map(|id| self.profiles.iter().find(|p| &p.id == id && visible(p))).take(self.config.terminal.recent_profiles).collect();
        for p in &recent {
            picks.push(Pick { action: PickAction::Profile(Role::Recent), ..pick(&crate::profile::effective(p, &self.config), t("Recent").to_owned(), 1, format!("{RECENT}{}", p.id)) });
        }
        if !recent.is_empty() && matches!(filter, ProfileFilter::All) {
            picks.push(Pick { label: t("Clear recent profiles").to_owned(), action: PickAction::Profile(Role::Clear), value: CLEAR_RECENT.into(), group: t("Recent").to_owned(), rank: 1, badge: "\u{00D7}".into(), ..Pick::default() });
        }
        let mut paths = crate::group_index::Paths::new(&self.config.groups);
        let mut rest: Vec<(u32, String, Pick)> = self
            .profiles
            .iter()
            .filter(|p| visible(p))
            .map(|p| {
                let (rank, group) = self.extension_profile_group(&p.id).map_or_else(|| group_of(p, &mut paths), |group| (7, group.to_owned()));
                let key = if rank == 3 { group.to_lowercase() } else { String::new() };
                (rank, key, pick(&crate::profile::effective(p, &self.config), group, rank, p.id.clone()))
            })
            .collect();
        if !matches!(filter, ProfileFilter::SinglePane) {
            if let Some(shell) = self.system_shell().filter(|p| visible(p)) {
                let group = t("Built-in").to_owned();
                let (badge, tint) = badge(shell);
                rest.insert(0, (4, String::new(), Pick { action: PickAction::Profile(Role::System), value: SYSTEM_SHELL.into(), label: t("Default shell").into(), group, rank: 4, badge: badge.into_owned(), tint: Some(tint), ..Default::default() }));
            }
        }
        rest.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut rows = rest.into_iter().peekable();
        while let Some((rank, _, row)) = rows.next() {
            let last = rank == 3 && rows.peek().is_none_or(|(_, _, next)| next.group != row.group);
            let multiple = picks.last().is_some_and(|p| p.group == row.group);
            let action = if last && multiple && !matches!(filter, ProfileFilter::SinglePane | ProfileFilter::Section(_)) {
                self.profile_group_key(&row.value).map(|key| Pick {
                    label: t("Open all").into(), group: row.group.clone(), rank, action: PickAction::Profile(Role::Group), value: format!("{}{key}", crate::profile_group::OPEN), ..Pick::default()
                })
            } else { None };
            picks.push(row);
            picks.extend(action);
        }
        if matches!(filter, ProfileFilter::All) {
            picks.push(Pick { label: t("Manage profiles").to_owned(), action: PickAction::Profile(Role::Manage), value: MANAGE.into(), rank: 9, badge: "\u{2699}".into(), ..Pick::default() });
        }
        self.mark_default_profile(&mut picks);
        picks
    }

    fn mark_default_profile(&self, picks: &mut [Pick]) {
        if let Some(profile) = self.default_profile_ref() {
            for pick in picks {
                pick.default_profile = pick.profile_id() == Some(profile.id.as_str());
            }
        }
    }

    fn custom_tab_menu(&self, visible: &dyn Fn(&Profile) -> bool) -> Vec<Pick> {
        let mut picks: Vec<Pick> = Vec::new();
        for entry in &self.config.picker.new_tab_menu {
            let chosen: Vec<&Profile> = match entry.strip_prefix("group:") {
                Some(group) => self.profiles.iter().filter(|p| visible(p) && p.group.as_deref().is_some_and(|g| g.eq_ignore_ascii_case(group.trim()))).collect(),
                None => self.profiles.iter().find(|p| visible(p) && p.id == *entry)
                    .or_else(|| self.profiles.iter().find(|p| visible(p) && p.name.eq_ignore_ascii_case(entry.trim()))).into_iter().collect(),
            };
            let group = entry.strip_prefix("group:").map(str::trim).unwrap_or_default().to_owned();
            for profile in chosen {
                if !picks.iter().any(|pick| pick.value == profile.id) {
                    picks.push(pick(&crate::profile::effective(profile, &self.config), group.clone(), 1, profile.id.clone()));
                }
            }
        }
        self.mark_default_profile(&mut picks);
        picks.push(Pick { label: t("More profiles…").to_owned(), action: PickAction::Profile(Role::More), value: MORE_PROFILES.into(), rank: 9, ..Pick::default() });
        picks
    }

    pub(crate) fn profile_edit_address(&self, id: &str, provider: Option<crate::quick_connect::Provider>) -> Option<String> {
        let profile = crate::profile::effective(self.profiles.iter().find(|p| p.id == id)?, &self.config);
        if let Some(ssh) = profile.ssh {
            return Some(if provider == Some(crate::quick_connect::Provider::Ssh) { ssh } else { format!("ssh://{ssh}") });
        }
        if let Some(spec) = profile.serial {
            return Some(format!("serial:{spec}"));
        }
        profile.socket.map(|address| aster_proto::address::parse(&address).map_or(address, |parsed| parsed.display()))
    }

    pub(crate) fn note_recent(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
        self.recent.insert(0, id.to_owned());
        self.recent.truncate(self.config.terminal.recent_profiles.max(1).saturating_mul(3));
        self.effects.push(Effect::RecentProfiles(self.recent.clone()));
    }

    pub fn set_recent(&mut self, recent: Vec<String>) {
        if self.tabs.is_empty() && self.recent != recent {
            self.start_selected = 0;
            self.dirty = true;
        }
        self.recent = recent;
    }

    pub(crate) fn clear_recent(&mut self) {
        self.recent.clear();
        self.effects.push(Effect::RecentProfiles(Vec::new()));
    }
}

#[cfg(test)]
#[path = "../test/picker.rs"]
mod tests;
