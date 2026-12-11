//! The local Board's owner, store v41 `board_owner` (rules: `org_core::board`).
//! One row at most. Claiming replaces it and writes `board.claimed` into every
//! company's Ledger, naming the new and the previous account by email.

use org_core::board::{claim_view, BoardClaim, BoardOwner};
use org_core::{Actor, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::members::Person;
use crate::{sql, OrgStore};

impl OrgStore {
    /// Who owns the local Board, if anyone has claimed it.
    pub fn board_owner(&self) -> Result<Option<BoardOwner>> {
        self.read(|c| {
            c.query_row(
                "SELECT user_id, email, claimed_at FROM board_owner WHERE id = 1",
                [],
                |r| {
                    Ok(BoardOwner {
                        user_id: r.get(0)?,
                        email: r.get(1)?,
                        claimed_at: sql::get_ts(r, "claimed_at")?,
                    })
                },
            )
            .optional()
            .map_err(sql::err)
        })
    }

    /// The claim state for the account signed in now (`user_id`, `email`).
    pub fn board_claim(&self, signed_in: Option<(&str, &str)>) -> Result<BoardClaim> {
        Ok(claim_view(self.board_owner()?, signed_in))
    }

    /// Make `person` (checked by Kite's server) the Board's owner. Claiming
    /// what's already yours changes nothing and writes nothing.
    pub fn claim_board(&self, person: &Person) -> Result<BoardClaim> {
        let signed_in = Some((person.user_id.as_str(), person.email.as_str()));
        if self
            .board_owner()?
            .is_some_and(|o| o.user_id == person.user_id)
        {
            return self.board_claim(signed_in);
        }
        self.write(|tx, now| {
            let previous: Option<String> = tx.query_row("SELECT email FROM board_owner WHERE id = 1", [], |r| r.get(0)).optional().map_err(sql::err)?;
            tx.execute(
                "INSERT INTO board_owner (id, user_id, email, claimed_at) VALUES (1, ?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET user_id = excluded.user_id, email = excluded.email, claimed_at = excluded.claimed_at",
                params![person.user_id, person.email, sql::ts(now)],
            )
            .map_err(sql::err)?;
            let orgs: Vec<String> = {
                let mut stmt = tx.prepare("SELECT id FROM orgs").map_err(sql::err)?;
                let ids = stmt.query_map([], |r| r.get(0)).map_err(sql::err)?;
                ids.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            let actor = Actor::Board("board".into());
            for org in orgs {
                ledger::record(tx, now, Entry::new(&org, &actor, "board.claimed", "org", &org).details(json!({ "email": person.email, "previous": previous })))?;
            }
            Ok(())
        })?;
        self.board_claim(signed_in)
    }
}
