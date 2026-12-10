//! Multi-account metadata, anonymized fingerprints, extra local profile directories, and switched-account snapshots.
//!
//! Stored in `<state_dir>/accounts.json` (`schema: 1`, `0700/0600`) instead of `preferences.json` so 5.x preference
//! parity stays untouched. Never persists raw emails, OAuth tokens, or API keys: every cross-device account identity
//! is a local one-way SHA-256 prefix (`acct:<12hex>`, `key:<12hex>`, `team:<12hex>`, `org:<12hex>`, or `dev:<12hex>`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::database::{Database, Mode, Value};
use crate::files::{self, paths};
use crate::json::{Json, Object};
use crate::runtime::Runtime;
use crate::{cursor, object, platform, py};

pub const MULTI_DIR_SERVICES: [&str; 2] = ["chatgpt", "claude-subscription"];
pub const SNAPSHOT_TTL_SECS: f64 = 14.0 * 86400.0;
const SNAPSHOT_THROTTLE_SECS: f64 = 60.0;
const MAX_SNAPSHOTS_PER_SERVICE: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub id: String,
    pub label: String,
    pub path: String,
}

#[derive(Clone, Debug)]
pub struct AccountSnapshot {
    pub fingerprint: String,
    pub label: String,
    pub captured_at: f64,
    pub value: String,
    pub percent: Option<f64>,
    pub level: String,
    pub share_level: Option<String>,
    pub detail: Option<String>,
    pub gauges: Vec<Json>,
    pub details: Vec<Json>,
}

fn file_path(state: &Path) -> PathBuf {
    state.join("accounts.json")
}

pub fn valid_label(value: &str) -> bool {
    let trimmed = value.trim();
    let count = trimmed.chars().count();
    (1..=24).contains(&count) && trimmed.chars().all(|c| !((c as u32) < 0x20 || c as u32 == 0x7F || c == '|'))
}

pub fn is_valid_id(value: &str) -> bool {
    value.len() == 8 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn is_valid_fingerprint(value: &str) -> bool {
    let Some((prefix, rest)) = value.split_once(':') else { return false };
    matches!(prefix, "acct" | "key" | "team" | "org" | "dir" | "dev")
        && (6..=24).contains(&rest.len())
        && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Deterministic, irreversible 12-hex-char fingerprint for cross-device account/team/org deduplication.
pub fn hash_fingerprint(prefix: &str, scope: &str, raw: &str) -> String {
    let normalized = raw.trim().to_ascii_lowercase();
    let digest = py::sha256_hex(format!("{scope}\0{normalized}").as_bytes());
    format!("{prefix}:{}", &digest[..12])
}

/// Case-sensitive deterministic fingerprint for raw API secrets (`R14-12`): keys differing only in case stay distinct.
pub fn hash_fingerprint_exact(prefix: &str, scope: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    let digest = py::sha256_hex(format!("{scope}\0{trimmed}").as_bytes());
    format!("{prefix}:{}", &digest[..12])
}

/// Stable fingerprint for an API key (or MiniMax subscription key): respects Grok Team ID & Qoder Org ID dedup,
/// while keeping raw API secrets case-sensitive (`R14-12`).
pub fn api_key_fingerprint(provider: &str, secret: &str, owner: Option<(&str, &str)>) -> Option<String> {
    if let Some((kind, id)) = owner {
        let trimmed = id.trim();
        if !trimmed.is_empty() && matches!(kind, "team" | "org") {
            return Some(hash_fingerprint(kind, provider, trimmed));
        }
    }
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(hash_fingerprint_exact("key", provider, trimmed))
}

/// Stable fingerprint for an OpenCodex proxy ChatGPT account (`R14-14`): shared across panel settings, actions, and Hub.
/// An OpenCodex row as the ChatGPT account it is. OpenCodex's own ids are this install's: `__main__` is the Codex
/// App's sign-in on every computer, whoever it is, and a pooled login is `chatgpt-<time it was added>` (or a name
/// typed for it). The Codex App's own sign-in and the pooled login's ChatGPT account id (OpenCodex's
/// codex-accounts.json, only that field and its token's claims read) tell accounts apart across computers, and as
/// ChatGPT accounts, so one is the same account read directly elsewhere. Without them it is this computer's row.
pub fn opencodex_account_fingerprint(runtime: &Runtime, raw_id: &str, idx: usize) -> String {
    let raw_id = raw_id.trim();
    let row = if raw_id.is_empty() { idx.to_string() } else { raw_id.to_string() };
    // An OpenCodex on another computer: its rows are that computer's sign-ins, which this one's files say nothing
    // about. They go by that OpenCodex (its address) and its own row ids, the same from every computer looking at it
    // (R15-20).
    if !runtime.base_is_local() {
        let base = runtime.base.trim().trim_end_matches('/');
        return hash_fingerprint("dev", "opencodex", &format!("{base}\0{row}"));
    }
    let device_id = runtime.device_id();
    if raw_id == "__main__" {
        let (fp, known) = chatgpt_account_fingerprint(&runtime.codex_home_absolute(), &device_id);
        if known {
            return fp;
        }
    } else if !raw_id.is_empty()
        && let Some(fp) = opencodex_pool_fingerprint(&runtime.ocx_home, raw_id)
    {
        return fp;
    }
    hash_fingerprint("dev", "opencodex", &format!("{device_id}\0{row}"))
}

/// The fingerprint OpenCodex rows had before they went by ChatGPT account, so a name given then still applies.
pub fn opencodex_legacy_fingerprint(raw_id: &str, idx: usize, device_id: &str) -> String {
    let fallback_id = format!("{device_id}:{idx}");
    hash_fingerprint("acct", "opencodex", if raw_id.trim().is_empty() { &fallback_id } else { raw_id })
}

/// OpenCodex's accounts as its cache keeps them: the list in the cached payload, in OpenCodex's order (R15-07).
pub fn opencodex_cached_accounts(runtime: &Runtime) -> Vec<Json> {
    runtime
        .read_cache("accounts")
        .get("payload")
        .and_then(|payload| payload.get("accounts"))
        .and_then(Json::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The fingerprint of the OpenCodex account in use (the one pinned, else the first), None with none cached.
pub fn opencodex_current_fingerprint(runtime: &Runtime) -> Option<String> {
    let accounts = opencodex_cached_accounts(runtime);
    let pinned = runtime
        .read_cache("active")
        .get("payload")
        .and_then(|payload| payload.get("pinnedAccountId"))
        .and_then(Json::as_str)
        .map(String::from);
    let (idx, row) = pinned
        .as_deref()
        .and_then(|id| accounts.iter().enumerate().find(|(_, row)| row.get("id").and_then(Json::as_str) == Some(id)))
        .or_else(|| accounts.iter().enumerate().next())?;
    Some(opencodex_account_fingerprint(runtime, row.get("id").and_then(Json::as_str).unwrap_or(""), idx))
}

/// The fingerprints the cached OpenCodex rows now going by `fingerprint` had before (R14-14), in OpenCodex's order:
/// two rows can be one ChatGPT account (the Codex App's sign-in and a pooled login of it), each with a name of its own
/// from then (R17-14).
fn opencodex_legacy_of(runtime: &Runtime, fingerprint: &str) -> Vec<String> {
    let device_id = runtime.device_id();
    let mut legacy: Vec<String> = Vec::new();
    for (idx, row) in opencodex_cached_accounts(runtime).iter().enumerate() {
        let raw_id = row.get("id").and_then(Json::as_str).unwrap_or("");
        if opencodex_account_fingerprint(runtime, raw_id, idx) != fingerprint {
            continue;
        }
        let old = opencodex_legacy_fingerprint(raw_id, idx, &device_id);
        if old != fingerprint && !legacy.contains(&old) {
            legacy.push(old);
        }
    }
    legacy
}

/// An OpenCodex row's alias: its own, else the first one given a row of its account before rows went by ChatGPT
/// account.
pub fn opencodex_alias(runtime: &Runtime, fingerprint: &str) -> Option<String> {
    let state = Path::new(&runtime.state_dir);
    alias(state, "chatgpt", fingerprint)
        .or_else(|| opencodex_legacy_of(runtime, fingerprint).iter().find_map(|legacy| alias(state, "chatgpt", legacy)))
}

/// Names (or, with an empty or no label, unnames) an OpenCodex row, dropping the names its account's rows had before
/// they went by ChatGPT account: those would otherwise show again once this one is cleared (R15-07, R17-14).
pub fn set_opencodex_alias(runtime: &Runtime, fingerprint: &str, label: Option<&str>) -> Result<(), String> {
    let state = Path::new(&runtime.state_dir);
    set_alias(state, "chatgpt", fingerprint, label)?;
    for legacy in opencodex_legacy_of(runtime, fingerprint) {
        if alias(state, "chatgpt", &legacy).is_some() {
            set_alias(state, "chatgpt", &legacy, None)?;
        }
    }
    Ok(())
}

/// A pooled OpenCodex login's ChatGPT account, from OpenCodex's own ledger of them.
fn opencodex_pool_fingerprint(ocx_home: &str, raw_id: &str) -> Option<String> {
    let root = Json::parse(&std::fs::read(Path::new(ocx_home).join("codex-accounts.json")).ok()?).ok()?;
    let entry = root.get(raw_id)?.as_object()?;
    if entry.get("deletedAt").is_some_and(Json::is_truthy) {
        return None;
    }
    let credential = entry.get("credential")?.as_object()?;
    let account = credential.get("chatgptAccountId")?.as_str()?.trim();
    if account.is_empty() {
        return None;
    }
    let mut tokens = Object::new();
    if let Some(token) = credential.get("accessToken") {
        tokens.insert("access_token", token.clone());
    }
    Some(hash_fingerprint(
        "acct",
        "chatgpt",
        &match chatgpt_workspace_member(&tokens, account) {
            Some(user) => format!("{account}:{user}"),
            None => account.to_string(),
        },
    ))
}

/// Extracts a string claim from a JWT payload without verifying signatures or keeping the token.
pub fn jwt_claim(token: &str, claim: &str) -> Option<String> {
    let payload_b64 = token.split('.').nth(1)?;
    let bytes = cursor::base64_decode(payload_b64)?;
    let obj = Json::parse(&bytes).ok()?.as_object()?.clone();
    if let Some(val) = obj.get(claim).and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        return Some(val.to_string());
    }
    // OpenAI ID/access tokens nest chatgpt_account_id / chatgpt_user_id inside https://api.openai.com/auth.
    obj.get("https://api.openai.com/auth")
        .and_then(Json::as_object)
        .and_then(|auth| auth.get(claim))
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Local ChatGPT (`CODEX_HOME/auth.json`) account fingerprint: `(fingerprint, authentic)`.
pub fn chatgpt_account_fingerprint(codex_home: &str, device_id: &str) -> (String, bool) {
    let path = Path::new(codex_home).join("auth.json");
    if let Ok(bytes) = std::fs::read(&path)
        && let Ok(Json::Object(root)) = Json::parse(&bytes)
    {
        let tokens = root.get("tokens").and_then(Json::as_object);
        let candidate = tokens
            .and_then(|t| t.get("account_id").and_then(Json::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| {
                tokens.and_then(|t| t.get("id_token").and_then(Json::as_str)).and_then(|jwt| {
                    jwt_claim(jwt, "chatgpt_account_id")
                        .or_else(|| jwt_claim(jwt, "chatgpt_user_id"))
                        .or_else(|| jwt_claim(jwt, "sub"))
                })
            })
            .or_else(|| {
                tokens.and_then(|t| t.get("access_token").and_then(Json::as_str)).and_then(|jwt| {
                    jwt_claim(jwt, "chatgpt_account_id")
                        .or_else(|| jwt_claim(jwt, "chatgpt_user_id"))
                        .or_else(|| jwt_claim(jwt, "sub"))
                })
            });
        if let Some(raw_id) = candidate {
            let raw_id = match tokens.and_then(|tokens| chatgpt_workspace_member(tokens, &raw_id)) {
                Some(user) => format!("{raw_id}:{user}"),
                None => raw_id,
            };
            return (hash_fingerprint("acct", "chatgpt", &raw_id), true);
        }
    }
    (hash_fingerprint("dev", "chatgpt", &format!("{device_id}\0{codex_home}")), false)
}

/// In a ChatGPT workspace (Team, Business, Enterprise, Edu) the account id is the workspace's, the same for every
/// member, while each member has their own Codex limits: the member's user id then tells two people apart. A personal
/// plan's account id is that person's alone, so it stays as it was (and so do the fingerprints already kept).
/// The plan comes from the token that speaks for the workspace signed in now: switching workspace in the Codex App
/// writes a new access token and account id but keeps the old id token until it is refreshed.
fn chatgpt_workspace_member(tokens: &Object, account: &str) -> Option<String> {
    // Codex's personal plans (PlanType in codex-rs/protocol); every other plan is a workspace's.
    const PERSONAL: [&str; 6] = ["free", "go", "plus", "pro", "prolite", "promax"];
    let claims: Vec<&str> = ["access_token", "id_token"].iter().filter_map(|name| tokens.get(name)?.as_str()).collect();
    // The plan said by a token for the workspace signed in now, else by any (a token for it that doesn't say its plan
    // is no answer; R15-26).
    let plan = claims
        .iter()
        .filter(|jwt| jwt_claim(jwt, "chatgpt_account_id").is_some_and(|id| id == account))
        .find_map(|jwt| jwt_claim(jwt, "chatgpt_plan_type"))
        .or_else(|| claims.iter().find_map(|jwt| jwt_claim(jwt, "chatgpt_plan_type")))?
        .to_ascii_lowercase();
    if PERSONAL.contains(&plan.as_str()) {
        return None;
    }
    claims.iter().find_map(|jwt| jwt_claim(jwt, "chatgpt_user_id").or_else(|| jwt_claim(jwt, "user_id")))
}

/// Local Claude (`CLAUDE_CONFIG_DIR/.claude.json` or `~/.claude.json`) account fingerprint: `(fingerprint, authentic)`.
pub fn claude_account_fingerprint(home: &str, config_dir: Option<&str>, device_id: &str) -> (String, bool) {
    if let Some((id, _)) = claude_sign_in(home, config_dir) {
        return (hash_fingerprint("acct", "claude-subscription", &id), true);
    }
    // An empty or blank folder is none, as claude_sign_in and own_config_dir read it (R17-15).
    let scope_tail = config_dir.map(str::trim).filter(|dir| !dir.is_empty()).unwrap_or("default");
    (hash_fingerprint("dev", "claude-subscription", &format!("{device_id}\0{scope_tail}")), false)
}

/// Claude Code's sign-in, from the first of its files that says whose it is: the account's id and its address, if
/// the file has one. The fingerprint and the address shown come from the same file (R15-26).
fn claude_sign_in(home: &str, config_dir: Option<&str>) -> Option<(String, Option<String>)> {
    let mut candidates = Vec::new();
    if let Some(dir) = config_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let base = paths::expand_user(dir);
        candidates.push(base.join(".claude.json"));
        candidates.push(base.join("claude.json"));
    } else {
        candidates.push(Path::new(home).join(".claude.json"));
        candidates.push(Path::new(home).join(".claude").join(".claude.json"));
    }
    candidates.iter().find_map(|path| {
        let Json::Object(root) = Json::parse(&std::fs::read(path).ok()?).ok()? else { return None };
        let oauth = root.get("oauthAccount").and_then(Json::as_object);
        let raw_id = oauth
            .and_then(|acc| {
                let org = acc.get("organizationUuid").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty());
                let user = acc.get("accountUuid").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty());
                match (org, user) {
                    (Some(o), Some(u)) => Some(format!("{o}:{u}")),
                    (Some(o), None) => Some(o.to_string()),
                    (None, Some(u)) => Some(u.to_string()),
                    (None, None) => None,
                }
            })
            .or_else(|| {
                root.get("userID").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
            })?;
        let email = oauth.and_then(|acc| acc.get("emailAddress")).and_then(Json::as_str).map(String::from);
        Some((raw_id, email))
    })
}

/// Local Cursor (`state.vscdb` / `~/.config/cursor/auth.json`) account fingerprint without prompting Keychain.
/// One value of Cursor's own state database, read without prompting the Keychain; None when it isn't there.
fn cursor_state_value(home: &str, environment: &HashMap<String, String>, key: &str) -> Option<String> {
    let app_db = Path::new(&cursor::app_root(home, environment)).join("state.vscdb");
    if !app_db.is_file() {
        return None;
    }
    let resolved = paths::resolve(&app_db).unwrap_or(app_db.clone());
    let resolved_s = resolved.to_string_lossy().into_owned();
    let try_open = |immutable: bool| -> Option<Option<Value>> {
        let uri = crate::database::file_uri(&resolved_s, if immutable { "immutable=1" } else { "mode=ro" });
        let db = Database::open(Path::new(&uri), 1.0, Mode::ReadOnlyUri).ok()?;
        let row = db.first("SELECT value FROM ItemTable WHERE key=? LIMIT 1", &[Value::Text(key.into())]).ok()?;
        Some(row.and_then(|r| r.into_iter().next()))
    };
    let val = match try_open(false) {
        Some(v) => v,
        None => {
            if ["-wal", "-shm"].iter().any(|s| Path::new(&format!("{resolved_s}{s}")).exists()) {
                return None;
            }
            try_open(true)?
        }
    };
    match val? {
        Value::Text(t) => Some(t.trim().to_string()).filter(|s| !s.is_empty()),
        // Cursor writes some values as UTF-16LE blobs, as its token reader knows (R15-26).
        Value::Blob(b) => Some(cursor::blob_text(&b).trim().to_string()).filter(|s| !s.is_empty()),
        _ => None,
    }
}

pub fn cursor_account_fingerprint(
    home: &str,
    environment: &HashMap<String, String>,
    device_id: &str,
) -> (String, bool) {
    let app_db = Path::new(&cursor::app_root(home, environment)).join("state.vscdb");
    if app_db.is_file() {
        let read_key = |key: &str| -> Option<String> { cursor_state_value(home, environment, key) };
        if let Some(email) = read_key("cursorAuth/cachedEmail") {
            return (hash_fingerprint("acct", "cursor-subscription", &email), true);
        }
        if let Some(token) = read_key("cursorAuth/accessToken")
            && !token.starts_with("cursor-safe-storage:")
            && let Some(sub) = jwt_claim(&token, "sub")
        {
            return (hash_fingerprint("acct", "cursor-subscription", &sub), true);
        }
    }
    let cli_path = cursor::cli_auth(home, environment);
    if let Ok(bytes) = std::fs::read(&cli_path)
        && let Ok(Json::Object(obj)) = Json::parse(&bytes)
        && let Some(token) = obj.get("accessToken").and_then(Json::as_str)
        && let Some(sub) = jwt_claim(token, "sub")
    {
        return (hash_fingerprint("acct", "cursor-subscription", &sub), true);
    }
    (hash_fingerprint("dev", "cursor-subscription", device_id), false)
}

/// Resolves the anonymized fingerprint for a subscription service on this machine.
pub fn subscription_fingerprint(runtime: &Runtime, service: &str, dir_override: Option<&str>) -> (String, bool) {
    let device_id = runtime.device_id();
    match service {
        "chatgpt" => {
            let home = dir_override.map(String::from).unwrap_or_else(|| runtime.codex_home_absolute());
            chatgpt_account_fingerprint(&home, &device_id)
        }
        "claude-subscription" => {
            // The account the last reading came from when it said (the App's own sign-in), else Claude Code's.
            if dir_override.is_none()
                && let Some(fp) = named_account(runtime, "claude_subscription")
            {
                return (fp, true);
            }
            let env_dir = runtime.environment.get("CLAUDE_CONFIG_DIR").map(String::as_str);
            claude_account_fingerprint(&runtime.home, dir_override.or(env_dir), &device_id)
        }
        "cursor-subscription" => cursor_account_fingerprint(&runtime.home, &runtime.environment, &device_id),
        // The account the last reading named: Antigravity says it when asked, Qoder writes it beside its usage.
        "gemini-subscription" | "qoder-subscription" => named_account(
            runtime,
            if service == "qoder-subscription" { "qoder_subscription" } else { "gemini_subscription" },
        )
        .map_or_else(|| (hash_fingerprint("dev", service, &device_id), false), |fp| (fp, true)),
        _ => (hash_fingerprint("dev", service, &device_id), false),
    }
}

/// The longest a service's name for an account (its address with most of it hidden) is shown: room for a long domain,
/// which an alias's 24 characters are not (R15-19).
const HINT_CHARS: usize = 48;

/// Whether text is an e-mail address: something before one @ and a domain after it, no spaces. "@x.com" or "user@"
/// is no address to name an account by (R15-26).
pub fn is_address(text: &str) -> bool {
    let text = text.trim();
    text.split_once('@').is_some_and(|(name, domain)| {
        !name.is_empty() && !domain.is_empty() && !domain.contains('@') && !text.chars().any(char::is_whitespace)
    })
}

/// An address with most of it hidden (go7…@gmail.com): enough to tell two of someone's accounts apart on screen.
pub fn hidden_address(email: &str) -> String {
    let (name, domain) = email.split_once('@').unwrap_or((email, ""));
    let shown: String = name.chars().take(if name.chars().count() > 4 { 3 } else { 1 }).collect();
    fitted(&format!("{shown}…@{domain}"))
}

/// A hidden address cut to HINT_CHARS at its domain's start, keeping the end that tells domains apart
/// (som…@…ng.example.com).
fn fitted(label: &str) -> String {
    if label.chars().count() <= HINT_CHARS {
        return label.to_string();
    }
    let Some((name, domain)) = label.split_once('@') else { return label.chars().take(HINT_CHARS).collect() };
    let room = HINT_CHARS.saturating_sub(name.chars().count() + 2);
    let skip = domain.chars().count().saturating_sub(room);
    format!("{name}@…{}", domain.chars().skip(skip).collect::<String>())
}

/// A name a service gave an account, fit to show: no longer than HINT_CHARS, no control characters or |.
fn valid_hint(value: &str) -> bool {
    let count = value.trim().chars().count();
    (1..=HINT_CHARS).contains(&count) && value.chars().all(|c| !((c as u32) < 0x20 || c as u32 == 0x7F || c == '|'))
}

/// The account a reading named itself (Gemini's from Antigravity, Qoder's from its log), as its cache keeps it.
fn named_account(runtime: &Runtime, cache: &str) -> Option<String> {
    runtime
        .read_cache(cache)
        .get("payload")
        .and_then(|p| p.get("accountFp"))
        .and_then(Json::as_str)
        .filter(|fp| is_valid_fingerprint(fp) && fp.starts_with("acct:"))
        .map(String::from)
}

/// How the signed-in account reads on this computer when it has no alias, if the service says (Gemini's address with
/// most of it hidden): a switched-away account then shows as that rather than this computer's name.
pub fn account_hint(runtime: &Runtime, service: &str) -> Option<String> {
    let address = match service {
        "gemini-subscription" | "qoder-subscription" => {
            let cache = if service == "qoder-subscription" { "qoder_subscription" } else { "gemini_subscription" };
            return runtime
                .read_cache(cache)
                .get("payload")
                .and_then(|p| p.get("accountLabel"))
                .and_then(Json::as_str)
                .map(|label| fitted(label.trim()))
                .filter(|label| valid_hint(label));
        }
        // Claude Code's sign-in (its folder's .claude.json), as its fingerprint reads it; not when the figures are
        // the App's and it is signed in to another account, whose address nothing on this computer says.
        "claude-subscription" => {
            if let Some(named) = named_account(runtime, "claude_subscription") {
                let env_dir = runtime.environment.get("CLAUDE_CONFIG_DIR").map(String::as_str);
                let (code_fp, _) = claude_account_fingerprint(&runtime.home, env_dir, &runtime.device_id());
                if named != code_fp {
                    return None;
                }
            }
            let env_dir = runtime.environment.get("CLAUDE_CONFIG_DIR").map(String::as_str);
            claude_sign_in(&runtime.home, env_dir)?.1
        }
        // The ChatGPT client's sign-in, from its id token; OpenCodex's accounts have names of their own.
        "chatgpt" if runtime.chatgpt_source() != "proxy" => {
            let root =
                Json::parse(&std::fs::read(Path::new(&runtime.codex_home_absolute()).join("auth.json")).ok()?).ok()?;
            let token = root.get("tokens")?.get("id_token")?.as_str()?.to_string();
            jwt_claim(&token, "email")
        }
        "cursor-subscription" => cursor_state_value(&runtime.home, &runtime.environment, "cursorAuth/cachedEmail"),
        _ => None,
    }?;
    let address = address.trim();
    is_address(address).then(|| hidden_address(address)).filter(|label| valid_hint(label))
}

pub fn load(state: &Path) -> Object {
    let empty = object! {
        "schema" => 1,
        "aliases" => Object::new(),
        "directories" => Object::new(),
        "snapshots" => Object::new(),
        "active" => Object::new(),
    };
    let Some(raw) = std::fs::read(file_path(state))
        .ok()
        .and_then(|bytes| Json::parse(&bytes).ok())
        .and_then(|v| v.as_object().cloned())
        .filter(|obj| obj.get("schema") == Some(&Json::Int(1)))
    else {
        return empty;
    };
    let mut aliases = Object::new();
    if let Some(map) = raw.get("aliases").and_then(Json::as_object) {
        for (service, inner) in map.iter() {
            let Some(inner_map) = inner.as_object() else { continue };
            let mut clean = Object::new();
            for (fp, label) in inner_map.iter() {
                if is_valid_fingerprint(fp)
                    && let Some(s) = label.as_str().map(str::trim)
                    && valid_label(s)
                {
                    clean.insert(fp.clone(), s);
                }
            }
            if !clean.is_empty() {
                aliases.insert(service.clone(), Json::Object(clean));
            }
        }
    }
    let mut directories = Object::new();
    if let Some(map) = raw.get("directories").and_then(Json::as_object) {
        for (service, rows) in map.iter() {
            if !MULTI_DIR_SERVICES.contains(&service.as_str()) {
                continue;
            }
            let kept: Vec<Json> = rows
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Json::as_object)
                .filter_map(|row| {
                    let id = row.get("id")?.as_str()?;
                    let label = row.get("label")?.as_str()?.trim();
                    let path = row.get("path")?.as_str()?.trim();
                    if !is_valid_id(id) || !valid_label(label) || path.is_empty() {
                        return None;
                    }
                    Some(object! { "id" => id, "label" => label, "path" => path }.into())
                })
                .collect();
            if !kept.is_empty() {
                directories.insert(service.clone(), Json::Array(kept));
            }
        }
    }
    let mut snapshots = Object::new();
    if let Some(map) = raw.get("snapshots").and_then(Json::as_object) {
        for (service, inner) in map.iter() {
            let Some(inner_map) = inner.as_object() else { continue };
            let mut clean = Object::new();
            for (fp, snap) in inner_map.iter() {
                if is_valid_fingerprint(fp) && snap.as_object().is_some() {
                    clean.insert(fp.clone(), snap.clone());
                }
            }
            if !clean.is_empty() {
                snapshots.insert(service.clone(), Json::Object(clean));
            }
        }
    }
    let mut active = Object::new();
    if let Some(map) = raw.get("active").and_then(Json::as_object) {
        for (service, row) in map.iter() {
            let Some(obj) = row.as_object() else { continue };
            let Some(fp) = obj.get("fingerprint").and_then(Json::as_str).filter(|s| is_valid_fingerprint(s)) else {
                continue;
            };
            let sample_at = obj.get("sampleAt").and_then(Json::number).filter(|v| v.is_finite()).unwrap_or(0.0);
            active.insert(service.clone(), Json::Object(object! { "fingerprint" => fp, "sampleAt" => sample_at }));
        }
    }
    object! {
        "schema" => 1,
        "aliases" => aliases,
        "directories" => directories,
        "snapshots" => snapshots,
        "active" => active,
    }
}

/// Last authentic active account observed for `service` and the sample timestamp it owned (`R14-03`).
/// Falls back to the newest recorded snapshot if `active` was not yet populated.
pub fn active_record(state: &Path, service: &str) -> Option<(String, f64)> {
    let data = load(state);
    if let Some(obj) =
        data.get("active").and_then(Json::as_object).and_then(|m| m.get(service)).and_then(Json::as_object)
        && let Some(fp) = obj.get("fingerprint").and_then(Json::as_str)
    {
        let at = obj.get("sampleAt").and_then(Json::number).unwrap_or(0.0);
        return Some((fp.to_string(), at));
    }
    let per_service =
        data.get("snapshots").and_then(Json::as_object).and_then(|m| m.get(service)).and_then(Json::as_object)?;
    per_service
        .iter()
        .filter_map(|(fp, v)| {
            let at = v.as_object()?.get("capturedAt").and_then(Json::number).unwrap_or(0.0);
            Some((fp.clone(), at))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

fn locked<T>(state: &Path, body: impl FnOnce() -> T) -> T {
    static IN_PROCESS: Mutex<()> = Mutex::new(());
    let _mem = IN_PROCESS.lock().unwrap_or_else(|e| e.into_inner());
    let _ = files::make_directory(state, 0o700);
    platform::set_mode(state, 0o700);
    let _file_lock = platform::lock(&state.join("accounts.lock"), true);
    body()
}

fn save(state: &Path, data: Object) -> Result<(), String> {
    files::make_directory(state, 0o700).map_err(|e| e.to_string())?;
    platform::set_mode(state, 0o700);
    let path = file_path(state);
    files::keep_unreadable(&path, files::schema_one).map_err(|e| e.to_string())?;
    files::replace_atomically(&path, Json::Object(data).serialized().as_bytes(), ".accounts-", || Ok(()))
        .map_err(|e| e.to_string())
}

pub fn alias(state: &Path, service: &str, fingerprint: &str) -> Option<String> {
    load(state)
        .get("aliases")
        .and_then(Json::as_object)
        .and_then(|m| m.get(service))
        .and_then(Json::as_object)
        .and_then(|m| m.get(fingerprint))
        .and_then(Json::as_str)
        .map(String::from)
}

pub fn set_alias(state: &Path, service: &str, fingerprint: &str, label: Option<&str>) -> Result<(), String> {
    if !is_valid_fingerprint(fingerprint) {
        return Err("无效的账号标识".into());
    }
    let cleaned = match label.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => {
            if !valid_label(text) {
                return Err("别名长度需为 1 到 24 个字符，不能包含控制字符或 |".into());
            }
            Some(text.to_string())
        }
        None => None,
    };
    locked(state, || {
        let mut data = load(state);
        let mut aliases = data.get("aliases").and_then(Json::as_object).cloned().unwrap_or_default();
        let mut inner = aliases.get(service).and_then(Json::as_object).cloned().unwrap_or_default();
        match cleaned {
            Some(text) => {
                inner.insert(fingerprint.to_string(), text);
            }
            None => {
                inner.remove(fingerprint);
            }
        }
        if inner.is_empty() {
            aliases.remove(service);
        } else {
            aliases.insert(service.to_string(), Json::Object(inner));
        }
        data.insert("aliases", Json::Object(aliases));
        save(state, data)
    })
}

pub fn directories(state: &Path, service: &str) -> Vec<DirectoryEntry> {
    load(state)
        .get("directories")
        .and_then(Json::as_object)
        .and_then(|m| m.get(service))
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(Json::as_object)
        .filter_map(|row| {
            Some(DirectoryEntry {
                id: row.get("id")?.as_str()?.to_string(),
                label: row.get("label")?.as_str()?.to_string(),
                path: row.get("path")?.as_str()?.to_string(),
            })
        })
        .collect()
}

pub fn add_directory(state: &Path, service: &str, label: &str, raw_path: &str) -> Result<DirectoryEntry, String> {
    if !MULTI_DIR_SERVICES.contains(&service) {
        return Err("该订阅暂不支持添加额外配置目录".into());
    }
    let trimmed_label = label.trim();
    if !valid_label(trimmed_label) {
        return Err("账号名称需为 1 到 24 个字符，不能包含控制字符或 |".into());
    }
    let expanded = paths::expand_user(raw_path.trim());
    if !expanded.is_dir() {
        return Err("所选路径不是有效目录".into());
    }
    let canonical = paths::resolve(&expanded).unwrap_or(expanded).to_string_lossy().into_owned();
    locked(state, || {
        let mut data = load(state);
        let mut dirs = data.get("directories").and_then(Json::as_object).cloned().unwrap_or_default();
        let mut rows = dirs.get(service).and_then(Json::as_array).cloned().unwrap_or_default();
        for existing in rows.iter().filter_map(Json::as_object) {
            if existing.get("path").and_then(Json::as_str) == Some(canonical.as_str()) {
                return Err("这个账号目录已经添加过".into());
            }
        }
        let id = crate::runtime::random_hex(8);
        let entry = DirectoryEntry { id: id.clone(), label: trimmed_label.to_string(), path: canonical.clone() };
        rows.push(object! { "id" => id, "label" => trimmed_label, "path" => canonical }.into());
        dirs.insert(service.to_string(), Json::Array(rows));
        data.insert("directories", Json::Object(dirs));
        save(state, data)?;
        Ok(entry)
    })
}

pub fn rename_directory(state: &Path, service: &str, id: &str, label: &str) -> Result<(), String> {
    let trimmed = label.trim();
    if !valid_label(trimmed) {
        return Err("账号名称需为 1 到 24 个字符，不能包含控制字符或 |".into());
    }
    locked(state, || {
        let mut data = load(state);
        let mut dirs = data.get("directories").and_then(Json::as_object).cloned().unwrap_or_default();
        let mut rows = dirs.get(service).and_then(Json::as_array).cloned().unwrap_or_default();
        let mut found = false;
        for row in &mut rows {
            if let Some(obj) = row.as_object_mut()
                && obj.get("id").and_then(Json::as_str) == Some(id)
            {
                obj.insert("label", trimmed);
                found = true;
                break;
            }
        }
        if !found {
            return Err("未找到该账号目录".into());
        }
        dirs.insert(service.to_string(), Json::Array(rows));
        data.insert("directories", Json::Object(dirs));
        save(state, data)
    })
}

pub fn remove_directory(state: &Path, service: &str, id: &str) -> Result<(), String> {
    locked(state, || {
        let mut data = load(state);
        let mut dirs = data.get("directories").and_then(Json::as_object).cloned().unwrap_or_default();
        let rows: Vec<Json> = dirs
            .get(service)
            .and_then(Json::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row.as_object().and_then(|o| o.get("id")).and_then(Json::as_str) != Some(id))
            .collect();
        if rows.is_empty() {
            dirs.remove(service);
        } else {
            dirs.insert(service.to_string(), Json::Array(rows));
        }
        data.insert("directories", Json::Object(dirs));
        save(state, data)
    })
}

/// Records an authentic active account's redacted summary so switching accounts in a single-login client preserves
/// the previous account's latest known reading as a timestamped snapshot instead of silently discarding it.
pub fn record_snapshot(state: &Path, service: &str, snap: &AccountSnapshot) {
    if !snap.fingerprint.starts_with("acct:") || snap.value.trim().is_empty() {
        return;
    }
    locked(state, || {
        let mut data = load(state);
        let mut all = data.get("snapshots").and_then(Json::as_object).cloned().unwrap_or_default();
        let mut per_service = all.get(service).and_then(Json::as_object).cloned().unwrap_or_default();
        if let Some(prev) = per_service.get(&snap.fingerprint).and_then(Json::as_object) {
            let prev_at = prev.get("capturedAt").and_then(Json::number).unwrap_or(0.0);
            let same_val = prev.get("value").and_then(Json::as_str) == Some(snap.value.as_str());
            let same_active = data
                .get("active")
                .and_then(Json::as_object)
                .and_then(|m| m.get(service))
                .and_then(Json::as_object)
                .and_then(|o| o.get("fingerprint"))
                .and_then(Json::as_str)
                == Some(snap.fingerprint.as_str());
            if same_val && same_active && (snap.captured_at - prev_at).abs() < SNAPSHOT_THROTTLE_SECS {
                return;
            }
        }
        let mut obj = object! {
            "fingerprint" => snap.fingerprint.as_str(),
            "label" => snap.label.as_str(),
            "capturedAt" => snap.captured_at,
            "value" => snap.value.as_str(),
            "level" => snap.level.as_str(),
        };
        if let Some(pct) = snap.percent {
            obj.insert("percent", pct);
        }
        if let Some(sl) = snap.share_level.as_deref() {
            obj.insert("shareLevel", sl);
        }
        if let Some(d) = snap.detail.as_deref() {
            obj.insert("detail", d);
        }
        if !snap.gauges.is_empty() {
            obj.insert("gauges", Json::Array(snap.gauges.clone()));
        }
        if !snap.details.is_empty() {
            obj.insert("details", Json::Array(snap.details.clone()));
        }
        per_service.insert(snap.fingerprint.clone(), Json::Object(obj));

        // Bound stored snapshots per service (keep newest N).
        if per_service.len() > MAX_SNAPSHOTS_PER_SERVICE {
            let mut by_age: Vec<(String, f64)> = per_service
                .iter()
                .map(|(k, v)| {
                    (k.clone(), v.as_object().and_then(|o| o.get("capturedAt")).and_then(Json::number).unwrap_or(0.0))
                })
                .collect();
            by_age.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (old_k, _) in by_age.into_iter().skip(MAX_SNAPSHOTS_PER_SERVICE) {
                per_service.remove(&old_k);
            }
        }
        all.insert(service.to_string(), Json::Object(per_service));
        data.insert("snapshots", Json::Object(all));
        let mut active = data.get("active").and_then(Json::as_object).cloned().unwrap_or_default();
        active.insert(
            service.to_string(),
            Json::Object(object! { "fingerprint" => snap.fingerprint.as_str(), "sampleAt" => snap.captured_at }),
        );
        data.insert("active", Json::Object(active));
        let _ = save(state, data);
    });
}

/// Returns non-active, non-expired historical account snapshots for `service` (empty when only 1 account has been seen).
pub fn other_snapshots(
    state: &Path,
    service: &str,
    active_fingerprints: &HashSet<String>,
    moment: f64,
) -> Vec<AccountSnapshot> {
    let data = load(state);
    let aliases = data.get("aliases").and_then(Json::as_object).and_then(|m| m.get(service)).and_then(Json::as_object);
    let Some(per_service) =
        data.get("snapshots").and_then(Json::as_object).and_then(|m| m.get(service)).and_then(Json::as_object)
    else {
        return Vec::new();
    };
    // A reading that only knows this computer (`dev:`) and one that knows the account are not two accounts: before a
    // service named its account (an older Starmeter, an Antigravity or Qoder that didn't say), its figures went by the
    // computer. So with the account known, the computer's old snapshot is no switched-away account, and with it unknown
    // now, a known account's snapshot can't be said to be switched away from either.
    let device_kind = |fp: &str| fp.starts_with("dev:");
    let known_now = active_fingerprints.iter().any(|fp| !device_kind(fp));
    let unknown_now = active_fingerprints.iter().any(|fp| device_kind(fp));
    let mut out = Vec::new();
    for (fp, raw) in per_service.iter() {
        if active_fingerprints.contains(fp)
            || (device_kind(fp) && known_now)
            || (!device_kind(fp) && !known_now && unknown_now)
        {
            continue;
        }
        let Some(obj) = raw.as_object() else { continue };
        let captured_at = obj.get("capturedAt").and_then(Json::number).unwrap_or(0.0);
        if captured_at <= 0.0 || moment - captured_at > SNAPSHOT_TTL_SECS {
            continue;
        }
        let label = aliases
            .and_then(|m| m.get(fp))
            .and_then(Json::as_str)
            .or_else(|| obj.get("label").and_then(Json::as_str).filter(|s| !s.is_empty()))
            .unwrap_or("历史账号")
            .to_string();
        out.push(AccountSnapshot {
            fingerprint: fp.clone(),
            label,
            captured_at,
            value: obj.get("value").and_then(Json::as_str).unwrap_or("").to_string(),
            percent: obj.get("percent").and_then(Json::number),
            level: obj.get("level").and_then(Json::as_str).unwrap_or("normal").to_string(),
            share_level: obj.get("shareLevel").and_then(Json::as_str).map(String::from),
            detail: obj.get("detail").and_then(Json::as_str).map(String::from),
            gauges: obj.get("gauges").and_then(Json::as_array).cloned().unwrap_or_default(),
            details: obj.get("details").and_then(Json::as_array).cloned().unwrap_or_default(),
        });
    }
    out.sort_by(|a, b| b.captured_at.total_cmp(&a.captured_at));
    out
}

/// Read, changed and written under the same lock as every other change, so one made meanwhile isn't lost (R15-26).
pub fn remove_snapshot(state: &Path, service: &str, fingerprint: &str) -> Result<(), String> {
    locked(state, || {
        let mut data = load(state);
        let mut all = data.get("snapshots").and_then(Json::as_object).cloned().unwrap_or_default();
        if let Some(mut per) = all.get(service).and_then(Json::as_object).cloned() {
            per.remove(fingerprint);
            if per.is_empty() {
                all.remove(service);
            } else {
                all.insert(service.to_string(), Json::Object(per));
            }
            data.insert("snapshots", Json::Object(all));
            save(state, data)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("starmeter-multi-acct-{tag}-{}", crate::runtime::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn claudes_and_chatgpts_accounts_go_by_their_hidden_addresses() {
        let dir = temp_dir("hints");
        let home = dir.join("home");
        let codex = dir.join("codex");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&codex).unwrap();
        let mut runtime = Runtime::new(
            HashMap::from([
                ("CODEX_HOME".to_string(), codex.to_string_lossy().into_owned()),
                ("OCX_STATE_DIR".to_string(), dir.join("state").to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR".to_string(), dir.join("cache").to_string_lossy().into_owned()),
            ]),
            "starmeter-test",
        );
        // This test's own home, never the real one's sign-ins.
        runtime.home = home.to_string_lossy().into_owned();
        assert_eq!(account_hint(&runtime, "claude-subscription"), None);
        std::fs::write(
            Path::new(&runtime.home).join(".claude.json"),
            br#"{"oauthAccount":{"accountUuid":"u1","emailAddress":"claude.person@example.com"}}"#,
        )
        .unwrap();
        assert_eq!(account_hint(&runtime, "claude-subscription").as_deref(), Some("cla…@example.com"));
        // ChatGPT's id token carries its address; only its first letters are shown.
        let claims = crate::dashboard::base64_encode(br#"{"email":"gpt.user@example.org","sub":"x"}"#)
            .trim_end_matches("=")
            .to_string();
        std::fs::write(
            codex.join("auth.json"),
            format!(r#"{{"tokens":{{"account_id":"a1","id_token":"h.{claims}.s"}}}}"#),
        )
        .unwrap();
        if runtime.chatgpt_source() != "proxy" {
            assert_eq!(account_hint(&runtime, "chatgpt").as_deref(), Some("gpt…@example.org"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R15-19: an address with a long domain is still the account's name; one too long to show keeps its domain's end.
    #[test]
    fn a_long_domain_is_still_shown_and_a_very_long_one_keeps_its_end() {
        assert_eq!(hidden_address("someone@privaterelay.appleid.com"), "som…@privaterelay.appleid.com");
        assert_eq!(hidden_address("student@mail.tsinghua.edu.cn"), "stu…@mail.tsinghua.edu.cn");
        let long = hidden_address("someone@a-very-long-department-name.engineering.example-company.com");
        assert_eq!(long.chars().count(), HINT_CHARS);
        assert!(long.starts_with("som…@…") && long.ends_with(".engineering.example-company.com"), "{long}");
        let dir = temp_dir("long-hint");
        let runtime = Runtime::new(
            HashMap::from([
                ("OCX_STATE_DIR".to_string(), dir.join("state").to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR".to_string(), dir.join("cache").to_string_lossy().into_owned()),
            ]),
            "starmeter-test",
        );
        let _ = std::fs::create_dir_all(&runtime.cache_dir);
        let fp = hash_fingerprint("acct", "qoder-subscription", "someone@privaterelay.appleid.com");
        runtime.write_json_cache(
            &runtime.cache_path("qoder_subscription"),
            &Json::Object(object! {
                "schema" => 1, "fetchedAt" => crate::runtime::now(),
                "payload" => object! { "accountFp" => fp.as_str(), "accountLabel" => "som…@privaterelay.appleid.com" },
            }),
        );
        assert_eq!(account_hint(&runtime, "qoder-subscription").as_deref(), Some("som…@privaterelay.appleid.com"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn geminis_account_is_the_one_antigravity_named_at_the_last_reading() {
        let dir = temp_dir("gemini");
        let runtime = Runtime::new(
            HashMap::from([
                ("OCX_STATE_DIR".to_string(), dir.join("state").to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR".to_string(), dir.join("cache").to_string_lossy().into_owned()),
            ]),
            "starmeter-test",
        );
        let _ = std::fs::create_dir_all(&runtime.cache_dir);
        let reading = |payload: Object| {
            runtime.write_json_cache(
                &runtime.cache_path("gemini_subscription"),
                &Json::Object(object! { "schema" => 1, "fetchedAt" => crate::runtime::now(), "payload" => payload }),
            );
        };
        // An Antigravity that didn't say: this computer's, not an account's, so nothing is kept per account.
        reading(object! { "windows" => Json::Array(vec![]) });
        let (fp, known) = subscription_fingerprint(&runtime, "gemini-subscription", None);
        assert!(!known && fp.starts_with("dev:"));
        assert_eq!(account_hint(&runtime, "gemini-subscription"), None);
        // It named an account: that one, its hidden address the name it goes by until it has an alias.
        let a = hash_fingerprint("acct", "gemini-subscription", "a@example.com");
        reading(
            object! { "windows" => Json::Array(vec![]), "accountFp" => a.as_str(), "accountLabel" => "a…@example.com" },
        );
        assert_eq!(subscription_fingerprint(&runtime, "gemini-subscription", None), (a.clone(), true));
        assert_eq!(account_hint(&runtime, "gemini-subscription").as_deref(), Some("a…@example.com"));
        // Switched to another: the other, and the first one's snapshot shows among the switched-away accounts.
        let state = Path::new(&runtime.state_dir);
        let _ = std::fs::create_dir_all(state);
        let now = crate::runtime::now();
        record_snapshot(
            state,
            "gemini-subscription",
            &AccountSnapshot {
                fingerprint: a.clone(),
                label: "a…@example.com".into(),
                captured_at: now - 120.0,
                value: "本周已用 40%".into(),
                percent: Some(40.0),
                level: "normal".into(),
                share_level: None,
                detail: None,
                gauges: vec![],
                details: vec![],
            },
        );
        let b = hash_fingerprint("acct", "gemini-subscription", "b@example.com");
        reading(
            object! { "windows" => Json::Array(vec![]), "accountFp" => b.as_str(), "accountLabel" => "b…@example.com" },
        );
        let active: HashSet<String> =
            [subscription_fingerprint(&runtime, "gemini-subscription", None).0].into_iter().collect();
        let switched = other_snapshots(state, "gemini-subscription", &active, now);
        assert_eq!(switched.len(), 1);
        assert_eq!((switched[0].fingerprint.as_str(), switched[0].label.as_str()), (a.as_str(), "a…@example.com"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn api_key_fingerprint_uses_team_or_org_when_present() {
        let a = api_key_fingerprint("grok", "xai-key-1", Some(("team", "team-42"))).unwrap();
        let b = api_key_fingerprint("grok", "xai-key-2", Some(("team", "TEAM-42"))).unwrap();
        assert_eq!(a, b);
        assert!(a.starts_with("team:"));
        assert!(!a.contains("team-42"));

        let k1 = api_key_fingerprint("deepseek", "sk-secret-1", None).unwrap();
        let k2 = api_key_fingerprint("deepseek", "sk-secret-2", None).unwrap();
        assert_ne!(k1, k2);
        assert!(k1.starts_with("key:"));
        assert!(!k1.contains("sk-secret"));
    }

    #[test]
    fn alias_directory_and_snapshot_round_trip() {
        let state = temp_dir("roundtrip");
        let work_dir = temp_dir("codex-work");

        // Alias CRUD
        set_alias(&state, "claude-subscription", "acct:112233445566", Some("公司")).unwrap();
        assert_eq!(alias(&state, "claude-subscription", "acct:112233445566").as_deref(), Some("公司"));
        set_alias(&state, "claude-subscription", "acct:112233445566", Some("")).unwrap();
        assert_eq!(alias(&state, "claude-subscription", "acct:112233445566"), None);

        // Extra directory CRUD + duplicate rejection
        let added = add_directory(&state, "chatgpt", "工作号", work_dir.to_str().unwrap()).unwrap();
        assert_eq!(directories(&state, "chatgpt").len(), 1);
        assert!(add_directory(&state, "chatgpt", "重复", work_dir.to_str().unwrap()).is_err());
        rename_directory(&state, "chatgpt", &added.id, "公司号").unwrap();
        assert_eq!(directories(&state, "chatgpt")[0].label, "公司号");
        remove_directory(&state, "chatgpt", &added.id).unwrap();
        assert!(directories(&state, "chatgpt").is_empty());

        // Switched-account snapshots
        let now = 1_796_570_000.0;
        record_snapshot(
            &state,
            "claude-subscription",
            &AccountSnapshot {
                fingerprint: "acct:aaaaaaaaaaaa".into(),
                label: "个人".into(),
                captured_at: now - 300.0,
                value: "本周已用 64%".into(),
                percent: Some(64.0),
                level: "normal".into(),
                share_level: None,
                detail: None,
                gauges: vec![],
                details: vec![],
            },
        );
        let active_same: HashSet<String> = ["acct:aaaaaaaaaaaa".into()].into_iter().collect();
        assert!(other_snapshots(&state, "claude-subscription", &active_same, now).is_empty());

        let active_switched: HashSet<String> = ["acct:bbbbbbbbbbbb".into()].into_iter().collect();
        let kept = other_snapshots(&state, "claude-subscription", &active_switched, now);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].label, "个人");
        assert_eq!(kept[0].value, "本周已用 64%");

        remove_snapshot(&state, "claude-subscription", "acct:aaaaaaaaaaaa").unwrap();
        assert!(other_snapshots(&state, "claude-subscription", &active_switched, now).is_empty());

        let _ = std::fs::remove_dir_all(&state);
        let _ = std::fs::remove_dir_all(&work_dir);
    }

    /// A computer's own reading (`dev:`, from before the service named its account) and the account's are the same
    /// account seen two ways, never a switch either way; two known accounts are.
    #[test]
    fn a_reading_by_the_computer_and_one_by_the_account_are_no_switch() {
        let state = temp_dir("ghost");
        let now = crate::runtime::now();
        let snap = |fp: &str| AccountSnapshot {
            fingerprint: fp.into(),
            label: String::new(),
            captured_at: now - 60.0,
            value: "本周已用 53%".into(),
            percent: Some(53.0),
            level: "normal".into(),
            share_level: None,
            detail: None,
            gauges: vec![],
            details: vec![],
        };
        let shown = |active: &[&str]| -> Vec<String> {
            let active: HashSet<String> = active.iter().map(|fp| fp.to_string()).collect();
            other_snapshots(&state, "gemini-subscription", &active, now).into_iter().map(|s| s.fingerprint).collect()
        };
        record_snapshot(&state, "gemini-subscription", &snap("dev:aaaaaaaaaaaa"));
        record_snapshot(&state, "gemini-subscription", &snap("acct:bbbbbbbbbbbb"));
        // A computer's own reading may be in the file whether or not `record_snapshot` keeps one (an older Starmeter
        // wrote it): put there as it would be, so the first check has a reading to leave out (R15-28).
        let mut data = load(&state);
        let mut snapshots = data.get("snapshots").and_then(Json::as_object).cloned().unwrap_or_default();
        let mut gemini = snapshots.get("gemini-subscription").and_then(Json::as_object).cloned().unwrap_or_default();
        gemini.insert(
            "dev:aaaaaaaaaaaa",
            object! {
                "fingerprint" => "dev:aaaaaaaaaaaa", "label" => "", "capturedAt" => now - 60.0,
                "value" => "本周已用 53%", "percent" => 53.0, "level" => "normal",
            },
        );
        snapshots.insert("gemini-subscription", gemini);
        data.insert("snapshots", snapshots);
        save(&state, data).unwrap();
        // Both are there, seen when nothing is known now.
        let mut both = shown(&[]);
        both.sort();
        assert_eq!(both, vec!["acct:bbbbbbbbbbbb".to_string(), "dev:aaaaaaaaaaaa".to_string()]);
        // The account known now: the computer's old reading is no other account.
        assert!(shown(&["acct:bbbbbbbbbbbb"]).is_empty());
        // Known only by the computer now (an older Starmeter beside a newer one): the account's reading isn't another.
        assert!(shown(&["dev:aaaaaaaaaaaa"]).is_empty());
        // Another known account now: the first one was switched away from.
        assert_eq!(shown(&["acct:cccccccccccc"]), vec!["acct:bbbbbbbbbbbb".to_string()]);
        let _ = std::fs::remove_dir_all(&state);
    }

    /// OpenCodex's own row ids say nothing about the account: `__main__` on every computer, `chatgpt-<time>` per
    /// install. Its rows go by ChatGPT account instead: the Codex App's sign-in for `__main__`, the pooled login's
    /// ChatGPT account id for the rest, so one account on two computers is one and two people's App rows are two.
    #[test]
    fn opencodex_rows_go_by_the_chatgpt_account_not_opencodexs_ids() {
        let computer = |tag: &str, app_account: &str, pooled: &[(&str, &str)]| {
            let dir = temp_dir(tag);
            let (codex, ocx) = (dir.join("codex"), dir.join("ocx"));
            std::fs::create_dir_all(&codex).unwrap();
            std::fs::create_dir_all(&ocx).unwrap();
            std::fs::write(codex.join("auth.json"), format!(r#"{{"tokens":{{"account_id":"{app_account}"}}}}"#))
                .unwrap();
            let ledger: Vec<String> = pooled
                .iter()
                .map(|(id, account)| {
                    format!(r#""{id}":{{"credential":{{"chatgptAccountId":"{account}"}},"generation":1}}"#)
                })
                .collect();
            std::fs::write(ocx.join("codex-accounts.json"), format!("{{{}}}", ledger.join(","))).unwrap();
            let runtime = Runtime::new(
                HashMap::from([
                    ("OCX_STATE_DIR".to_string(), dir.join("state").to_string_lossy().into_owned()),
                    ("OCX_CACHE_DIR".to_string(), dir.join("cache").to_string_lossy().into_owned()),
                    ("CODEX_HOME".to_string(), codex.to_string_lossy().into_owned()),
                    ("OCX_HOME".to_string(), ocx.to_string_lossy().into_owned()),
                ]),
                "starmeter-test",
            );
            (dir, runtime)
        };
        let (dir_a, a) = computer("ocx-a", "acc-alice", &[("chatgpt-1789000000001", "acc-shared")]);
        let (dir_b, b) = computer("ocx-b", "acc-bob", &[("chatgpt-1789000000999", "acc-shared")]);
        let chatgpt = |account: &str| hash_fingerprint("acct", "chatgpt", account);
        // Two people's Codex App rows: two accounts, each the one read directly elsewhere.
        assert_eq!(opencodex_account_fingerprint(&a, "__main__", 0), chatgpt("acc-alice"));
        assert_eq!(opencodex_account_fingerprint(&b, "__main__", 0), chatgpt("acc-bob"));
        // One account pooled on both computers under each install's own id: one account.
        assert_eq!(opencodex_account_fingerprint(&a, "chatgpt-1789000000001", 1), chatgpt("acc-shared"));
        assert_eq!(opencodex_account_fingerprint(&b, "chatgpt-1789000000999", 1), chatgpt("acc-shared"));
        // A row OpenCodex keeps no account for (the same name typed on both): this computer's, never merged.
        let (x, y) = (opencodex_account_fingerprint(&a, "work", 2), opencodex_account_fingerprint(&b, "work", 2));
        assert!(x.starts_with("dev:") && y.starts_with("dev:") && x != y);
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    /// R15-20: an OpenCodex on another computer: its rows aren't this computer's Codex sign-in or pooled logins, and
    /// two computers looking at it see its rows as the same accounts.
    #[test]
    fn a_remote_opencodexs_rows_go_by_it_not_by_this_computers_files() {
        let computer = |tag: &str, base: &str| {
            let dir = temp_dir(tag);
            let (codex, ocx) = (dir.join("codex"), dir.join("ocx"));
            std::fs::create_dir_all(&codex).unwrap();
            std::fs::create_dir_all(&ocx).unwrap();
            std::fs::write(codex.join("auth.json"), r#"{"tokens":{"account_id":"acc-here"}}"#).unwrap();
            std::fs::write(
                ocx.join("codex-accounts.json"),
                r#"{"chatgpt-1789000000001":{"credential":{"chatgptAccountId":"acc-pooled-here"}}}"#,
            )
            .unwrap();
            let runtime = Runtime::new(
                HashMap::from([
                    ("OCX_STATE_DIR".to_string(), dir.join("state").to_string_lossy().into_owned()),
                    ("OCX_CACHE_DIR".to_string(), dir.join("cache").to_string_lossy().into_owned()),
                    ("CODEX_HOME".to_string(), codex.to_string_lossy().into_owned()),
                    ("OCX_HOME".to_string(), ocx.to_string_lossy().into_owned()),
                    ("OCX_BASE_URL".to_string(), base.to_string()),
                ]),
                "starmeter-test",
            );
            (dir, runtime)
        };
        let here = |account: &str| hash_fingerprint("acct", "chatgpt", account);
        let (dir_a, a) = computer("ocx-remote-a", "http://192.168.1.5:10100");
        let (dir_b, b) = computer("ocx-remote-b", "http://192.168.1.5:10100/");
        let (dir_c, local) = computer("ocx-remote-c", "http://127.0.0.1:10100");
        for (id, idx) in [("__main__", 0), ("chatgpt-1789000000001", 1)] {
            let fp = opencodex_account_fingerprint(&a, id, idx);
            assert!(fp.starts_with("dev:"), "{id}: {fp}");
            assert_ne!(fp, here("acc-here"));
            assert_ne!(fp, here("acc-pooled-here"));
            assert_eq!(fp, opencodex_account_fingerprint(&b, id, idx), "the same OpenCodex from two computers");
        }
        // On this computer: its files say whose rows they are, as before.
        assert_eq!(opencodex_account_fingerprint(&local, "__main__", 0), here("acc-here"));
        assert_eq!(opencodex_account_fingerprint(&local, "chatgpt-1789000000001", 1), here("acc-pooled-here"));
        for dir in [dir_a, dir_b, dir_c] {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// R15-26: Cursor's address kept as a UTF-16LE blob is read as text; a ChatGPT workspace token that doesn't say its
    /// plan leaves it to the other; Claude Code's sign-in in ~/.claude/.claude.json is named by that file's address;
    /// and only an address is an address.
    #[test]
    fn small_edges_of_reading_whose_account_it_is() {
        assert!(is_address("a@b.c") && is_address(" person@example.com "));
        for broken in ["@example.com", "person@", "a@b@c", "a b@c.d", "no-at-sign", ""] {
            assert!(!is_address(broken), "{broken:?}");
        }
        assert_eq!(cursor::blob_text(&[b'a', 0, b'@', 0, b'b', 0]), "a@b");
        assert_eq!(cursor::blob_text(b"a@b"), "a@b");

        // Cursor's cached address as UTF-16LE: the same account as the address written as text.
        let dir = temp_dir("edges");
        let home = dir.join("home");
        let home_text = home.to_string_lossy().into_owned();
        let environment = HashMap::new();
        let root = PathBuf::from(cursor::app_root(&home_text, &environment));
        std::fs::create_dir_all(&root).unwrap();
        let db = Database::open(&root.join("state.vscdb"), 1.0, Mode::ReadWrite).unwrap();
        db.execute("CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)").unwrap();
        let utf16: Vec<u8> = "person@example.com".encode_utf16().flat_map(u16::to_le_bytes).collect();
        db.run(
            "INSERT INTO ItemTable VALUES (?, ?)",
            &[Value::Text("cursorAuth/cachedEmail".into()), Value::Blob(utf16)],
        )
        .unwrap();
        drop(db);
        assert_eq!(
            cursor_account_fingerprint(&home_text, &environment, "dev"),
            (hash_fingerprint("acct", "cursor-subscription", "person@example.com"), true)
        );

        // A Team token that matches the account but doesn't say its plan: the id token for it does.
        let jwt =
            |claims: &str| format!("h.{}.s", crate::dashboard::base64_encode(claims.as_bytes()).trim_end_matches('='));
        let tokens = object! {
            "access_token" => jwt(r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"ws-1","chatgpt_user_id":"user-a"}}"#),
            "id_token" => jwt(r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"ws-1","chatgpt_plan_type":"team","chatgpt_user_id":"user-a"}}"#),
        };
        assert_eq!(chatgpt_workspace_member(&tokens, "ws-1").as_deref(), Some("user-a"));

        // Claude Code signed in through ~/.claude/.claude.json: its address is shown, and only that file's.
        let runtime = {
            let mut runtime = Runtime::new(
                HashMap::from([
                    ("OCX_STATE_DIR".to_string(), dir.join("state").to_string_lossy().into_owned()),
                    ("OCX_CACHE_DIR".to_string(), dir.join("cache").to_string_lossy().into_owned()),
                ]),
                "starmeter-test",
            );
            runtime.home = home_text.clone();
            runtime
        };
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(
            home.join(".claude").join(".claude.json"),
            r#"{"oauthAccount":{"accountUuid":"u1","emailAddress":"claude.person@example.com"}}"#,
        )
        .unwrap();
        assert_eq!(account_hint(&runtime, "claude-subscription").as_deref(), Some("cla…@example.com"));
        std::fs::write(home.join(".claude.json"), r#"{"userID":"api-user"}"#).unwrap();
        assert_eq!(account_hint(&runtime, "claude-subscription"), None, "~/.claude.json says whose it is, no address");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The snapshot removed while aliases are written: none of them is lost (R15-26).
    #[test]
    fn removing_a_snapshot_keeps_aliases_written_meanwhile() {
        let state = temp_dir("remove-locked");
        let snapshot = AccountSnapshot {
            fingerprint: "acct:aaaaaaaaaaaa".into(),
            label: "个人".into(),
            captured_at: crate::runtime::now(),
            value: "本周已用 10%".into(),
            percent: Some(10.0),
            level: "normal".into(),
            share_level: None,
            detail: None,
            gauges: vec![],
            details: vec![],
        };
        record_snapshot(&state, "claude-subscription", &snapshot);
        let handles: Vec<_> = (0..16)
            .map(|i| {
                let state = state.clone();
                std::thread::spawn(move || {
                    if i % 2 == 0 {
                        set_alias(&state, "claude-subscription", &format!("acct:{i:012x}"), Some("名")).unwrap();
                    } else {
                        remove_snapshot(&state, "claude-subscription", "acct:aaaaaaaaaaaa").unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        for i in (0..16).step_by(2) {
            assert!(alias(&state, "claude-subscription", &format!("acct:{i:012x}")).is_some(), "alias {i}");
        }
        let _ = std::fs::remove_dir_all(&state);
    }

    /// R15-07: OpenCodex's accounts are read from its cached payload (not the record's top level), the one in use is
    /// the one it pins, and naming or unnaming a row drops the name it had before it went by ChatGPT account.
    #[test]
    fn opencodex_rows_are_read_from_its_cache_and_an_old_name_goes_with_the_new() {
        let dir = temp_dir("ocx-alias");
        let (codex, ocx) = (dir.join("codex"), dir.join("ocx"));
        std::fs::create_dir_all(&codex).unwrap();
        std::fs::create_dir_all(&ocx).unwrap();
        std::fs::write(codex.join("auth.json"), r#"{"tokens":{"account_id":"acc-app"}}"#).unwrap();
        std::fs::write(
            ocx.join("codex-accounts.json"),
            r#"{"chatgpt-1789000000001":{"credential":{"chatgptAccountId":"acc-pooled"}}}"#,
        )
        .unwrap();
        let runtime = Runtime::new(
            HashMap::from([
                ("OCX_STATE_DIR".to_string(), dir.join("state").to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR".to_string(), dir.join("cache").to_string_lossy().into_owned()),
                ("CODEX_HOME".to_string(), codex.to_string_lossy().into_owned()),
                ("OCX_HOME".to_string(), ocx.to_string_lossy().into_owned()),
            ]),
            "starmeter-test",
        );
        let _ = std::fs::create_dir_all(&runtime.cache_dir);
        assert!(opencodex_cached_accounts(&runtime).is_empty());
        assert_eq!(opencodex_current_fingerprint(&runtime), None);
        let cached = |name: &str, payload: Object| {
            runtime.write_json_cache(
                &runtime.cache_path(name),
                &Json::Object(object! { "schema" => 1, "fetchedAt" => crate::runtime::now(), "payload" => payload }),
            );
        };
        let rows = Json::Array(vec![
            object! { "id" => "__main__", "logLabel" => "App" }.into(),
            object! { "id" => "chatgpt-1789000000001", "logLabel" => "Pooled" }.into(),
        ]);
        cached("accounts", object! { "accounts" => rows });
        let chatgpt = |account: &str| hash_fingerprint("acct", "chatgpt", account);
        assert_eq!(opencodex_cached_accounts(&runtime).len(), 2);
        // Nothing pinned: the first row; the one pinned once OpenCodex says.
        assert_eq!(opencodex_current_fingerprint(&runtime), Some(chatgpt("acc-app")));
        cached("active", object! { "pinnedAccountId" => "chatgpt-1789000000001" });
        let pooled = chatgpt("acc-pooled");
        assert_eq!(opencodex_current_fingerprint(&runtime).as_deref(), Some(pooled.as_str()));
        // A name given before rows went by ChatGPT account still shows, until this row is named or unnamed.
        let state = Path::new(&runtime.state_dir);
        let legacy = opencodex_legacy_fingerprint("chatgpt-1789000000001", 1, &runtime.device_id());
        set_alias(state, "chatgpt", &legacy, Some("旧名")).unwrap();
        assert_eq!(opencodex_alias(&runtime, &pooled).as_deref(), Some("旧名"));
        set_opencodex_alias(&runtime, &pooled, Some("工作")).unwrap();
        assert_eq!(opencodex_alias(&runtime, &pooled).as_deref(), Some("工作"));
        assert_eq!(alias(state, "chatgpt", &legacy), None);
        set_alias(state, "chatgpt", &legacy, Some("旧名")).unwrap();
        set_opencodex_alias(&runtime, &pooled, Some("")).unwrap();
        assert_eq!(opencodex_alias(&runtime, &pooled), None, "cleared, the old name doesn't come back");
        assert_eq!(alias(state, "chatgpt", &legacy), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R17-14: two OpenCodex rows of one ChatGPT account (the Codex App's sign-in and a pooled login of it), the name
    /// from before rows went by ChatGPT account given to the second: the alias dialog starts from it, and clearing or
    /// renaming drops every row's old name, not only the first's.
    #[test]
    fn an_old_name_on_either_row_of_one_account_is_found_and_dropped() {
        let dir = temp_dir("ocx-shared");
        let (codex, ocx) = (dir.join("codex"), dir.join("ocx"));
        std::fs::create_dir_all(&codex).unwrap();
        std::fs::create_dir_all(&ocx).unwrap();
        std::fs::write(codex.join("auth.json"), r#"{"tokens":{"account_id":"acc-shared"}}"#).unwrap();
        std::fs::write(
            ocx.join("codex-accounts.json"),
            r#"{"chatgpt-1789000000001":{"credential":{"chatgptAccountId":"acc-shared"}}}"#,
        )
        .unwrap();
        let runtime = Runtime::new(
            HashMap::from([
                ("OCX_STATE_DIR".to_string(), dir.join("state").to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR".to_string(), dir.join("cache").to_string_lossy().into_owned()),
                ("CODEX_HOME".to_string(), codex.to_string_lossy().into_owned()),
                ("OCX_HOME".to_string(), ocx.to_string_lossy().into_owned()),
            ]),
            "starmeter-test",
        );
        let _ = std::fs::create_dir_all(&runtime.cache_dir);
        let rows = Json::Array(vec![
            object! { "id" => "__main__", "logLabel" => "App" }.into(),
            object! { "id" => "chatgpt-1789000000001", "logLabel" => "Pooled" }.into(),
        ]);
        runtime.write_json_cache(
            &runtime.cache_path("accounts"),
            &Json::Object(object! {
                "schema" => 1, "fetchedAt" => crate::runtime::now(), "payload" => object! { "accounts" => rows },
            }),
        );
        let shared = hash_fingerprint("acct", "chatgpt", "acc-shared");
        assert_eq!(opencodex_account_fingerprint(&runtime, "__main__", 0), shared);
        assert_eq!(opencodex_account_fingerprint(&runtime, "chatgpt-1789000000001", 1), shared);
        let state = Path::new(&runtime.state_dir);
        let first = opencodex_legacy_fingerprint("__main__", 0, &runtime.device_id());
        let second = opencodex_legacy_fingerprint("chatgpt-1789000000001", 1, &runtime.device_id());
        set_alias(state, "chatgpt", &second, Some("旧名")).unwrap();
        assert_eq!(opencodex_alias(&runtime, &shared).as_deref(), Some("旧名"), "the dialog starts from the old name");
        set_opencodex_alias(&runtime, &shared, Some("")).unwrap();
        assert_eq!(opencodex_alias(&runtime, &shared), None, "cleared, the old name doesn't come back");
        assert_eq!(alias(state, "chatgpt", &second), None);
        // Both rows named before: renaming drops both.
        set_alias(state, "chatgpt", &first, Some("甲")).unwrap();
        set_alias(state, "chatgpt", &second, Some("乙")).unwrap();
        assert_eq!(opencodex_alias(&runtime, &shared).as_deref(), Some("甲"));
        set_opencodex_alias(&runtime, &shared, Some("工作")).unwrap();
        assert_eq!(opencodex_alias(&runtime, &shared).as_deref(), Some("工作"));
        assert_eq!((alias(state, "chatgpt", &first), alias(state, "chatgpt", &second)), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A ChatGPT workspace's account id is shared by its members; each member's own user id keeps two people apart,
    /// one member on two computers stays one account, and a personal plan's fingerprint is what it always was.
    #[test]
    fn two_members_of_one_chatgpt_workspace_are_two_accounts() {
        let dir = temp_dir("workspace");
        let signed_in = |plan: &str, user: &str| {
            let claims = crate::dashboard::base64_encode(
                format!(
                    r#"{{"email":"x@example.com","https://api.openai.com/auth":{{"chatgpt_account_id":"ws-1","chatgpt_plan_type":"{plan}","chatgpt_user_id":"{user}"}}}}"#
                )
                .as_bytes(),
            )
            .trim_end_matches('=')
            .to_string();
            std::fs::write(
                dir.join("auth.json"),
                format!(r#"{{"tokens":{{"account_id":"ws-1","id_token":"h.{claims}.s"}}}}"#),
            )
            .unwrap();
            chatgpt_account_fingerprint(dir.to_str().unwrap(), "dev").0
        };
        let (alice, bob) = (signed_in("business", "user-alice"), signed_in("business", "user-bob"));
        assert_ne!(alice, bob);
        assert_eq!(signed_in("team", "user-alice"), hash_fingerprint("acct", "chatgpt", "ws-1:user-alice"));
        assert_eq!(signed_in("enterprise", "user-alice"), alice);
        // A personal plan: its account id alone, as before.
        assert_eq!(signed_in("plus", "user-alice"), hash_fingerprint("acct", "chatgpt", "ws-1"));
        assert_eq!(signed_in("pro", "user-bob"), hash_fingerprint("acct", "chatgpt", "ws-1"));
        assert_eq!(signed_in("prolite", "user-bob"), hash_fingerprint("acct", "chatgpt", "ws-1"));
        assert_eq!(signed_in("promax", "user-bob"), hash_fingerprint("acct", "chatgpt", "ws-1"));
        // Switched from a Plus account to a Team in the Codex App: the new access token and account id, the old id
        // token still saying Plus. The workspace signed in now decides, so the member's id joins the Team's.
        let claims = |account: &str, plan: &str| {
            crate::dashboard::base64_encode(
                format!(
                    r#"{{"https://api.openai.com/auth":{{"chatgpt_account_id":"{account}","chatgpt_plan_type":"{plan}","chatgpt_user_id":"user-alice"}}}}"#
                )
                .as_bytes(),
            )
            .trim_end_matches('=')
            .to_string()
        };
        std::fs::write(
            dir.join("auth.json"),
            format!(
                r#"{{"tokens":{{"account_id":"team-9","id_token":"h.{}.s","access_token":"h.{}.s"}}}}"#,
                claims("personal-1", "plus"),
                claims("team-9", "team")
            ),
        )
        .unwrap();
        assert_eq!(
            chatgpt_account_fingerprint(dir.to_str().unwrap(), "dev").0,
            hash_fingerprint("acct", "chatgpt", "team-9:user-alice")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chatgpt_and_claude_fingerprints_extract_and_hash_account_ids() {
        let dir = temp_dir("ids");
        std::fs::write(dir.join("auth.json"), r#"{"tokens":{"account_id":"org_secret_99"}}"#).unwrap();
        let (fp1, auth1) = chatgpt_account_fingerprint(dir.to_str().unwrap(), "dev1");
        let (fp2, auth2) = chatgpt_account_fingerprint(dir.to_str().unwrap(), "dev2");
        assert!(auth1 && auth2);
        assert_eq!(fp1, fp2);
        assert!(fp1.starts_with("acct:"));
        assert!(!fp1.contains("org_secret_99"));

        std::fs::write(
            dir.join(".claude.json"),
            r#"{"oauthAccount":{"organizationUuid":"org-uuid-1","accountUuid":"usr-uuid-2","emailAddress":"alice@example.com"}}"#,
        )
        .unwrap();
        let (cfp1, cauth1) = claude_account_fingerprint(dir.to_str().unwrap(), None, "dev1");
        let (cfp2, cauth2) = claude_account_fingerprint(dir.to_str().unwrap(), Some(dir.to_str().unwrap()), "dev2");
        assert!(cauth1 && cauth2);
        assert_eq!(cfp1, cfp2);
        assert!(cfp1.starts_with("acct:"));
        assert!(!cfp1.contains("alice"));

        // R17-15: signed in nowhere, an empty or blank CLAUDE_CONFIG_DIR is the shared sign-in's, as without it, and a
        // folder with spaces around is that folder.
        let none = temp_dir("ids-none");
        let home = none.to_str().unwrap();
        let unset = claude_account_fingerprint(home, None, "dev1");
        assert!(!unset.1 && unset.0.starts_with("dev:"));
        assert_eq!(claude_account_fingerprint(home, Some(""), "dev1"), unset);
        assert_eq!(claude_account_fingerprint(home, Some("   "), "dev1"), unset);
        assert_eq!(
            claude_account_fingerprint(home, Some(" /tmp/claude-work "), "dev1"),
            claude_account_fingerprint(home, Some("/tmp/claude-work"), "dev1")
        );
        assert_ne!(claude_account_fingerprint(home, Some("/tmp/claude-work"), "dev1"), unset);

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&none);
    }

    #[test]
    fn api_key_fingerprint_is_case_sensitive_while_team_org_deduplicate() {
        let a = api_key_fingerprint("deepseek", "Example-Aa", None).unwrap();
        let b = api_key_fingerprint("deepseek", "Example-aA", None).unwrap();
        assert_ne!(a, b, "R14-12: keys differing only in case must stay distinct");
        assert_eq!(a, api_key_fingerprint("deepseek", "Example-Aa", None).unwrap());
        let t1 = api_key_fingerprint("grok", "key-1", Some(("team", "Team-Alpha"))).unwrap();
        let t2 = api_key_fingerprint("grok", "key-2", Some(("team", "team-alpha"))).unwrap();
        assert_eq!(t1, t2);
        let o1 = api_key_fingerprint("qoder-api", "key-1", Some(("org", "Org-99"))).unwrap();
        let o2 = api_key_fingerprint("qoder-api", "key-2", Some(("org", "org-99"))).unwrap();
        assert_eq!(o1, o2);
    }

    #[test]
    fn concurrent_alias_and_snapshot_writes_never_drop_updates() {
        let state = temp_dir("concurrent");
        let handles: Vec<_> = (0..16)
            .map(|i| {
                let s = state.clone();
                std::thread::spawn(move || {
                    let fp = format!("acct:{i:012x}");
                    set_alias(&s, "claude-subscription", &fp, Some(&format!("账号{i}"))).unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        for i in 0..16 {
            let fp = format!("acct:{i:012x}");
            assert_eq!(alias(&state, "claude-subscription", &fp).as_deref(), Some(format!("账号{i}").as_str()));
        }
        let _ = std::fs::remove_dir_all(&state);
    }
}
