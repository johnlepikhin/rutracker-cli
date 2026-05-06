//! `rutracker-cli decode-magnet <uri>` — parse a magnet URI offline.

use anyhow::{Result, anyhow};
use serde::Serialize;

use crate::cli::{DecodeMagnetArgs, OutputFormat};
use crate::config::Config;

#[derive(Debug, Serialize)]
struct Decoded {
    info_hash: Option<String>,
    display_name: Option<String>,
    trackers: Vec<String>,
    /// Any other `xt`/`x.pe`/etc. parameters we don't pull out explicitly.
    other: Vec<(String, String)>,
}

pub fn run(args: DecodeMagnetArgs, cfg: &Config) -> Result<()> {
    let decoded = parse(&args.uri)?;
    match cfg.output {
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(&decoded)?);
        }
        // CSV/TSV are search-table formats; for a single-record decode fall
        // back to plain key:value lines so piping to a spreadsheet still
        // yields something readable.
        OutputFormat::Text | OutputFormat::Csv | OutputFormat::Tsv => {
            if let Some(h) = &decoded.info_hash {
                println!("info_hash: {h}");
            }
            if let Some(n) = &decoded.display_name {
                println!("name:      {n}");
            }
            for (i, t) in decoded.trackers.iter().enumerate() {
                println!("tracker {}: {t}", i + 1);
            }
            for (k, v) in &decoded.other {
                println!("{k}: {v}");
            }
        }
    }
    Ok(())
}

fn parse(uri: &str) -> Result<Decoded> {
    let body = uri
        .strip_prefix("magnet:?")
        .ok_or_else(|| anyhow!("not a magnet URI (expected `magnet:?...`)"))?;

    let mut info_hash = None;
    let mut display_name = None;
    let mut trackers = Vec::new();
    let mut other = Vec::new();

    for pair in body.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some(kv) => kv,
            None => (pair, ""),
        };
        let value = percent_decode(v);
        match k {
            "xt" => {
                if let Some(rest) = value.strip_prefix("urn:btih:") {
                    info_hash = Some(rest.to_lowercase());
                } else {
                    other.push(("xt".to_string(), value));
                }
            }
            "dn" => display_name = Some(value),
            "tr" => trackers.push(value),
            _ => other.push((k.to_string(), value)),
        }
    }

    Ok(Decoded {
        info_hash,
        display_name,
        trackers,
        other,
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let Ok(byte) = u8::from_str_radix(
                    std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("00"),
                    16,
                ) {
                    out.push(byte);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_magnet() {
        let m = "magnet:?xt=urn:btih:FFFA78F03B0A053CBC88381A05050FE65C7B02C7&dn=Some+Title&tr=http%3A%2F%2Fbt.example.org%2Fann";
        let d = parse(m).unwrap();
        assert_eq!(
            d.info_hash.as_deref(),
            Some("fffa78f03b0a053cbc88381a05050fe65c7b02c7")
        );
        assert_eq!(d.display_name.as_deref(), Some("Some Title"));
        assert_eq!(d.trackers, vec!["http://bt.example.org/ann".to_string()]);
    }

    #[test]
    fn rejects_non_magnet() {
        assert!(parse("https://example.org/foo").is_err());
    }

    #[test]
    fn unknown_parameter_kept() {
        let m = "magnet:?xt=urn:btih:abc&xs=https%3A%2F%2Fa.example";
        let d = parse(m).unwrap();
        assert_eq!(d.other.len(), 1);
        assert_eq!(d.other[0].0, "xs");
        assert_eq!(d.other[0].1, "https://a.example");
    }
}
