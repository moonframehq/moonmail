use {
    reqwest::blocking::{Client, RequestBuilder},
    std::{io::Read, sync::OnceLock, time::Duration},
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Calendar network request failed")]
    Http(#[from] reqwest::Error),
    #[error("Calendar server returned HTTP {0}")]
    Status(reqwest::StatusCode),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("Invalid calendar URL")]
    Url(#[from] url::ParseError),
    #[error("Invalid DAV response")]
    Xml(#[from] roxmltree::Error),
    #[error("Invalid calendar JSON")]
    Json(#[from] serde_json::Error),
    #[error("Calendar response could not be read")]
    Io(#[from] std::io::Error),
}
pub(crate) fn client() -> Result<Client, Error> {
    static SHARED: OnceLock<Client> = OnceLock::new();
    if let Some(client) = SHARED.get() {
        return Ok(client.clone());
    }
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    Ok(SHARED.get_or_init(|| client).clone())
}
pub(crate) fn read(request: RequestBuilder) -> Result<String, Error> {
    let response = request.send()?;
    if !response.status().is_success() {
        return Err(Error::Status(response.status()));
    }
    body(response)
}
pub(crate) fn body(response: reqwest::blocking::Response) -> Result<String, Error> {
    let mut text = String::new();
    const LIMIT: u64 = 8 * 1024 * 1024;
    response.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(Error::Invalid("Calendar response exceeds 8 MiB"));
    }
    Ok(text)
}
