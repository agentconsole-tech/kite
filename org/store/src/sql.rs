//! Column conversions shared by every module: timestamps as sortable
//! RFC 3339 text, enums as their `as_str` text, actors as `(type, id)`
//! pairs, money as INTEGER micro-dollars.

use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use org_core::{Actor, Money, OrgError, Timestamp};
use rusqlite::types::Type;
use rusqlite::Row;

/// A SQLite error as a storage error.
pub fn err(e: rusqlite::Error) -> OrgError {
    OrgError::storage(e.to_string())
}

/// A new record id (UUID v4).
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Fixed width with microseconds, so text order is time order.
pub fn ts(t: Timestamp) -> String {
    t.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// [`ts`] for optional times.
pub fn ts_opt(t: Option<Timestamp>) -> Option<String> {
    t.map(ts)
}

#[derive(Debug)]
struct BadValue(String);
impl std::fmt::Display for BadValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for BadValue {}

fn bad(col: &str, value: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        Type::Text,
        Box::new(BadValue(format!("bad value {value:?} in {col}"))),
    )
}

/// Read a time column.
pub fn get_ts(row: &Row<'_>, col: &str) -> rusqlite::Result<Timestamp> {
    let s: String = row.get(col)?;
    DateTime::parse_from_rfc3339(&s)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|_| bad(col, &s))
}

/// Read an optional time column.
pub fn get_ts_opt(row: &Row<'_>, col: &str) -> rusqlite::Result<Option<Timestamp>> {
    let s: Option<String> = row.get(col)?;
    s.map(|s| {
        DateTime::parse_from_rfc3339(&s)
            .map(|d| d.with_timezone(&Utc))
            .map_err(|_| bad(col, &s))
    })
    .transpose()
}

/// Read an optional `YYYY-MM-DD` column.
pub fn get_date_opt(row: &Row<'_>, col: &str) -> rusqlite::Result<Option<NaiveDate>> {
    let s: Option<String> = row.get(col)?;
    s.map(|s| NaiveDate::parse_from_str(&s, "%Y-%m-%d").map_err(|_| bad(col, &s)))
        .transpose()
}

/// Read a required `YYYY-MM-DD` column.
pub fn get_date(row: &Row<'_>, col: &str) -> rusqlite::Result<NaiveDate> {
    let s: String = row.get(col)?;
    NaiveDate::parse_from_str(&s, "%Y-%m-%d").map_err(|_| bad(col, &s))
}

/// A date as `YYYY-MM-DD`.
pub fn date_opt(d: Option<NaiveDate>) -> Option<String> {
    d.map(|d| d.format("%Y-%m-%d").to_string())
}

/// Read a string-backed enum column with its `parse` function.
pub fn get_enum<T>(row: &Row<'_>, col: &str, parse: fn(&str) -> Option<T>) -> rusqlite::Result<T> {
    let s: String = row.get(col)?;
    parse(&s).ok_or_else(|| bad(col, &s))
}

/// [`get_enum`] for optional columns.
pub fn get_enum_opt<T>(
    row: &Row<'_>,
    col: &str,
    parse: fn(&str) -> Option<T>,
) -> rusqlite::Result<Option<T>> {
    let s: Option<String> = row.get(col)?;
    s.map(|s| parse(&s).ok_or_else(|| bad(col, &s))).transpose()
}

/// Read a micro-dollar column.
pub fn get_money(row: &Row<'_>, col: &str) -> rusqlite::Result<Money> {
    Ok(Money(row.get(col)?))
}

/// Read a 0/1 column.
pub fn get_bool(row: &Row<'_>, col: &str) -> rusqlite::Result<bool> {
    Ok(row.get::<_, i64>(col)? != 0)
}

/// Read a JSON text column.
pub fn get_json(row: &Row<'_>, col: &str) -> rusqlite::Result<serde_json::Value> {
    let s: String = row.get(col)?;
    serde_json::from_str(&s).map_err(|_| bad(col, &s))
}

/// `(type_col, id_col)` → [`Actor`].
pub fn get_actor(row: &Row<'_>, type_col: &str, id_col: &str) -> rusqlite::Result<Actor> {
    let kind: String = row.get(type_col)?;
    let id: String = row.get(id_col)?;
    match kind.as_str() {
        "board" => Ok(Actor::Board(id)),
        "agent" => Ok(Actor::Agent(id)),
        "system" => Ok(Actor::System),
        _ => Err(bad(type_col, &kind)),
    }
}

/// `?, ?, ?` for an `IN (…)` list.
pub fn placeholders(n: usize, start: usize) -> String {
    (start..start + n)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}
