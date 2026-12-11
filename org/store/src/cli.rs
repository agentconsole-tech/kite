//! The `kite` CLI's sign-in records, store v37.
//! A login request holds the SHA-256 of a token the CLI generated, never the
//! token; approving it creates a token row with that hash. Hashes are hex
//! strings computed by `org-engine::board_api::hash_token`. Rules (code
//! shapes, the 10-minute window) are `org_core::cli`.
//!
//! These are this Mac's settings, not company data, so they write no Ledger row
//! (like experimental flags).

use org_core::cli::{LoginStatus, Scope, TokenKind, LOGIN_TTL_MINUTES};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::{sql, OrgStore};

/// A login waiting for (or past) the Board's decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliLogin {
    pub user_code: String,
    pub client_name: String,
    pub kind: TokenKind,
    /// For an assistant: the one company it asks for, and its name for the consent screen.
    pub org_id: Option<Id>,
    pub org_name: Option<String>,
    pub scope: Scope,
    pub status: LoginStatus,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

/// A CLI token's record (never its value).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliToken {
    pub id: Id,
    /// The client that asked, e.g. "kite on Ada's MacBook".
    pub name: String,
    pub kind: TokenKind,
    /// An assistant's company (`None` for the CLI: every company).
    pub org_id: Option<Id>,
    pub org_name: Option<String>,
    pub scope: Scope,
    /// A gateway client's gateway.
    pub gateway_id: Option<Id>,
    pub created_at: Timestamp,
    pub last_used_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
}

/// What a login or token is for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grant {
    pub kind: TokenKind,
    pub org_id: Option<Id>,
    pub scope: Scope,
}

fn status_of(s: &str, expires: Timestamp, now: Timestamp) -> LoginStatus {
    match s {
        "approved" => LoginStatus::Approved,
        "denied" => LoginStatus::Denied,
        _ if expires <= now => LoginStatus::Expired,
        _ => LoginStatus::Pending,
    }
}

fn row_to_login(r: &Row<'_>, now: Timestamp) -> rusqlite::Result<CliLogin> {
    let expires = sql::get_ts(r, "expires_at")?;
    let status: String = r.get("status")?;
    let kind: String = r.get("kind")?;
    let scope: String = r.get("scope")?;
    Ok(CliLogin {
        user_code: r.get("user_code")?,
        client_name: r.get("client_name")?,
        kind: TokenKind::parse(&kind),
        org_id: r.get("org_id")?,
        org_name: r.get("org_name")?,
        scope: Scope::parse(&scope),
        status: status_of(&status, expires, now),
        created_at: sql::get_ts(r, "created_at")?,
        expires_at: expires,
    })
}

fn row_to_token(r: &Row<'_>) -> rusqlite::Result<CliToken> {
    let kind: String = r.get("kind")?;
    let scope: String = r.get("scope")?;
    Ok(CliToken {
        id: r.get("id")?,
        name: r.get("name")?,
        kind: TokenKind::parse(&kind),
        org_id: r.get("org_id")?,
        org_name: r.get("org_name")?,
        scope: Scope::parse(&scope),
        gateway_id: r.get("gateway_id")?,
        created_at: sql::get_ts(r, "created_at")?,
        last_used_at: sql::get_ts_opt(r, "last_used_at")?,
        revoked_at: sql::get_ts_opt(r, "revoked_at")?,
    })
}

const LOGIN_SELECT: &str =
    "SELECT l.*, o.name AS org_name FROM cli_logins l LEFT JOIN orgs o ON o.id = l.org_id";
const TOKEN_SELECT: &str =
    "SELECT t.*, o.name AS org_name FROM cli_tokens t LEFT JOIN orgs o ON o.id = t.org_id";

fn check_grant(c: &rusqlite::Connection, g: &Grant) -> Result<()> {
    match (g.kind, &g.org_id) {
        (TokenKind::Assistant | TokenKind::Gateway, None) => Err(OrgError::invalid(
            "An assistant or gateway connection is for one company",
        )),
        (TokenKind::Assistant | TokenKind::Gateway, Some(org)) => {
            crate::orgs::load_org(c, org).map(|_| ())
        }
        (TokenKind::Cli, Some(_)) => Err(OrgError::invalid("A CLI token covers every company")),
        (TokenKind::Cli, None) => Ok(()),
    }
}

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden("Only the Board approves CLI access"))
    }
}

impl OrgStore {
    /// Record a login request (from the CLI, before any sign-in).
    pub fn begin_cli_login(
        &self,
        device_code: &str,
        user_code: &str,
        client_name: &str,
        token_hash: &str,
        grant: &Grant,
    ) -> Result<CliLogin> {
        let now = self.now();
        let expires = now + chrono::Duration::minutes(LOGIN_TTL_MINUTES);
        let name: String = client_name.trim().chars().take(80).collect();
        let name = if name.is_empty() {
            "kite CLI".to_string()
        } else {
            name
        };
        self.read(|c| {
            // Old requests go once they can't be approved any more.
            c.execute("DELETE FROM cli_logins WHERE expires_at < ?1 AND status = 'pending'", [sql::ts(now - chrono::Duration::hours(1))]).map_err(sql::err)?;
            check_grant(c, grant)?;
            c.execute(
                "INSERT INTO cli_logins (device_code, user_code, client_name, token_hash, status, created_at, expires_at, kind, org_id, scope) VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6, ?7, ?8, ?9)",
                params![device_code, user_code, name, token_hash, sql::ts(now), sql::ts(expires), grant.kind.as_str(), grant.org_id, grant.scope.as_str()],
            )
            .map_err(|e| OrgError::conflict(format!("Couldn't start the login: {e}"), None))?;
            c.query_row(&format!("{LOGIN_SELECT} WHERE l.device_code = ?1"), [device_code], |r| row_to_login(r, now)).map_err(sql::err)
        })
    }

    /// Where a login request stands, for the CLI's poll.
    pub fn cli_login_status(&self, device_code: &str) -> Result<LoginStatus> {
        let now = self.now();
        self.read(|c| {
            c.query_row(
                &format!("{LOGIN_SELECT} WHERE l.device_code = ?1"),
                [device_code],
                |r| row_to_login(r, now),
            )
            .optional()
            .map_err(sql::err)?
            .map(|l| l.status)
            .ok_or_else(|| OrgError::not_found("Login"))
        })
    }

    /// Login requests still waiting for the Board.
    pub fn pending_cli_logins(&self) -> Result<Vec<CliLogin>> {
        let now = self.now();
        self.read(|c| {
            let mut stmt = c.prepare(&format!("{LOGIN_SELECT} WHERE l.status = 'pending' AND l.expires_at > ?1 ORDER BY l.created_at DESC")).map_err(sql::err)?;
            let rows = stmt.query_map([sql::ts(now)], |r| row_to_login(r, now)).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Approve (making its token live) or deny a pending login, by its code.
    pub fn decide_cli_login(
        &self,
        actor: &Actor,
        user_code: &str,
        approve: bool,
    ) -> Result<CliLogin> {
        board_only(actor)?;
        let now = self.now();
        self.write(|tx, _| {
            let row: Option<(String, String, String, String, Option<String>, String)> = tx
                .query_row("SELECT device_code, client_name, token_hash, kind, org_id, scope FROM cli_logins WHERE user_code = ?1 AND status = 'pending' AND expires_at > ?2", params![user_code, sql::ts(now)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                .optional()
                .map_err(sql::err)?;
            let (device, name, hash, kind, org, scope) = row.ok_or_else(|| OrgError::not_found("Login request"))?;
            tx.execute("UPDATE cli_logins SET status = ?2, decided_at = ?3 WHERE device_code = ?1", params![device, if approve { "approved" } else { "denied" }, sql::ts(now)]).map_err(sql::err)?;
            if approve {
                tx.execute("INSERT INTO cli_tokens (id, name, token_hash, created_at, kind, org_id, scope) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)", params![sql::new_id(), name, hash, sql::ts(now), kind, org, scope]).map_err(sql::err)?;
            }
            tx.query_row(&format!("{LOGIN_SELECT} WHERE l.device_code = ?1"), [&device], |r| row_to_login(r, now)).map_err(sql::err)
        })
    }

    /// The live token with this hash (marking it used), or "forbidden".
    pub fn cli_token_by_hash(&self, token_hash: &str) -> Result<CliToken> {
        let now = sql::ts(self.now());
        self.read(|c| {
            let n = c.execute("UPDATE cli_tokens SET last_used_at = ?2 WHERE token_hash = ?1 AND revoked_at IS NULL", params![token_hash, now]).map_err(sql::err)?;
            if n == 0 {
                return Err(OrgError::forbidden("This CLI isn't signed in (or its access was revoked). Run kite login."));
            }
            c.query_row(&format!("{TOKEN_SELECT} WHERE t.token_hash = ?1"), [token_hash], row_to_token).map_err(sql::err)
        })
    }

    /// Every CLI token, newest first.
    pub fn cli_tokens(&self) -> Result<Vec<CliToken>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!("{TOKEN_SELECT} ORDER BY t.created_at DESC"))
                .map_err(sql::err)?;
            let rows = stmt.query_map([], row_to_token).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Create a live assistant token directly (the Board connected it in the app,
    /// which is its consent). `token_hash` is the SHA-256 of a token the app made.
    pub fn create_assistant_token(
        &self,
        actor: &Actor,
        name: &str,
        token_hash: &str,
        org_id: &Id,
        scope: Scope,
    ) -> Result<CliToken> {
        board_only(actor)?;
        let now = sql::ts(self.now());
        let name: String = name.trim().chars().take(80).collect();
        if name.is_empty() {
            return Err(OrgError::invalid("Name the assistant, e.g. Claude Desktop"));
        }
        self.read(|c| {
            check_grant(c, &Grant { kind: TokenKind::Assistant, org_id: Some(org_id.clone()), scope })?;
            let id = sql::new_id();
            c.execute("INSERT INTO cli_tokens (id, name, token_hash, created_at, kind, org_id, scope) VALUES (?1, ?2, ?3, ?4, 'assistant', ?5, ?6)", params![id, name, token_hash, now, org_id, scope.as_str()]).map_err(sql::err)?;
            c.query_row(&format!("{TOKEN_SELECT} WHERE t.id = ?1"), [&id], row_to_token).map_err(sql::err)
        })
    }

    /// Create a gateway client token (Board only; the token itself is made by the caller).
    pub fn create_gateway_token(
        &self,
        actor: &Actor,
        gateway_id: &Id,
        name: &str,
        token_hash: &str,
    ) -> Result<CliToken> {
        board_only(actor)?;
        let now = sql::ts(self.now());
        let name: String = name.trim().chars().take(80).collect();
        if name.is_empty() {
            return Err(OrgError::invalid("Name the client, e.g. Claude Desktop"));
        }
        self.read(|c| {
            let org: String = c.query_row("SELECT org_id FROM gateways WHERE id = ?1", [gateway_id], |r| r.get(0)).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Gateway"))?;
            let id = sql::new_id();
            c.execute("INSERT INTO cli_tokens (id, name, token_hash, created_at, kind, org_id, scope, gateway_id) VALUES (?1, ?2, ?3, ?4, 'gateway', ?5, 'write', ?6)", params![id, name, token_hash, now, org, gateway_id]).map_err(sql::err)?;
            c.query_row(&format!("{TOKEN_SELECT} WHERE t.id = ?1"), [&id], row_to_token).map_err(sql::err)
        })
    }

    /// Revoke a token; its next call is refused.
    pub fn revoke_cli_token(&self, actor: &Actor, id: &Id) -> Result<CliToken> {
        board_only(actor)?;
        let now = sql::ts(self.now());
        self.read(|c| {
            c.execute(
                "UPDATE cli_tokens SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL",
                params![id, now],
            )
            .map_err(sql::err)?;
            c.query_row(
                &format!("{TOKEN_SELECT} WHERE t.id = ?1"),
                [id],
                row_to_token,
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found("CLI token"))
        })
    }
}
