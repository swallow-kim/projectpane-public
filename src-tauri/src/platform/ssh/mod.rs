//! Servers over ssh.exe, the OpenSSH client that comes with Windows.
pub mod askpass;
pub mod config;
mod failure;
pub mod installed;
pub mod launch;
mod pipe;
pub mod terminal;
