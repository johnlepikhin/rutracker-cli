//! `rutracker-cli topic` — fetch and render full topic-page metadata.

use std::io::{self, Write};

use anyhow::Result;

use crate::cli::TopicArgs;
use crate::client;
use crate::config::Config;
use crate::output::{TopicOut, render_topic};

pub async fn run(args: TopicArgs, cfg: &Config) -> Result<()> {
    let client = client::build(cfg)?;
    let topic = client.get_topic(args.id).await?;
    let out: TopicOut = (&topic).into();

    let stdout = io::stdout();
    let mut handle = stdout.lock();
    render_topic(&out, cfg.output, &mut handle)?;
    handle.flush()?;
    Ok(())
}
