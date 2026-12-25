mod algorithms;
mod file_work;
pub mod edit_copies;
pub use algorithms::catalog as algorithm_catalog;
pub mod client;
mod client_forwards;
mod incoming;
mod output;
mod remote_shell;
mod route;
pub mod config;
pub mod console;
pub mod destination;
pub mod secrets;
pub mod sftp;
mod sftp_dirs;
mod sftp_reads;
mod sftp_edits;
mod sftp_publish;
mod sftp_writes;
mod sftp_transfer;
pub mod download_target;
pub mod sftp_tree;
pub mod socks;
pub mod forward;
mod proxy;
mod host_name_hash;
mod known_hosts;
pub(crate) mod x11;

#[cfg(test)]
#[path = "../test/server.rs"]
mod test_server;
