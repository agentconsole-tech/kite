//! The Office view's rules: where each agent is in the building and what
//! it's doing, from records Kite already keeps. No I/O; `org-engine::office`
//! gathers the inputs and the app only draws and animates the result.
//!
//! - **Rooms by role.** Builders work in the Development Room, researchers
//!   and leads in the R&D Lab, infrastructure and security in the Data
//!   Center. Two agents that just worked together meet in the Meeting Room.
//!   Idle and paused agents wait in the Hallway.
//! - **State.** Working = a run is live. Busy = waiting on the Board (a task
//!   in review or blocked, a hire pending, or an error). Idle otherwise.
//!   "Moving" is the app's animation between rooms, not a state here.
//! - **Meetings** come from the last [`MEETING_WINDOW_MINUTES`](crate::office::MEETING_WINDOW_MINUTES) of the
//!   Ledger: one agent creating a task for another, commenting on another's
//!   task, or handing a case to another. Each agent joins at most one (the
//!   newest), and the bubble shows what was said or handed over.
//! - **Slots.** Each agent gets a stable slot index inside its room (ordered
//!   by name), so the app can place it without layout logic of its own.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::model::{AgentRole, AgentStatus, Id, Timestamp};

/// How long after an interaction two agents stay in the Meeting Room.
pub const MEETING_WINDOW_MINUTES: i64 = 10;
/// Longest bubble text, in characters.
pub const BUBBLE_MAX: usize = 90;

str_enum!(
    /// A room in the building.
    Room {
        Development => "development",
        Meeting => "meeting",
        Research => "research",
        DataCenter => "data_center",
        Hallway => "hallway",
    }
);

impl Room {
    /// The sign on the door.
    pub fn label(self) -> &'static str {
        match self {
            Room::Development => "Development Room",
            Room::Meeting => "Meeting Room",
            Room::Research => "R&D Lab",
            Room::DataCenter => "Data Center",
            Room::Hallway => "Hallway",
        }
    }
}

str_enum!(
    /// What an agent is doing, as the Office colours it.
    OfficeState {
        Working => "working",
        Busy => "busy",
        Idle => "idle",
        Paused => "paused",
    }
);

/// The room an agent works in when it's busy with its own task.
pub fn home_room(role: AgentRole) -> Room {
    match role {
        AgentRole::Devops | AgentRole::Security => Room::DataCenter,
        AgentRole::Researcher
        | AgentRole::Pm
        | AgentRole::Ceo
        | AgentRole::Cfo
        | AgentRole::Cmo => Room::Research,
        AgentRole::Engineer
        | AgentRole::Designer
        | AgentRole::Qa
        | AgentRole::Cto
        | AgentRole::General => Room::Development,
    }
}

/// The task an agent is on, as the details panel shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeTask {
    pub id: Id,
    pub identifier: String,
    pub title: String,
    /// "In progress", "In review", …
    pub status_label: String,
}

/// One agent, as the rules need it.
#[derive(Debug, Clone)]
pub struct AgentInput {
    pub id: Id,
    pub name: String,
    pub role: AgentRole,
    pub title: Option<String>,
    pub status: AgentStatus,
    /// A run is live right now.
    pub running: bool,
    /// It has a task in review or blocked: waiting on the Board.
    pub waiting_on_board: bool,
    /// The live run's task, or else its most recent open task.
    pub task: Option<OfficeTask>,
    /// The chat of its live or latest run, for "View logs".
    pub chat_id: Option<Id>,
}

/// One agent-to-agent interaction from the Ledger.
#[derive(Debug, Clone)]
pub struct Interaction {
    pub from: Id,
    pub to: Id,
    /// What was said or handed over, already worded ("Handed KITE-4: Fix login").
    pub text: String,
    pub at: Timestamp,
}

/// One agent in the building, ready to draw.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeAgent {
    pub id: Id,
    pub name: String,
    pub role: String,
    pub title: Option<String>,
    pub state: OfficeState,
    /// "Working", "Waiting on the Board", "Idle", "Paused", "In a meeting".
    pub state_label: String,
    pub room: Room,
    pub room_label: String,
    /// Position inside the room, from 0.
    pub slot: usize,
    pub task: Option<OfficeTask>,
    /// Speech bubble while in a meeting.
    pub bubble: Option<String>,
    /// Who it's meeting.
    pub with_name: Option<String>,
    pub chat_id: Option<Id>,
}

/// One room's sign and head count.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeRoom {
    pub id: Room,
    pub label: String,
    pub count: usize,
}

/// The whole building.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeView {
    pub rooms: Vec<OfficeRoom>,
    pub agents: Vec<OfficeAgent>,
}

fn clip(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= BUBBLE_MAX {
        return s;
    }
    let mut out: String = s.chars().take(BUBBLE_MAX - 1).collect();
    out.push('…');
    out
}

/// Places every agent. Terminated agents are left out. `interactions` may
/// hold anything; only those inside the meeting window before `now`
/// between two listed, unpaused agents count.
pub fn place(agents: &[AgentInput], interactions: &[Interaction], now: Timestamp) -> OfficeView {
    let live: Vec<&AgentInput> = agents
        .iter()
        .filter(|a| a.status != AgentStatus::Terminated)
        .collect();
    let present: HashMap<&str, &AgentInput> = live.iter().map(|a| (a.id.as_str(), *a)).collect();
    let can_meet = |id: &str| {
        present
            .get(id)
            .is_some_and(|a| a.status != AgentStatus::Paused)
    };

    // Newest interaction first; each agent takes the first it appears in.
    let window = chrono::Duration::minutes(MEETING_WINDOW_MINUTES);
    let mut recent: Vec<&Interaction> = interactions
        .iter()
        .filter(|i| {
            i.from != i.to
                && now - i.at <= window
                && i.at <= now
                && can_meet(&i.from)
                && can_meet(&i.to)
        })
        .collect();
    recent.sort_by_key(|i| std::cmp::Reverse(i.at));
    let mut meeting: HashMap<&str, (&str, String)> = HashMap::new();
    for i in recent {
        if meeting.contains_key(i.from.as_str()) || meeting.contains_key(i.to.as_str()) {
            continue;
        }
        let text = clip(&i.text);
        meeting.insert(i.from.as_str(), (i.to.as_str(), text.clone()));
        meeting.insert(i.to.as_str(), (i.from.as_str(), text));
    }

    let mut placed: Vec<OfficeAgent> = live
        .iter()
        .map(|a| {
            let (state, label) = match a.status {
                AgentStatus::Paused => (OfficeState::Paused, "Paused"),
                _ if a.running => (OfficeState::Working, "Working"),
                AgentStatus::Error => (OfficeState::Busy, "Needs attention"),
                AgentStatus::PendingApproval => (OfficeState::Busy, "Waiting to be hired"),
                _ if a.waiting_on_board => (OfficeState::Busy, "Waiting on the Board"),
                _ => (OfficeState::Idle, "Idle"),
            };
            let meet = meeting.get(a.id.as_str());
            let room = if meet.is_some() {
                Room::Meeting
            } else if matches!(state, OfficeState::Working | OfficeState::Busy) {
                home_room(a.role)
            } else {
                Room::Hallway
            };
            OfficeAgent {
                id: a.id.clone(),
                name: a.name.clone(),
                role: a.role.as_str().to_string(),
                title: a.title.clone().filter(|t| !t.trim().is_empty()),
                state,
                state_label: if meet.is_some() && state != OfficeState::Working {
                    "In a meeting".into()
                } else {
                    label.into()
                },
                room,
                room_label: room.label().into(),
                slot: 0,
                task: a.task.clone(),
                bubble: meet.map(|(_, t)| t.clone()),
                with_name: meet
                    .and_then(|(other, _)| present.get(other))
                    .map(|o| o.name.clone()),
                chat_id: a.chat_id.clone(),
            }
        })
        .collect();

    // Stable slots: by name inside each room; meeting partners sit side by side.
    placed.sort_by(|a, b| {
        a.room
            .as_str()
            .cmp(b.room.as_str())
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.id.cmp(&b.id))
    });
    let mut next: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut seated: HashMap<String, usize> = HashMap::new();
    for agent in placed.iter_mut() {
        let room = agent.room.as_str();
        if agent.room == Room::Meeting {
            if let Some((other, _)) = meeting.get(agent.id.as_str()) {
                if let Some(&s) = seated.get(*other) {
                    agent.slot = s + 1;
                    seated.insert(agent.id.clone(), agent.slot);
                    continue;
                }
            }
            let n = next.entry(room).or_insert(0);
            agent.slot = *n;
            *n += 2;
            seated.insert(agent.id.clone(), agent.slot);
            continue;
        }
        let n = next.entry(room).or_insert(0);
        agent.slot = *n;
        *n += 1;
    }

    let rooms = Room::ALL
        .iter()
        .map(|r| OfficeRoom {
            id: *r,
            label: r.label().into(),
            count: placed.iter().filter(|a| a.room == *r).count(),
        })
        .collect();
    OfficeView {
        rooms,
        agents: placed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    fn agent(id: &str, role: AgentRole) -> AgentInput {
        AgentInput {
            id: id.into(),
            name: id.into(),
            role,
            title: None,
            status: AgentStatus::Idle,
            running: false,
            waiting_on_board: false,
            task: None,
            chat_id: None,
        }
    }

    fn find<'a>(v: &'a OfficeView, id: &str) -> &'a OfficeAgent {
        v.agents.iter().find(|a| a.id == id).unwrap()
    }

    #[test]
    fn rooms_follow_role_and_state() {
        let now = Utc::now();
        let mut eng = agent("eng", AgentRole::Engineer);
        eng.running = true;
        let mut ops = agent("ops", AgentRole::Devops);
        ops.waiting_on_board = true;
        let idle = agent("res", AgentRole::Researcher);
        let mut paused = agent("pm", AgentRole::Pm);
        paused.status = AgentStatus::Paused;
        let mut gone = agent("old", AgentRole::Qa);
        gone.status = AgentStatus::Terminated;
        let v = place(&[eng, ops, idle, paused, gone], &[], now);
        assert_eq!(
            (find(&v, "eng").room, find(&v, "eng").state),
            (Room::Development, OfficeState::Working)
        );
        assert_eq!(
            (find(&v, "ops").room, find(&v, "ops").state_label.as_str()),
            (Room::DataCenter, "Waiting on the Board")
        );
        assert_eq!(
            (find(&v, "res").room, find(&v, "res").state),
            (Room::Hallway, OfficeState::Idle)
        );
        assert_eq!(find(&v, "pm").state, OfficeState::Paused);
        assert!(
            v.agents.iter().all(|a| a.id != "old"),
            "terminated agents leave the building"
        );
        assert_eq!(
            v.rooms
                .iter()
                .find(|r| r.id == Room::Hallway)
                .unwrap()
                .count,
            2
        );
    }

    #[test]
    fn a_recent_handoff_puts_both_in_the_meeting_room_side_by_side() {
        let now = Utc::now();
        let ceo = agent("ceo", AgentRole::Ceo);
        let eng = agent("eng", AgentRole::Engineer);
        let other = agent("qa", AgentRole::Qa);
        let talk = Interaction {
            from: "ceo".into(),
            to: "eng".into(),
            text: "Handed KITE-4: Fix   the login page".into(),
            at: now - Duration::minutes(2),
        };
        let v = place(&[ceo, eng, other], &[talk], now);
        let (c, e) = (find(&v, "ceo"), find(&v, "eng"));
        assert_eq!((c.room, e.room), (Room::Meeting, Room::Meeting));
        assert_eq!(
            c.bubble.as_deref(),
            Some("Handed KITE-4: Fix the login page")
        );
        assert_eq!(
            (c.with_name.as_deref(), e.with_name.as_deref()),
            (Some("eng"), Some("ceo"))
        );
        assert_eq!(c.state_label, "In a meeting");
        assert_eq!(
            e.slot.abs_diff(c.slot),
            1,
            "partners sit next to each other"
        );
        assert_eq!(find(&v, "qa").room, Room::Hallway);
    }

    #[test]
    fn old_self_and_paused_interactions_dont_count_and_each_agent_meets_once() {
        let now = Utc::now();
        let mut paused = agent("p", AgentRole::General);
        paused.status = AgentStatus::Paused;
        let agents = [
            agent("a", AgentRole::Engineer),
            agent("b", AgentRole::Engineer),
            agent("c", AgentRole::Engineer),
            paused,
        ];
        let at = |m| now - Duration::minutes(m);
        let talks = [
            Interaction {
                from: "a".into(),
                to: "b".into(),
                text: "old".into(),
                at: at(MEETING_WINDOW_MINUTES + 1),
            },
            Interaction {
                from: "a".into(),
                to: "a".into(),
                text: "self".into(),
                at: at(1),
            },
            Interaction {
                from: "a".into(),
                to: "p".into(),
                text: "paused".into(),
                at: at(1),
            },
            Interaction {
                from: "a".into(),
                to: "c".into(),
                text: "newest".into(),
                at: at(1),
            },
            Interaction {
                from: "b".into(),
                to: "a".into(),
                text: "older".into(),
                at: at(3),
            },
        ];
        let v = place(&agents, &talks, now);
        assert_eq!(find(&v, "a").bubble.as_deref(), Some("newest"));
        assert_eq!(find(&v, "c").room, Room::Meeting);
        assert_eq!(
            find(&v, "b").room,
            Room::Hallway,
            "a already took its newest meeting"
        );
    }

    #[test]
    fn slots_are_stable_and_bubbles_are_clipped() {
        let now = Utc::now();
        let mut x = agent("x", AgentRole::Engineer);
        x.running = true;
        let mut y = agent("y", AgentRole::Engineer);
        y.running = true;
        let v1 = place(&[x.clone(), y.clone()], &[], now);
        let v2 = place(&[y, x], &[], now);
        assert_eq!(find(&v1, "x").slot, find(&v2, "x").slot);
        assert_ne!(find(&v1, "x").slot, find(&v1, "y").slot);
        assert!(clip(&"word ".repeat(60)).chars().count() <= BUBBLE_MAX);
    }
}
