//! External vault references (`secrets/vault-import`): a company
//! secret whose value lives in 1Password, AWS Secrets Manager, Google Secret
//! Manager or HashiCorp Vault, read with that vendor's own CLI at run time
//! (never copied into Kite). Pure: the reference syntax, its checks, and the
//! exact command (program + arguments, no shell) that reads it.
//!
//! References:
//! - `op://vault/item/field` → `op read op://vault/item/field`
//! - `aws-sm://secret-id` → `aws secretsmanager get-secret-value --secret-id ID --query SecretString --output text`
//! - `gcp-sm://project/secret[@version]` → `gcloud secrets versions access VERSION --secret=SECRET --project=PROJECT`
//! - `vault://path/to/secret#field` → `vault kv get -field=FIELD path/to/secret`

use serde::{Deserialize, Serialize};

use crate::{OrgError, Result};

/// Which vault a reference points into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VaultKind {
    OnePassword,
    AwsSecretsManager,
    GcpSecretManager,
    HashicorpVault,
}

/// A parsed reference and the command that reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultRef {
    pub kind: VaultKind,
    /// The reference as written.
    pub reference: String,
    pub program: String,
    pub args: Vec<String>,
}

fn part_ok(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./ :@+=".contains(c))
}

/// Parse a reference (refusing anything that could be read as a CLI option).
pub fn parse_ref(reference: &str) -> Result<VaultRef> {
    let r = reference.trim();
    let bad = || {
        OrgError::invalid(format!(
            "{r} isn't a vault reference (op://…, aws-sm://…, gcp-sm://…, vault://…#field)"
        ))
    };
    let mk = |kind, program: &str, args: Vec<String>| VaultRef {
        kind,
        reference: r.to_string(),
        program: program.into(),
        args,
    };
    if let Some(rest) = r.strip_prefix("op://") {
        if rest.split('/').count() < 3 || !rest.split('/').all(part_ok) {
            return Err(bad());
        }
        return Ok(mk(
            VaultKind::OnePassword,
            "op",
            vec!["read".into(), r.into()],
        ));
    }
    if let Some(id) = r.strip_prefix("aws-sm://") {
        if !part_ok(id) {
            return Err(bad());
        }
        return Ok(mk(
            VaultKind::AwsSecretsManager,
            "aws",
            vec![
                "secretsmanager".into(),
                "get-secret-value".into(),
                "--secret-id".into(),
                id.into(),
                "--query".into(),
                "SecretString".into(),
                "--output".into(),
                "text".into(),
            ],
        ));
    }
    if let Some(rest) = r.strip_prefix("gcp-sm://") {
        let (path, version) = rest.split_once('@').unwrap_or((rest, "latest"));
        let (project, secret) = path.split_once('/').ok_or_else(bad)?;
        if !part_ok(project) || !part_ok(secret) || !part_ok(version) || secret.contains('/') {
            return Err(bad());
        }
        return Ok(mk(
            VaultKind::GcpSecretManager,
            "gcloud",
            vec![
                "secrets".into(),
                "versions".into(),
                "access".into(),
                version.into(),
                format!("--secret={secret}"),
                format!("--project={project}"),
            ],
        ));
    }
    if let Some(rest) = r.strip_prefix("vault://") {
        let (path, field) = rest.split_once('#').ok_or_else(bad)?;
        if !part_ok(path) || !part_ok(field) {
            return Err(bad());
        }
        return Ok(mk(
            VaultKind::HashicorpVault,
            "vault",
            vec![
                "kv".into(),
                "get".into(),
                format!("-field={field}"),
                path.into(),
            ],
        ));
    }
    Err(bad())
}

/// One line of an import: `NAME=reference`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportLine {
    pub name: String,
    pub reference: VaultRef,
}

/// Parse `NAME=reference` lines (blank lines and `#` comments skipped). Names
/// follow the secret naming rule; every bad line is reported, by number.
pub fn parse_import(text: &str) -> Result<Vec<ImportLine>> {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let Some((name, r)) = l.split_once('=') else {
            errors.push(format!("line {}: write NAME=reference", i + 1));
            continue;
        };
        let name = name.trim().to_string();
        if name.is_empty()
            || name.len() > 100
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
        {
            errors.push(format!("line {}: {name} isn't a usable secret name", i + 1));
            continue;
        }
        match parse_ref(r) {
            Ok(reference) => out.push(ImportLine { name, reference }),
            Err(e) => errors.push(format!("line {}: {e}", i + 1)),
        }
    }
    if !errors.is_empty() {
        return Err(OrgError::invalid(errors.join("; ")));
    }
    if out.is_empty() {
        return Err(OrgError::invalid("Paste at least one NAME=reference line"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_vault_reads_with_its_own_cli_and_no_shell() {
        let op = parse_ref("op://Prod/Stripe/api key").unwrap();
        assert_eq!(
            (op.program.as_str(), op.args.clone()),
            (
                "op",
                vec!["read".to_string(), "op://Prod/Stripe/api key".into()]
            )
        );
        assert_eq!(
            parse_ref("aws-sm://prod/stripe").unwrap().args[3],
            "prod/stripe"
        );
        let g = parse_ref("gcp-sm://acme/stripe-key@3").unwrap();
        assert_eq!(
            g.args,
            [
                "secrets",
                "versions",
                "access",
                "3",
                "--secret=stripe-key",
                "--project=acme"
            ]
        );
        assert_eq!(
            parse_ref("vault://secret/data/app#token").unwrap().args,
            ["kv", "get", "-field=token", "secret/data/app"]
        );
    }

    #[test]
    fn option_like_or_malformed_references_are_refused() {
        for bad in [
            "aws-sm://--profile=x",
            "op://only/two",
            "vault://path",
            "gcp-sm://p",
            "s3://x",
            "op://a/b/$(rm)",
        ] {
            assert!(parse_ref(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn imports_report_every_bad_line() {
        let ok =
            parse_import("# prod\nSTRIPE_KEY=op://Prod/Stripe/key\n\nDB_URL = aws-sm://prod/db\n")
                .unwrap();
        assert_eq!(
            ok.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            ["STRIPE_KEY", "DB_URL"]
        );
        let err = parse_import("A=op://x\nB\nC=vault://p#f")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("line 1") && err.contains("line 2") && !err.contains("line 3"),
            "{err}"
        );
    }
}
