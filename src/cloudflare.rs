use crate::OUTPUT_DIR;
use anyhow::{Context, Result, anyhow};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tokio::fs;

#[derive(Deserialize, Debug)]
struct CfApiResponse<T> {
    result: T,
}

#[derive(Deserialize, Debug)]
struct CfList {
    id: String,
    name: String,
}

#[derive(Serialize, Debug)]
struct CfListUpdateRequest<'a> {
    name: &'a str,
    description: &'a str,
    #[serde(rename = "type")]
    list_type: &'a str,
    items: Vec<CfListItem<'a>>,
}

#[derive(Serialize, Debug)]
struct CfListItem<'a> {
    value: &'a str,
}

struct Client {
    client: reqwest::Client,
    token: String,
    api_base_url: String,
}

impl Client {
    fn new() -> Result<Self> {
        let token = dotenvy::var("CF_API_TOKEN").context("CF_API_TOKEN not set")?;
        let account_id = dotenvy::var("CF_ACCOUNT_ID").context("CF_ACCOUNT_ID not set")?;
        Ok(Self {
            client: reqwest::Client::new(),
            token,
            api_base_url: format!(
                "https://api.cloudflare.com/client/v4/accounts/{}/gateway",
                account_id
            ),
        })
    }

    async fn get_all_lists(&self) -> Result<Vec<CfList>> {
        let url = format!("{}/lists", self.api_base_url);
        info!("Fetching all lists from Cloudflare: {}", url);
        let response = self
            .client
            .get(&url)
            .bearer_auth(&self.token)
            .send()
            .await?;

        if !response.status().is_success() {
            let error_text = response.text().await?;
            error!("Failed to fetch lists: {}", error_text);
            return Err(anyhow!("Failed to fetch lists: {}", error_text));
        }

        let lists = response.json::<CfApiResponse<Vec<CfList>>>().await?.result;
        Ok(lists)
    }

    async fn upload_list(
        &self,
        list_name: &str,
        content: &str,
        list_id: Option<&str>,
    ) -> Result<()> {
        let items: Vec<CfListItem> = content
            .lines()
            .skip(1)
            .map(|line| CfListItem { value: line })
            .collect();

        if items.is_empty() {
            warn!("Skipping empty list: {}", list_name);
            return Ok(());
        }

        let request_body = CfListUpdateRequest {
            name: list_name,
            description: "Managed by adblock_gateway",
            list_type: "DOMAIN",
            items,
        };

        let request = match list_id {
            Some(id) => {
                info!("Updating existing list: {} (ID: {})", list_name, id);
                let url = format!("{}/lists/{}", self.api_base_url, id);
                self.client.put(url).json(&request_body)
            }
            None => {
                info!("Creating new list: {}", list_name);
                let url = format!("{}/lists", self.api_base_url);
                self.client.patch(url).json(&request_body)
            }
        };

        let response = request.bearer_auth(&self.token).send().await?;

        if !response.status().is_success() {
            let res = response.text().await?;
            error!("Failed to upload list {}: {}", list_name, res);
            return Err(anyhow!("Failed to upload list {}: {}", list_name, res));
        }

        Ok(())
    }

    async fn delete_list(&self, list_name: &str, list_id: &str) -> Result<()> {
        info!("Deleting obsolete list: {} (ID: {})", list_name, list_id);
        let url = format!("{}/lists/{}", self.api_base_url, list_id);
        let response = self
            .client
            .delete(url)
            .bearer_auth(&self.token)
            .send()
            .await?;

        if !response.status().is_success() {
            let error_text = response.text().await?;
            error!("Failed to delete list {}: {}", list_name, error_text);
            return Err(anyhow!(
                "Failed to delete list {}: {}",
                list_name,
                error_text
            ));
        }

        Ok(())
    }
}

pub async fn sync_lists() -> Result<()> {
    info!("Starting sync with Cloudflare Gateway...");
    let cf_client = Client::new()?;

    let remote_lists: HashMap<String, String> = cf_client
        .get_all_lists()
        .await?
        .into_iter()
        .filter(|list| list.name.starts_with("Adblock_hosts_"))
        .map(|list| (list.name, list.id))
        .collect();
    info!(
        "Found {} existing 'Adblock_hosts_*' lists on Cloudflare.",
        remote_lists.len()
    );

    let mut local_files = HashMap::new();
    let mut entries = fs::read_dir(OUTPUT_DIR).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if path.is_file()
            && path.extension().and_then(|s| s.to_str()) == Some("csv")
            && let Some(name) = path.file_stem().and_then(|s| s.to_str())
        {
            let content = fs::read_to_string(&path).await?;
            local_files.insert(name.to_string(), content);
        }
    }
    info!("Found {} local CSV files to sync.", local_files.len());

    for (name, content) in &local_files {
        let list_id = remote_lists.get(name).map(|s| s.as_str());
        cf_client.upload_list(name, content, list_id).await?;
    }

    for (name, id) in &remote_lists {
        if !local_files.contains_key(name) {
            cf_client.delete_list(name, id).await?;
        }
    }

    info!("Cloudflare Gateway sync completed successfully.");
    Ok(())
}
