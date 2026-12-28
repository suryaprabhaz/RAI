use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{Emitter, Manager};
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

const AUTHORIZATION_ENDPOINT: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN_ENDPOINT: &str = "https://auth.openai.com/api/accounts/oauth/token";
const ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
const SERVICE: &str = "RAI Desktop";
const ACCOUNT_ENTRY: &str = "chatgpt-oauth";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGptAccount {
    pub email: Option<String>,
    pub subject: String,
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: String,
    pub expires_at: u64,
    pub scopes: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGptStatus {
    pub connected: bool,
    pub email: Option<String>,
    pub expires_at: Option<u64>,
    pub scopes: Vec<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    id_token: String,
    expires_in: Option<u64>,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    email: Option<String>,
    iss: String,
    aud: String,
    exp: usize,
    nonce: String,
}

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, ACCOUNT_ENTRY).map_err(|e| e.to_string())
}

fn load_account() -> Result<Option<ChatGptAccount>, String> {
    match entry()?.get_password() {
        Ok(value) => serde_json::from_str(&value).map(Some).map_err(|e| e.to_string()),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn save_account(account: &ChatGptAccount) -> Result<(), String> {
    entry()?
        .set_password(&serde_json::to_string(account).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

fn host_id(app: &tauri::AppHandle) -> Result<String, String> {
    let path = app.path().app_data_dir().map_err(|e| e.to_string())?.join("chatgpt-host-id");
    if let Ok(value) = std::fs::read_to_string(&path) {
        if value.trim().starts_with("urn:uuid:") {
            return Ok(value.trim().to_string());
        }
    }
    let value = format!("urn:uuid:{}", Uuid::new_v4());
    std::fs::create_dir_all(path.parent().ok_or("Invalid app data path.")?).map_err(|e| e.to_string())?;
    std::fs::write(path, &value).map_err(|e| e.to_string())?;
    Ok(value)
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

async fn validate_id_token(
    id_token: &str,
    client_id: &str,
    nonce: &str,
) -> Result<Claims, String> {
    let header = decode_header(id_token).map_err(|e| format!("Invalid ChatGPT ID token: {e}"))?;
    if header.alg != Algorithm::RS256 {
        return Err("ChatGPT ID token used an unexpected signing algorithm.".into());
    }
    let config: serde_json::Value = Client::new()
        .get("https://auth.openai.com/.well-known/openid-configuration")
        .send().await.map_err(|e| e.to_string())?
        .json().await.map_err(|e| e.to_string())?;
    let jwks_uri = config.get("jwks_uri").and_then(|v| v.as_str()).ok_or("OpenAI did not publish a JWKS URL.")?;
    let jwks: JwkSet = Client::new().get(jwks_uri).send().await.map_err(|e| e.to_string())?
        .json().await.map_err(|e| e.to_string())?;
    let kid = header.kid.as_deref().ok_or("ChatGPT ID token has no key id.")?;
    let jwk = jwks.keys.iter().find(|key| key.common.key_id.as_deref() == Some(kid))
        .ok_or("The ChatGPT signing key was not found.")?;
    let key = DecodingKey::from_jwk(jwk).map_err(|e| e.to_string())?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_issuer(&[ISSUER]);
    validation.set_audience(&[client_id]);
    let claims = decode::<Claims>(id_token, &key, &validation).map_err(|e| e.to_string())?.claims;
    if claims.nonce != nonce || claims.iss != ISSUER || claims.aud != client_id || claims.exp as u64 <= now() {
        return Err("ChatGPT identity validation failed.".into());
    }
    Ok(claims)
}

fn parse_query(request: &str) -> std::collections::HashMap<String, String> {
    let target = request.split_whitespace().nth(1).unwrap_or("/");
    let query = target.split('?').nth(1).unwrap_or("");
    query.split('&').filter_map(|part| {
        let (key, value) = part.split_once('=')?;
        Some((key.to_string(), percent_decode(value)))
    }).collect()
}

fn percent_decode(value: &str) -> String {
    let mut bytes = Vec::new();
    let mut chars = value.as_bytes().iter().copied();
    while let Some(byte) = chars.next() {
        if byte == b'%' {
            let hi = chars.next().unwrap_or(b'0');
            let lo = chars.next().unwrap_or(b'0');
            let hex = [hi, lo];
            if let Ok(text) = std::str::from_utf8(&hex) {
                if let Ok(parsed) = u8::from_str_radix(text, 16) { bytes.push(parsed); continue; }
            }
        } else if byte == b'+' { bytes.push(b' '); continue; }
        bytes.push(byte);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tauri::command]
pub fn chatgpt_status() -> Result<ChatGptStatus, String> {
    let account = load_account()?;
    Ok(match account {
        Some(account) => ChatGptStatus {
            connected: true, email: account.email, expires_at: Some(account.expires_at), scopes: account.scopes,
        },
        None => ChatGptStatus { connected: false, email: None, expires_at: None, scopes: vec![] },
    })
}

#[tauri::command]
pub fn chatgpt_logout() -> Result<(), String> {
    match load_account()? {
        Some(account) => {
            if let Some(refresh) = account.refresh_token {
                let client_id = account.client_id.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = Client::new().post("https://auth.openai.com/api/accounts/oauth/revoke")
                        .form(&[("token", refresh.as_str()), ("token_type_hint", "refresh_token"), ("client_id", client_id.as_str())])
                        .send().await;
                });
            }
            entry()?.delete_credential().map_err(|e| e.to_string())
        }
        None => Ok(()),
    }
}

#[tauri::command]
pub fn chatgpt_login(app: tauri::AppHandle) -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/auth/callback");
    let verifier = format!("{}{}", Uuid::new_v4(), Uuid::new_v4());
    let state = Uuid::new_v4().to_string();
    let nonce = Uuid::new_v4().to_string();
    let host = host_id(&app)?;
    let client_id = load_account()?.map(|account| account.client_id).unwrap_or_else(|| "dynamic_agent_client".into());
    let mut url = reqwest::Url::parse(AUTHORIZATION_ENDPOINT).map_err(|e| e.to_string())?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("client_id", &client_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("scope", "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct")
            .append_pair("resource", RESOURCE)
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &challenge(&verifier))
            .append_pair("ext_agent_host_id", &host);
        if client_id == "dynamic_agent_client" {
            query.append_pair("agent_name_hint", "RAI");
        }
    }
    app.opener().open_url(url.as_str(), None::<&str>).map_err(|e| e.to_string())?;
    let expected = Arc::new(Mutex::new(Some((state, nonce, verifier, redirect_uri, client_id))));
    let task_app = app.clone();
    std::thread::spawn(move || {
        let mut stream = match listener.accept() { Ok((stream, _)) => stream, Err(error) => { let _ = task_app.emit("rai://chatgpt-auth", serde_json::json!({"error": error.to_string()})); return; } };
        let mut buffer = [0u8; 8192];
        let length = stream.read(&mut buffer).unwrap_or(0);
        let request = String::from_utf8_lossy(&buffer[..length]);
        let params = parse_query(&request);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<h2>RAI sign-in complete</h2><p>You can return to RAI.</p>");
        let (state_expected, nonce, verifier, redirect_uri, client_id_expected) = expected.lock().unwrap().take().unwrap();
        let result = if params.get("state") != Some(&state_expected) {
            Err("ChatGPT sign-in state validation failed.".into())
        } else if let Some(error) = params.get("error") {
            Err(format!("ChatGPT sign-in was declined: {error}"))
        } else {
            (|| -> Result<(), String> {
                let code = params.get("code").ok_or("ChatGPT did not return an authorization code.")?;
                let client_id = params.get("client_id").cloned().unwrap_or(client_id_expected);
                let exchange = tauri::async_runtime::block_on(async {
                    Client::new().post(TOKEN_ENDPOINT)
                        .form(&[("grant_type", "authorization_code"), ("client_id", client_id.as_str()), ("code", code.as_str()), ("redirect_uri", redirect_uri.as_str()), ("code_verifier", verifier.as_str()), ("resource", RESOURCE)])
                        .send().await.map_err(|e| e.to_string())?
                        .error_for_status().map_err(|e| e.to_string())?
                        .json::<TokenResponse>().await.map_err(|e| e.to_string())
                })?;
                match tauri::async_runtime::block_on(validate_id_token(&exchange.id_token, &client_id, &nonce)) {
                    Ok(claims) => {
                        let scopes = exchange.scope.unwrap_or_default().split_whitespace().map(str::to_string).collect::<Vec<_>>();
                        if !scopes.iter().any(|scope| scope == "chatgpt.tokens.use.direct") {
                            Err("ChatGPT plan access was not granted.".into())
                        } else {
                            save_account(&ChatGptAccount { email: claims.email, subject: claims.sub, client_id, access_token: exchange.access_token, refresh_token: exchange.refresh_token, id_token: exchange.id_token, expires_at: now() + exchange.expires_in.unwrap_or(3600), scopes }).map(|_| ())
                        }
                    }
                    Err(error) => Err(error),
                }
            })()
        };
        let payload = match result { Ok(()) => serde_json::json!({"ok":true}), Err(error) => serde_json::json!({"error":error}) };
        let _ = task_app.emit("rai://chatgpt-auth", payload);
    });
    Ok(())
}

pub async fn access_token_async() -> Result<Option<String>, String> {
    let Some(mut account) = load_account()? else { return Ok(None); };
    if account.expires_at > now() + 60 {
        return Ok(Some(account.access_token));
    }
    let Some(refresh_token) = account.refresh_token.clone() else {
        return Err("ChatGPT sign-in expired. Connect the account again.".into());
    };
    let token = Client::new()
        .post(TOKEN_ENDPOINT)
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", account.client_id.as_str()),
            ("refresh_token", refresh_token.as_str()),
            ("resource", RESOURCE),
        ])
        .send().await.map_err(|e| e.to_string())?
        .error_for_status().map_err(|e| e.to_string())?
        .json::<TokenResponse>().await.map_err(|e| e.to_string())?;
    account.access_token = token.access_token;
    if token.refresh_token.is_some() {
        account.refresh_token = token.refresh_token;
    }
    account.expires_at = now() + token.expires_in.unwrap_or(3600);
    save_account(&account)?;
    Ok(Some(account.access_token))
}
