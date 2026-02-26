use anyhow::Context;
use chrono::prelude::*;
use log::info;
use std::{
    fs,
    io::{BufRead, BufReader},
};
use tokio::fs as tokio_fs;

mod cloudflare;

const OUTPUT_DIR: &str = ".output";
const MAX: usize = 1000;

async fn run() -> anyhow::Result<()> {
    let now: DateTime<Local> = Local::now();
    let name = format!("280blocker_domain_{:04}{:02}.txt", now.year(), now.month());
    let path = format!("{}/{}", OUTPUT_DIR, name);

    info!("Preparing output directory...");
    prep().await?;

    info!("Downloading domain list: {}", name);
    download(&name, &path).await?;

    info!("Splitting and saving hosts...");
    split(&path).await?;

    info!("Syncing lists with Cloudflare...");
    cloudflare::sync_lists().await?;

    info!("All tasks completed successfully.");
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    env_logger::init();
    run().await
}

async fn prep() -> anyhow::Result<()> {
    if tokio_fs::metadata(OUTPUT_DIR).await.is_ok() {
        info!("Removing existing output directory: {}", OUTPUT_DIR);
        tokio_fs::remove_dir_all(OUTPUT_DIR)
            .await
            .with_context(|| format!("Failed to remove output directory: {}", OUTPUT_DIR))?;
    }
    tokio_fs::create_dir(OUTPUT_DIR)
        .await
        .with_context(|| format!("Failed to create output directory: {}", OUTPUT_DIR))?;
    Ok(())
}

async fn download(name: &str, path: &str) -> anyhow::Result<()> {
    let url = format!("https://280blocker.net/files/{}", name);
    info!("Fetching {}", &url);

    let txt = reqwest::get(&url)
        .await
        .with_context(|| format!("Failed to fetch URL: {}", url))?
        .text()
        .await
        .context("Failed to get text from response")?;

    tokio_fs::write(path, &txt)
        .await
        .with_context(|| format!("Failed to write to file: {}", path))?;
    Ok(())
}

async fn save(buf: &str, file: &str) -> anyhow::Result<()> {
    let content = format!("value\n{}", buf);
    info!("Saving hosts to {} ({} lines)", file, buf.lines().count());
    tokio_fs::write(file, content)
        .await
        .with_context(|| format!("Failed to save hosts to {}", file))
}

fn is_domain(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty()
        && !t.starts_with('#')
        && t.contains('.')
        && t.parse::<std::net::IpAddr>().is_err()
}

async fn split(path: &str) -> anyhow::Result<()> {
    let file = fs::File::open(path).with_context(|| format!("Failed to open file: {}", path))?;
    let lines = BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter(|l| is_domain(l));
    let out = |i| format!("{}/Adblock_hosts_{}.csv", OUTPUT_DIR, i);

    let mut idx = 1;
    let mut files = 0;
    let mut buf = String::new();
    let mut n = 0;
    let mut total_lines = 0;

    for line in lines {
        buf.push_str(line.trim());
        buf.push('\n');
        n += 1;
        total_lines += 1;

        if n >= MAX {
            save(&buf, &out(idx)).await?;
            buf.clear();
            n = 0;
            idx += 1;
            files += 1;
        }
    }

    if n > 0 {
        save(&buf, &out(idx)).await?;
        files += 1;
    }

    info!(
        "Split and saved {} lines into {} files.",
        total_lines, files
    );
    Ok(())
}
