//! One-shot company design for Brain. The prompt and checks live in
//! `org_core::cockpit`; this only makes the model call through the engine's
//! `QuickModel` port (the founder's agent CLI, the same one Brain uses).

use org_core::cockpit::{design_prompt, parse_blueprint, CompanyBlueprint};
use org_core::{OrgError, Result};

impl crate::Engine {
    /// Turn a plain description of the business into a hireable roster.
    pub async fn design_company(&self, brief: &str) -> Result<CompanyBlueprint> {
        let brief = brief.trim();
        if brief.is_empty() {
            return Err(OrgError::invalid("Describe the company first"));
        }
        let quick = self.config.quick.clone().ok_or_else(|| {
            OrgError::conflict(
                "No agent CLI is installed on this Mac, so Brain can't design a company yet",
                None,
            )
        })?;
        let (system, prompt) = design_prompt(brief);
        let reply = quick.complete(None, &system, &prompt).await.map_err(|e| {
            OrgError::conflict(format!("The model couldn't design the company: {e}"), None)
        })?;
        parse_blueprint(&reply, brief)
    }
}
