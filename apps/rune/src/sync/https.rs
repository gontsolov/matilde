//! HTTPS transport and email-code sessions (SYNC-07, `HTTPSyncTransport.swift`).
//!
//! Tokens live only in the device-local settings (`settings.rs`), never in logs. Release
//! builds always talk to `https://sync.matilde.page`; there is no server picker.

use std::io::Read;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::margin_links::{SealedNote, Share};
use crate::sync::crypto::{KeysResponse, PutKeysRequest, validate_id};
use crate::sync::settings::{SyncSettings, load_settings, save_settings};
use crate::sync::wire::{
    SyncError, SyncPullResponse, SyncPushRequest, SyncPushResponse, SyncServerError,
    SyncTransport, SyncWireChange,
};

/// Development builds send build number 0 (the Mac app sends CFBundleVersion).
pub const BUILD_NUMBER: &str = "0";
/// Platforms the server accepts for `POST /v1/auth/email/verify`.
pub const PLATFORM: &str = "other";

const REFRESH_MARGIN_SECONDS: i64 = 60;

struct RawResponse {
    status: u16,
    body: Vec<u8>,
    retry_after: Option<f64>,
}

impl RawResponse {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn into_server_error(self) -> SyncServerError {
        SyncServerError::from_parts(self.status, &self.text(), self.retry_after)
    }
}

pub struct HttpSyncTransport {
    base_url: String,
    agent: ureq::Agent,
    settings_path: PathBuf,
    settings: Mutex<SyncSettings>,
}

impl HttpSyncTransport {
    pub fn new(settings_path: PathBuf) -> Self {
        let settings = load_settings(&settings_path);
        let base_url = settings.base_url();
        Self {
            base_url,
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(15))
                .timeout_read(Duration::from_secs(60))
                .timeout_write(Duration::from_secs(60))
                .build(),
            settings_path,
            settings: Mutex::new(settings),
        }
    }

    pub fn settings_snapshot(&self) -> SyncSettings {
        self.settings.lock().expect("settings lock").clone()
    }

    pub fn device_id(&self) -> String {
        let mut settings = self.settings.lock().expect("settings lock");
        settings.ensure_device_id().to_string()
    }

    /// The stored account key ring for the signed-in user, if this device has one.
    pub fn stored_ring(&self) -> Option<crate::sync::crypto::AccountKeyRing> {
        let settings = self.settings.lock().expect("settings lock");
        let user_id = settings.user_id.clone()?;
        settings.ring_for(&user_id)
    }

    pub fn store_ring(&self, ring: &crate::sync::crypto::AccountKeyRing) -> Result<(), SyncError> {
        {
            let mut settings = self.settings.lock().expect("settings lock");
            settings.store_ring(ring);
        }
        self.persist()
    }

    fn persist(&self) -> Result<(), SyncError> {
        let snapshot = self.settings.lock().expect("settings lock").clone();
        save_settings(&self.settings_path, &snapshot).map_err(|error| SyncError::Local(error.to_string()))
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    fn request_raw(&self, method: &str, path: &str, body: Option<&Value>, bytes: Option<&[u8]>, token: Option<&str>) -> Result<RawResponse, SyncError> {
        let request = self.agent.request(method, &self.url(path)).set("X-Matilde-Build", BUILD_NUMBER);
        let request = match token {
            Some(token) => request.set("Authorization", &format!("Bearer {token}")),
            None => request,
        };
        let response = if let Some(value) = body {
            request.set("Content-Type", "application/json").send_string(&value.to_string())
        } else if let Some(data) = bytes {
            request.set("Content-Type", "application/octet-stream").send_bytes(data)
        } else {
            request.call()
        };
        match response {
            Ok(response) => {
                let status = response.status();
                let mut out = Vec::new();
                let mut reader = response.into_reader();
                let _ = reader.read_to_end(&mut out);
                Ok(RawResponse { status, body: out, retry_after: None })
            }
            Err(ureq::Error::Status(status, response)) => {
                let retry_after = response
                    .header("Retry-After")
                    .and_then(|value| value.parse::<f64>().ok());
                let mut out = Vec::new();
                let mut reader = response.into_reader();
                let _ = reader.read_to_end(&mut out);
                Ok(RawResponse { status, body: out, retry_after })
            }
            Err(ureq::Error::Transport(transport)) => {
                // The transport message names the host at most, never a path or token.
                Err(SyncError::Transport(format!("{}", transport.kind())))
            }
        }
    }

    fn expect_success(response: RawResponse) -> Result<RawResponse, SyncError> {
        if (200..300).contains(&response.status) {
            Ok(response)
        } else {
            Err(SyncError::Server(response.into_server_error()))
        }
    }

    // MARK: Sessions

    /// `POST /v1/auth/email/start` — sends a 6-digit code. The response is the same whether
    /// or not an account exists.
    pub fn email_start(&self, email: &str) -> Result<(), SyncError> {
        let response = self.request_raw("POST", "/auth/email/start", Some(&json!({ "email": email })), None, None)?;
        Self::expect_success(response)?;
        Ok(())
    }

    /// `POST /v1/auth/email/verify` — signs in and stores the session tokens.
    pub fn email_verify(&self, email: &str, code: &str) -> Result<(), SyncError> {
        let device_id = self.device_id();
        let body = json!({
            "email": email,
            "code": code,
            "deviceId": device_id,
            "platform": PLATFORM,
        });
        let response = Self::expect_success(self.request_raw("POST", "/auth/email/verify", Some(&body), None, None)?)?;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Verified {
            access_token: String,
            #[serde(default)]
            access_token_expires_in: i64,
            refresh_token: String,
            session_id: String,
            user_id: String,
        }
        let verified: Verified = serde_json::from_slice(&response.body)
            .map_err(|_| SyncError::Protocol("malformed verify response"))?;
        validate_id(&verified.user_id, "userId").map_err(SyncError::Crypto)?;
        let now = unix_now();
        {
            let mut settings = self.settings.lock().expect("settings lock");
            settings.user_id = Some(verified.user_id);
            settings.session_id = Some(verified.session_id);
            settings.access_token = Some(verified.access_token);
            settings.refresh_token = Some(verified.refresh_token);
            settings.access_expires_at = Some(now + verified.access_token_expires_in.max(0));
        }
        self.persist()
    }

    /// `POST /v1/auth/refresh` — rotates the refresh token. Store it before using the new
    /// access token.
    fn refresh(&self) -> Result<(), SyncError> {
        let refresh_token = {
            let settings = self.settings.lock().expect("settings lock");
            settings.refresh_token.clone()
        };
        let Some(refresh_token) = refresh_token else {
            return Err(SyncError::Server(SyncServerError {
                status: 401,
                code: "invalid_refresh_token".into(),
                retry_after: None,
            }));
        };
        let response = self.request_raw("POST", "/auth/refresh", Some(&json!({ "refreshToken": refresh_token })), None, None)?;
        if !(200..300).contains(&response.status) {
            let error = response.into_server_error();
            if error.ends_session() {
                let mut settings = self.settings.lock().expect("settings lock");
                settings.clear_session();
                drop(settings);
                let _ = self.persist();
            }
            return Err(SyncError::Server(error));
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Refreshed {
            access_token: String,
            #[serde(default)]
            access_token_expires_in: i64,
            refresh_token: String,
            #[serde(default)]
            session_id: Option<String>,
            #[serde(default)]
            user_id: Option<String>,
        }
        let refreshed: Refreshed = serde_json::from_slice(&response.body)
            .map_err(|_| SyncError::Protocol("malformed refresh response"))?;
        // The rotated refresh token is stored before the new access token is used.
        {
            let mut settings = self.settings.lock().expect("settings lock");
            settings.refresh_token = Some(refreshed.refresh_token);
        }
        self.persist()?;
        {
            let mut settings = self.settings.lock().expect("settings lock");
            settings.access_token = Some(refreshed.access_token);
            settings.access_expires_at = Some(unix_now() + refreshed.access_token_expires_in.max(0));
            if let Some(session_id) = refreshed.session_id {
                settings.session_id = Some(session_id);
            }
            if let Some(user_id) = refreshed.user_id {
                settings.user_id = Some(user_id);
            }
        }
        self.persist()
    }

    fn ensure_token(&self) -> Result<String, SyncError> {
        let (token, expires, signed_in) = {
            let settings = self.settings.lock().expect("settings lock");
            (settings.access_token.clone(), settings.access_expires_at, settings.signed_in())
        };
        if !signed_in {
            return Err(SyncError::Server(SyncServerError { status: 401, code: "unauthorized".into(), retry_after: None }));
        }
        let now = unix_now();
        if let Some(expires) = expires {
            if expires - REFRESH_MARGIN_SECONDS <= now {
                self.refresh()?;
                return Ok(self.settings.lock().expect("settings lock").access_token.clone().unwrap_or_default());
            }
        }
        Ok(token.unwrap_or_default())
    }

    /// A request that needs the session: refreshes once after a `401 unauthorized`.
    fn authed(&self, method: &str, path: &str, body: Option<&Value>) -> Result<RawResponse, SyncError> {
        let token = self.ensure_token()?;
        let response = self.request_raw(method, path, body, None, Some(&token))?;
        if response.status == 401 {
            let code = SyncServerError::from_parts(response.status, &response.text(), None).code;
            if code == "unauthorized" {
                self.refresh()?;
                let token = self.settings.lock().expect("settings lock").access_token.clone().unwrap_or_default();
                let retried = self.request_raw(method, path, body, None, Some(&token))?;
                return self.after_authed(retried);
            }
        }
        self.after_authed(response)
    }

    fn after_authed(&self, response: RawResponse) -> Result<RawResponse, SyncError> {
        if (200..300).contains(&response.status) {
            return Ok(response);
        }
        let error = response.into_server_error();
        if error.ends_session() {
            let mut settings = self.settings.lock().expect("settings lock");
            settings.clear_session();
            drop(settings);
            let _ = self.persist();
        }
        Err(SyncError::Server(error))
    }

    // MARK: Margin links (`server/src/shares/routes.ts`)

    /// The links to one note.
    pub fn shares(&self, draft_id: &str) -> Result<Vec<Share>, SyncError> {
        if !draft_id.chars().all(|character| character.is_ascii_alphanumeric() || character == '-') {
            return Err(SyncError::Protocol("draft id"));
        }
        self.listed_shares(&format!("/shares?draftId={draft_id}"))
    }

    /// The links to every note.
    pub fn all_shares(&self) -> Result<Vec<Share>, SyncError> {
        self.listed_shares("/shares")
    }

    fn listed_shares(&self, path: &str) -> Result<Vec<Share>, SyncError> {
        #[derive(Deserialize)]
        struct Listed {
            shares: Vec<Share>,
        }
        Ok(parse_json::<Listed>(self.authed("GET", path, None)?)?.shares)
    }

    pub fn create_share(
        &self,
        id: &str,
        draft_id: &str,
        ciphertext: &str,
        expires_at: Option<i64>,
    ) -> Result<Share, SyncError> {
        let body = json!({
            "id": id,
            "draftId": draft_id,
            "ciphertext": ciphertext,
            "expiresAt": expires_at,
        });
        parse_json(self.authed("POST", "/shares", Some(&body))?)
    }

    pub fn revoke_share(&self, id: &str) -> Result<(), SyncError> {
        self.authed("DELETE", &format!("/shares/{id}"), None).map(|_| ())
    }

    pub fn share_comments(&self, id: &str) -> Result<Vec<SealedNote>, SyncError> {
        #[derive(Deserialize)]
        struct Listed {
            comments: Vec<SealedNote>,
        }
        let response = self.authed("GET", &format!("/shares/{id}/comments"), None)?;
        Ok(parse_json::<Listed>(response)?.comments)
    }

    /// `POST /v1/auth/logout` (best effort) and forget this device's session and account key.
    pub fn logout(&self) {
        let token = self.settings.lock().expect("settings lock").access_token.clone();
        if let Some(token) = token {
            let _ = self.request_raw("POST", "/auth/logout", None, None, Some(&token));
        }
        let mut settings = self.settings.lock().expect("settings lock");
        if let Some(user_id) = settings.user_id.clone() {
            settings.forget_ring(&user_id);
        }
        settings.clear_session();
        drop(settings);
        let _ = self.persist();
    }
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|duration| duration.as_secs() as i64).unwrap_or(0)
}

fn parse_json<T: for<'de> Deserialize<'de>>(response: RawResponse) -> Result<T, SyncError> {
    serde_json::from_slice(&response.body).map_err(|_| SyncError::Protocol("malformed server response"))
}

impl SyncTransport for HttpSyncTransport {
    fn push(&self, changes: &[SyncWireChange]) -> Result<SyncPushResponse, SyncError> {
        let body = serde_json::to_value(SyncPushRequest { device_id: self.device_id(), changes: changes.to_vec() })
            .map_err(|_| SyncError::Protocol("push request"))?;
        let response = self.authed("POST", "/sync/push", Some(&body))?;
        parse_json(response)
    }

    fn pull(&self, since: i64, limit: i64) -> Result<SyncPullResponse, SyncError> {
        let response = self.authed("GET", &format!("/sync/pull?since={since}&limit={limit}"), None)?;
        parse_json(response)
    }

    fn upload_blob(&self, id: &str, data: &[u8]) -> Result<(), SyncError> {
        let token = self.ensure_token()?;
        let response = self.request_raw("PUT", &format!("/blobs/{id}"), None, Some(data), Some(&token))?;
        self.after_authed(response)?;
        Ok(())
    }

    fn download_blob(&self, id: &str) -> Result<Vec<u8>, SyncError> {
        let response = self.authed("GET", &format!("/blobs/{id}"), None)?;
        Ok(response.body)
    }

    fn keys(&self) -> Result<KeysResponse, SyncError> {
        let response = self.authed("GET", "/keys", None)?;
        parse_json(response)
    }

    fn put_keys(&self, request: &PutKeysRequest) -> Result<(), SyncError> {
        let body = serde_json::to_value(request).map_err(|_| SyncError::Protocol("keys request"))?;
        let response = self.authed("PUT", "/keys", Some(&body))?;
        let _ = response;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write as _};
    use std::net::TcpListener;
    use tempfile::tempdir;

    /// A tiny scripted HTTP server: serves one response per connection, records requests.
    fn scripted_server(responses: Vec<(u16, String)>) -> (String, std::sync::mpsc::Receiver<(String, String, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (status, body) in responses {
                let Ok((stream, _)) = listener.accept() else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                let _ = reader.read_line(&mut request_line);
                let mut headers = String::new();
                let mut content_length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let lower = line.to_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        content_length = value.trim().parse().unwrap_or(0);
                    }
                    if line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line);
                }
                let mut body_bytes = vec![0u8; content_length];
                let _ = reader.read_exact(&mut body_bytes);
                let _ = tx.send((request_line, headers, String::from_utf8_lossy(&body_bytes).to_string()));
                let mut stream = stream;
                let reason = if status < 300 { "OK" } else { "Error" };
                let payload = body.as_bytes();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(payload);
                let _ = stream.flush();
            }
        });
        (format!("http://{address}"), rx)
    }

    #[test]
    fn email_sign_in_keys_and_push_flow_over_http() {
        let user = "6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5";
        let session = "0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6";
        let (base, requests) = scripted_server(vec![
            (202, r#"{"ok":true,"expiresIn":600}"#.to_string()),
            (
                200,
                format!(
                    r#"{{"accessToken":"a1","accessTokenExpiresIn":900,"refreshToken":"mrt1.{session}.secret","sessionId":"{session}","userId":"{user}","isNewAccount":true}}"#
                ),
            ),
            (200, r#"{"keyId":null,"keyCheck":null,"slots":[]}"#.to_string()),
            (200, r#"{"keyId":1,"keyCheck":"ok","slots":[]}"#.to_string()),
            (200, r#"{"accepted":[{"id":"a","seq":1}],"rejected":[],"maxSeq":1,"epoch":"e1"}"#.to_string()),
        ]);
        let dir = tempdir().unwrap();
        let path = dir.path().join("sync.json");
        let transport = HttpSyncTransport { base_url: base, agent: ureq::AgentBuilder::new().build(), settings_path: path.clone(), settings: Mutex::new(load_settings(&path)) };

        transport.email_start("anna@example.com").unwrap();
        transport.email_verify("anna@example.com", "123456").unwrap();
        assert!(transport.settings_snapshot().signed_in());
        assert_eq!(transport.device_id(), transport.settings_snapshot().device_id);
        let keys = transport.keys().unwrap();
        assert!(keys.key_id.is_none());
        transport.put_keys(&PutKeysRequest { expected_key_id: None, key_id: 1, key_check: "ok".into(), slots: vec![] }).unwrap();
        let pushed = transport.push(&[SyncWireChange { id: "a".into(), rtype: 2, hlc: "h".into(), base_hlc: None, deleted: true, key_id: 1, blob_id: None, ct: None, rekey: false }]).unwrap();
        assert_eq!(pushed.accepted.len(), 1);

        let (line, headers, _body) = requests.recv().unwrap();
        assert!(line.starts_with("POST /auth/email/start"));
        assert!(headers.contains("X-Matilde-Build: 0"));
        let (line, _headers, body) = requests.recv().unwrap();
        assert!(line.starts_with("POST /auth/email/verify"));
        assert!(body.contains(r#""platform":"other""#));
        assert!(body.contains(r#""code":"123456""#));
        let (line, headers, _) = requests.recv().unwrap();
        assert!(line.starts_with("GET /keys"));
        assert!(headers.contains("Authorization: Bearer a1"));
        let (line, _, body) = requests.recv().unwrap();
        assert!(line.starts_with("PUT /keys"));
        assert!(body.contains(r#""expectedKeyId":null"#));
        let (line, _, body) = requests.recv().unwrap();
        assert!(line.starts_with("POST /sync/push"));
        assert!(body.contains(r#""deleted":true"#));

        let stored = load_settings(&path);
        assert_eq!(stored.user_id.as_deref(), Some(user));
        assert!(stored.signed_in());
        assert!(!format!("{:?}", stored).contains("mrt1"));
    }

    #[test]
    fn refresh_rotates_the_token_and_401_retries_once() {
        let user = "6f1c2d3e-4a5b-4c6d-8e7f-90a1b2c3d4e5";
        let (base, requests) = scripted_server(vec![
            (401, r#"{"error":{"code":"unauthorized","message":"expired"}}"#.to_string()),
            (
                200,
                format!(r#"{{"accessToken":"a2","accessTokenExpiresIn":900,"refreshToken":"mrt1.r2","sessionId":"s","userId":"{user}"}}"#),
            ),
            (200, r#"{"keyId":null,"keyCheck":null,"slots":[]}"#.to_string()),
        ]);
        let dir = tempdir().unwrap();
        let path = dir.path().join("sync.json");
        let mut settings = load_settings(&path);
        settings.user_id = Some(user.into());
        settings.access_token = Some("old".into());
        settings.refresh_token = Some("mrt1.r1".into());
        settings.access_expires_at = Some(unix_now() + 3600);
        save_settings(&path, &settings).unwrap();
        let transport = HttpSyncTransport { base_url: base, agent: ureq::AgentBuilder::new().build(), settings_path: path.clone(), settings: Mutex::new(load_settings(&path)) };
        let _ = transport.keys().unwrap();
        let (_, _, body) = requests.recv().unwrap();
        assert_eq!(body, "");
        let (line, _, body) = requests.recv().unwrap();
        assert!(line.starts_with("POST /auth/refresh"));
        assert!(body.contains("mrt1.r1"));
        let (line, headers, _) = requests.recv().unwrap();
        assert!(line.starts_with("GET /keys"));
        assert!(headers.contains("Authorization: Bearer a2"));
        let stored = load_settings(&path);
        assert_eq!(stored.refresh_token.as_deref(), Some("mrt1.r2"));
        assert_eq!(stored.access_token.as_deref(), Some("a2"));
    }
}
