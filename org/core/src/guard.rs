//! What Guard's findings mean for the org: pure rules (plan/v2 04-roadmap M3 "findings →
//! auto-tasks for owners (respecting autonomy)", 03-architecture §3.7 "node status =
//! worst of"). The checks themselves are `agent_map::guard`.
//!
//! - **Auto-tasks respect autonomy.** A Supervised owner gets red findings
//!   automatically; a Trusted one gets amber too. A Shadow owner gets nothing on its own,
//!   since it can't change anything, and a part with no owner waits for the Board.
//! - **A scan creates at most [`AUTO_TASKS_PER_SCAN`](crate::guard::AUTO_TASKS_PER_SCAN) tasks,** because each one spends
//!   money. The first scan of an old repo shouldn't start twenty runs.
//! - **Green means checked and clean,** never "not checked". It also only means Guard's
//!   own patterns found nothing, not that the part is secure.

use serde::{Deserialize, Serialize};

/// Tasks one scan may create by itself. The rest wait for the Board or a later scan.
pub const AUTO_TASKS_PER_SCAN: usize = 5;

str_enum! {
    /// How serious a finding is.
    FindingSeverity { Red => "red", Amber => "amber" }
}

str_enum! {
    /// Where a finding stands.
    FindingStatus {
        Open => "open",
        /// A later scan no longer finds it.
        Resolved => "resolved",
        /// The Board accepted it; it stays quiet while it stands.
        Dismissed => "dismissed",
    }
}

/// A part's status ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Health {
    /// Guard hasn't looked yet.
    Unchecked,
    /// Checked; nothing open.
    Ok,
    Amber,
    Red,
}

/// The ring for a part, the worst of its open findings.
pub fn health(checked: bool, open: impl IntoIterator<Item = FindingSeverity>) -> Health {
    if !checked {
        return Health::Unchecked;
    }
    let mut worst = Health::Ok;
    for s in open {
        match s {
            FindingSeverity::Red => return Health::Red,
            FindingSeverity::Amber => worst = Health::Amber,
        }
    }
    worst
}

/// May a scan start a task for this finding by itself, given its owner's autonomy?
pub fn auto_task(severity: FindingSeverity, owner_autonomy: u8) -> bool {
    match severity {
        FindingSeverity::Red => owner_autonomy >= 1,
        FindingSeverity::Amber => owner_autonomy >= 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FindingSeverity::*;

    #[test]
    fn rings_show_the_worst_and_never_fake_green() {
        assert_eq!(health(false, []), Health::Unchecked);
        assert_eq!(health(false, [Red]), Health::Unchecked);
        assert_eq!(health(true, []), Health::Ok);
        assert_eq!(health(true, [Amber]), Health::Amber);
        assert_eq!(health(true, [Amber, Red, Amber]), Health::Red);
    }

    #[test]
    fn autonomy_decides_what_starts_by_itself() {
        assert!(
            !auto_task(Red, 0) && !auto_task(Amber, 0),
            "Shadow can't change anything"
        );
        assert!(auto_task(Red, 1) && !auto_task(Amber, 1));
        assert!(auto_task(Red, 2) && auto_task(Amber, 2));
        assert!(auto_task(Red, 3) && auto_task(Amber, 3));
    }
}
