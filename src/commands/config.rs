//! `rutracker-cli config {show,path,init}`.

use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use serde::Serialize;

use crate::atomic;
use crate::cli::{ConfigCommand, ConfigInitArgs};
use crate::config::{AuthConfig, Config, default_config_path};

pub fn run(cmd: ConfigCommand, cfg: &Config, path: Option<&Path>) -> Result<()> {
    match cmd {
        ConfigCommand::Show => {
            let mut redacted = cfg.clone();
            if redacted.auth.password.is_some() {
                redacted.auth.password = Some("<redacted>".to_string());
            }
            let yaml = serde_yaml::to_string(&redacted).context("failed to serialize config")?;
            print!("{yaml}");
            Ok(())
        }
        ConfigCommand::Path => {
            let p = path.map(Path::to_path_buf).unwrap_or_else(default_config_path);
            println!("{}", p.display());
            Ok(())
        }
        ConfigCommand::Init(args) => init(args, path),
    }
}

fn init(args: ConfigInitArgs, path: Option<&Path>) -> Result<()> {
    let target = path.map(Path::to_path_buf).unwrap_or_else(default_config_path);

    if target.exists() && !args.force {
        return Err(anyhow!(
            "{} already exists; pass --force to overwrite",
            target.display()
        ));
    }

    let username = match args.username {
        Some(u) => u,
        None => prompt_line("rutracker username: ")?,
    };
    if username.trim().is_empty() {
        return Err(anyhow!("username cannot be empty"));
    }

    let password = if args.password_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut buf)
            .context("failed to read password from stdin")?;
        buf.trim_end_matches(['\r', '\n']).to_string()
    } else {
        rpassword::prompt_password("rutracker password: ")
            .context("failed to read password")?
    };
    if password.is_empty() {
        return Err(anyhow!("password cannot be empty"));
    }

    write_config(&target, &username, &password)?;
    eprintln!("wrote config to {} (mode 600)", target.display());
    Ok(())
}

#[derive(Serialize)]
struct InitFile<'a> {
    auth: &'a AuthConfig,
}

fn write_config(target: &Path, username: &str, password: &str) -> Result<()> {
    let payload = InitFile {
        auth: &AuthConfig {
            username: Some(username.to_owned()),
            password: Some(password.to_owned()),
        },
    };
    let yaml = serde_yaml::to_string(&payload).context("failed to serialize config")?;
    atomic::write_secret(target, yaml.as_bytes())
}

fn prompt_line(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .context("failed to read line")?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}
