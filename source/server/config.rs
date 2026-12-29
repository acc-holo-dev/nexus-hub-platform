use std::{env, fs, io::ErrorKind, net::SocketAddr};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

const DEFAULTS: &str = include_str!("../config/default.toml");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub listen: SocketAddr,
    pub secure_cookies: bool,
    pub database_connections: u32,
    pub password_workers: usize,
}

impl Settings {
    pub fn load() -> Result<Self> {
        let mut defaults = toml::from_str::<toml::Table>(DEFAULTS)?;
        match fs::read_to_string("config/local.toml") {
            Ok(raw) => defaults.extend(
                toml::from_str::<toml::Table>(&raw).context("config/local.toml is invalid")?,
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("cannot read config/local.toml"),
        }
        let settings: Self = toml::Value::Table(defaults)
            .try_into()
            .context("invalid settings")?;
        ensure!(
            (1..=64).contains(&settings.database_connections),
            "database_connections must be 1..=64"
        );
        ensure!(
            (1..=16).contains(&settings.password_workers),
            "password_workers must be 1..=16"
        );
        Ok(settings)
    }
}

pub fn database_url() -> Result<String> {
    if let Some(value) = env::var_os("DATABASE_URL") {
        let value = value
            .into_string()
            .map_err(|_| anyhow::anyhow!("DATABASE_URL must be UTF-8"))?;
        ensure!(!value.trim().is_empty(), "DATABASE_URL is empty");
        return Ok(value);
    }

    let entries = dotenvy::from_path_iter("config/local.env")
        .map_err(|_| anyhow::anyhow!("set DATABASE_URL or provide config/local.env"))?;
    for entry in entries {
        let (key, value) = entry.map_err(|_| anyhow::anyhow!("config/local.env is invalid"))?;
        if key == "DATABASE_URL" && !value.trim().is_empty() {
            return Ok(value);
        }
    }
    anyhow::bail!("DATABASE_URL is missing in config/local.env")
}
