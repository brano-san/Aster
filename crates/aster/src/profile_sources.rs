use aster_core::{config::SshClient, profile::Profile, quick_connect::ssh_command};

#[derive(Default)]
pub struct Sources {
    pub shells: Vec<Profile>,
    pub system_ssh: Option<String>,
    pub ssh: Vec<Profile>,
    pub serial: Vec<Profile>,
    pub files: Vec<Profile>,
    pub containers: Vec<Profile>,
    revision: u64,
}

impl Sources {
    pub fn new(shells: Vec<Profile>, system_ssh: Option<String>) -> Self {
        Self { shells, system_ssh, ..Self::default() }
    }

    pub fn profiles(&self) -> Vec<Profile> {
        [&self.shells, &self.ssh, &self.serial, &self.files, &self.containers].into_iter().flatten().cloned().collect()
    }

    pub fn switch(&mut self, client: SshClient) -> Option<(u64, String)> {
        self.revision = self.revision.wrapping_add(1);
        let Some(command) = ssh_command(self.system_ssh.as_deref(), client) else {
            self.ssh.clear();
            return None;
        };
        Some((self.revision, command.to_owned()))
    }

    pub fn accept(&mut self, revision: u64, rows: Vec<Profile>) -> bool {
        if revision != self.revision { return false; }
        self.ssh = rows;
        true
    }
}

#[cfg(test)]
#[path = "../test/profile_sources.rs"]
mod tests;
