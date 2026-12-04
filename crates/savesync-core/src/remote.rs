use crate::model::{
    CommitSnapshotRequest, CryptoParams, DeviceInfo, ErrorBody, HeadResponse, LoginRequest,
    LoginResponse, RegisterDeviceRequest, RegisterRequest, SetHeadRequest, SnapshotMeta,
};
use crate::{Error, Result};
use reqwest::blocking::{Client, Response};
use reqwest::StatusCode;
use std::time::Duration;

pub trait Remote {
    fn register(&self, username: &str, password: &str) -> Result<()>;
    fn login(&self, username: &str, password: &str) -> Result<LoginResponse>;
    fn me(&self) -> Result<serde_json::Value>;
    fn get_crypto(&self) -> Result<Option<CryptoParams>>;
    fn put_crypto(&self, params: &CryptoParams) -> Result<()>;
    fn register_device(&self, req: &RegisterDeviceRequest) -> Result<DeviceInfo>;
    fn head(&self, game_id: &str) -> Result<Option<SnapshotMeta>>;
    fn list_snapshots(&self, game_id: &str, limit: usize) -> Result<Vec<SnapshotMeta>>;
    fn get_snapshot(&self, id: &str) -> Result<SnapshotMeta>;
    fn commit(&self, req: &CommitSnapshotRequest) -> Result<SnapshotMeta>;
    fn set_head(&self, game_id: &str, snapshot_id: &str) -> Result<()>;
    fn set_pin(&self, snapshot_id: &str, pinned: bool) -> Result<()>;
    fn blob_exists(&self, blob_id: &str) -> Result<bool>;
    fn put_blob(&self, blob_id: &str, bytes: Vec<u8>) -> Result<()>;
    fn get_blob(&self, blob_id: &str) -> Result<Vec<u8>>;
}

#[derive(Clone)]
pub struct HttpRemote {
    base: String,
    token: Option<String>,
    client: Client,
}

impl HttpRemote {
    pub fn new(base: &str, token: Option<String>) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(300))
            .user_agent(format!("savesync/{}", crate::VERSION))
            .build()?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            client,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn auth(&self, req: reqwest::blocking::RequestBuilder) -> reqwest::blocking::RequestBuilder {
        match &self.token {
            Some(token) => req.bearer_auth(token),
            None => req,
        }
    }

    fn handle<T: serde::de::DeserializeOwned>(&self, response: Response) -> Result<T> {
        let status = response.status();
        if status.is_success() {
            return Ok(response.json::<T>()?);
        }
        let body = response.text().unwrap_or_default();
        let message = serde_json::from_str::<ErrorBody>(&body)
            .map(|e| e.error)
            .unwrap_or_else(|_| body.trim().to_string());
        match status {
            StatusCode::UNAUTHORIZED => Err(Error::Unauthorized(message)),
            StatusCode::NOT_FOUND => Err(Error::NotFound(message)),
            StatusCode::CONFLICT => Err(Error::Conflict(message)),
            _ => Err(Error::other(format!("server returned {status}: {message}"))),
        }
    }

    fn check_empty(&self, response: Response) -> Result<()> {
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let body = response.text().unwrap_or_default();
        let message = serde_json::from_str::<ErrorBody>(&body)
            .map(|e| e.error)
            .unwrap_or_else(|_| body.trim().to_string());
        match status {
            StatusCode::UNAUTHORIZED => Err(Error::Unauthorized(message)),
            StatusCode::NOT_FOUND => Err(Error::NotFound(message)),
            StatusCode::CONFLICT => Err(Error::Conflict(message)),
            _ => Err(Error::other(format!("server returned {status}: {message}"))),
        }
    }
}

impl Remote for HttpRemote {
    fn register(&self, username: &str, password: &str) -> Result<()> {
        let response = self
            .client
            .post(self.url("/api/v1/auth/register"))
            .json(&RegisterRequest {
                username: username.to_string(),
                password: password.to_string(),
            })
            .send()?;
        self.check_empty(response)
    }

    fn login(&self, username: &str, password: &str) -> Result<LoginResponse> {
        let response = self
            .client
            .post(self.url("/api/v1/auth/login"))
            .json(&LoginRequest {
                username: username.to_string(),
                password: password.to_string(),
            })
            .send()?;
        self.handle(response)
    }

    fn me(&self) -> Result<serde_json::Value> {
        let response = self.auth(self.client.get(self.url("/api/v1/me"))).send()?;
        self.handle(response)
    }

    fn get_crypto(&self) -> Result<Option<CryptoParams>> {
        let response = self
            .auth(self.client.get(self.url("/api/v1/crypto")))
            .send()?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let params = self.handle::<CryptoParams>(response)?;
        Ok(Some(params))
    }

    fn put_crypto(&self, params: &CryptoParams) -> Result<()> {
        let response = self
            .auth(self.client.put(self.url("/api/v1/crypto")))
            .json(params)
            .send()?;
        self.check_empty(response)
    }

    fn register_device(&self, req: &RegisterDeviceRequest) -> Result<DeviceInfo> {
        let response = self
            .auth(self.client.post(self.url("/api/v1/devices")))
            .json(req)
            .send()?;
        self.handle(response)
    }

    fn head(&self, game_id: &str) -> Result<Option<SnapshotMeta>> {
        let response = self
            .auth(
                self.client
                    .get(self.url(&format!("/api/v1/games/{game_id}/head"))),
            )
            .send()?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let head: HeadResponse = self.handle(response)?;
        Ok(head.head)
    }

    fn list_snapshots(&self, game_id: &str, limit: usize) -> Result<Vec<SnapshotMeta>> {
        let response = self
            .auth(
                self.client
                    .get(self.url(&format!("/api/v1/games/{game_id}/snapshots?limit={limit}"))),
            )
            .send()?;
        self.handle(response)
    }

    fn get_snapshot(&self, id: &str) -> Result<SnapshotMeta> {
        let response = self
            .auth(
                self.client
                    .get(self.url(&format!("/api/v1/snapshots/{id}"))),
            )
            .send()?;
        self.handle(response)
    }

    fn commit(&self, req: &CommitSnapshotRequest) -> Result<SnapshotMeta> {
        let response = self
            .auth(self.client.post(self.url("/api/v1/snapshots")))
            .json(req)
            .send()?;
        self.handle(response)
    }

    fn set_head(&self, game_id: &str, snapshot_id: &str) -> Result<()> {
        let response = self
            .auth(
                self.client
                    .post(self.url(&format!("/api/v1/games/{game_id}/head"))),
            )
            .json(&SetHeadRequest {
                snapshot_id: snapshot_id.to_string(),
            })
            .send()?;
        self.check_empty(response)
    }

    fn set_pin(&self, snapshot_id: &str, pinned: bool) -> Result<()> {
        let response = self
            .auth(
                self.client
                    .post(self.url(&format!("/api/v1/snapshots/{snapshot_id}/pin"))),
            )
            .json(&crate::model::SetPinRequest { pinned })
            .send()?;
        self.check_empty(response)
    }

    fn blob_exists(&self, blob_id: &str) -> Result<bool> {
        let response = self
            .auth(
                self.client
                    .head(self.url(&format!("/api/v1/blobs/{blob_id}"))),
            )
            .send()?;
        match response.status() {
            StatusCode::OK => Ok(true),
            StatusCode::NOT_FOUND => Ok(false),
            _ => self.check_empty(response).map(|_| false),
        }
    }

    fn put_blob(&self, blob_id: &str, bytes: Vec<u8>) -> Result<()> {
        let response = self
            .auth(
                self.client
                    .put(self.url(&format!("/api/v1/blobs/{blob_id}"))),
            )
            .header("content-type", "application/octet-stream")
            .body(bytes)
            .send()?;
        self.check_empty(response)
    }

    fn get_blob(&self, blob_id: &str) -> Result<Vec<u8>> {
        let response = self
            .auth(
                self.client
                    .get(self.url(&format!("/api/v1/blobs/{blob_id}"))),
            )
            .send()?;
        let status = response.status();
        if status.is_success() {
            return Ok(response.bytes()?.to_vec());
        }
        self.check_empty(response)?;
        unreachable!()
    }
}
