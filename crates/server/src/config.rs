//! Settings read from environment variables, so the same binary serves a desktop and a homelab.

use anyhow::{bail, Context, Result};
use std::net::SocketAddr;
use std::path::PathBuf;

const DEFAULT_ADDRESS: &str = "127.0.0.1:8765";
const DEFAULT_DATA_DIR: &str = "data";
const MIN_PASSWORD_LENGTH: usize = 8;

#[derive(Debug)]
pub struct Config {
    pub address: SocketAddr,
    pub data_dir: PathBuf,
    pub password: Option<String>,
    /// Domain names the app answers to, besides `localhost` and plain IP addresses.
    pub allowed_hosts: Vec<String>,
    pub check_updates: bool,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let read = |name: &str| lookup(name).filter(|value| !value.trim().is_empty());

        let address: SocketAddr = read("STREAM4FUN_ADDR")
            .unwrap_or_else(|| DEFAULT_ADDRESS.to_string())
            .trim()
            .parse()
            .context("STREAM4FUN_ADDR deve ter o formato IP:PORTA, ex.: 0.0.0.0:8765")?;
        let password = read("STREAM4FUN_PASSWORD");

        if let Some(password) = &password {
            if password.chars().count() < MIN_PASSWORD_LENGTH {
                bail!("STREAM4FUN_PASSWORD precisa ter pelo menos {MIN_PASSWORD_LENGTH} caracteres");
            }
        }
        if !address.ip().is_loopback() && password.is_none() {
            bail!("defina STREAM4FUN_PASSWORD para abrir o app na rede ({address})");
        }

        let allowed_hosts = read("STREAM4FUN_ALLOWED_HOSTS")
            .unwrap_or_default()
            .split(',')
            .map(|host| host.trim().to_ascii_lowercase())
            .filter(|host| !host.is_empty())
            .collect();
        let data_dir = read("STREAM4FUN_DATA_DIR").unwrap_or_else(|| DEFAULT_DATA_DIR.to_string());
        let check_updates = read("STREAM4FUN_UPDATE_CHECK").as_deref() != Some("off");
        Ok(Self { address, data_dir: data_dir.into(), password, allowed_hosts, check_updates })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(pairs: &[(&str, &str)]) -> Result<Config> {
        Config::from_lookup(|name| {
            pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string())
        })
    }

    #[test]
    fn stays_private_by_default() {
        let config = config(&[]).unwrap();
        assert!(config.address.ip().is_loopback());
        assert!(config.password.is_none());
        assert!(config.check_updates);
    }

    #[test]
    fn refuses_to_open_to_the_network_without_a_password() {
        let open = ("STREAM4FUN_ADDR", "0.0.0.0:8765");
        assert!(config(&[open]).is_err());
        assert!(config(&[open, ("STREAM4FUN_PASSWORD", "curta")]).is_err());
        assert!(config(&[open, ("STREAM4FUN_PASSWORD", "senha-longa")]).is_ok());
    }

    #[test]
    fn reads_allowed_hosts() {
        let config = config(&[("STREAM4FUN_ALLOWED_HOSTS", "Filmes.local, stream.exemplo.com,")]);
        assert_eq!(config.unwrap().allowed_hosts, ["filmes.local", "stream.exemplo.com"]);
    }
}
