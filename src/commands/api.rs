//! `rutracker-cli {peers,hash,topic-id,info}` — official api-v1 calls.

use std::collections::BTreeMap;
use std::io::{self, Write};

use anyhow::Result;

use crate::cli::{BatchHashArgs, BatchTopicArgs};
use crate::client;
use crate::config::Config;
use crate::output::{
    PeerStatsOut, TopicDataOut, render_hashes, render_peers, render_topic_data, render_topic_ids,
};

pub async fn run_peers(args: BatchTopicArgs, cfg: &Config) -> Result<()> {
    let client = client::build(cfg)?;
    let api = client::api_v1(&client, cfg)?;
    let raw = api.get_peer_stats(&args.ids).await?;
    let map: BTreeMap<_, _> = raw.iter().map(|(k, v)| (*k, PeerStatsOut::from(v))).collect();

    let stdout = io::stdout();
    let mut handle = stdout.lock();
    render_peers(&args.ids, &map, cfg.output, &mut handle)?;
    handle.flush()?;
    Ok(())
}

pub async fn run_hash(args: BatchTopicArgs, cfg: &Config) -> Result<()> {
    let client = client::build(cfg)?;
    let api = client::api_v1(&client, cfg)?;
    let raw = api.get_tor_hash(&args.ids).await?;
    let map: BTreeMap<_, _> = raw.into_iter().collect();

    let stdout = io::stdout();
    let mut handle = stdout.lock();
    render_hashes(&args.ids, &map, cfg.output, &mut handle)?;
    handle.flush()?;
    Ok(())
}

pub async fn run_topic_id(args: BatchHashArgs, cfg: &Config) -> Result<()> {
    let client = client::build(cfg)?;
    let api = client::api_v1(&client, cfg)?;
    let map = api.get_topic_id(&args.hashes).await?;

    let stdout = io::stdout();
    let mut handle = stdout.lock();
    render_topic_ids(&args.hashes, &map, cfg.output, &mut handle)?;
    handle.flush()?;
    Ok(())
}

pub async fn run_info(args: BatchTopicArgs, cfg: &Config) -> Result<()> {
    let client = client::build(cfg)?;
    let api = client::api_v1(&client, cfg)?;
    let raw = api.get_tor_topic_data(&args.ids).await?;
    let map: BTreeMap<_, _> = raw
        .iter()
        .map(|(k, v)| (*k, TopicDataOut::from(v)))
        .collect();

    let stdout = io::stdout();
    let mut handle = stdout.lock();
    render_topic_data(&args.ids, &map, cfg.output, &mut handle)?;
    handle.flush()?;
    Ok(())
}
