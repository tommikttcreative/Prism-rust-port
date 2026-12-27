use reqwest::{Client, StatusCode};

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("HTTP request failed: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("HTTP status {status}")]
    Status { status: StatusCode },
}

#[derive(Debug, Clone)]
pub struct HttpClient {
    client: Client,
}

impl HttpClient {
    pub fn new() -> Result<Self, NetError> {
        Ok(Self {
            client: Client::builder().build()?,
        })
    }

    pub async fn get_text(&self, url: &str) -> Result<String, NetError> {
        let response = self.client.get(url).send().await?;
        let status = response.status();
        if !status.is_success() {
            return Err(NetError::Status { status });
        }
        Ok(response.text().await?)
    }
}
