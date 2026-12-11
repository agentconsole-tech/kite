//! External chat channels, the parts with effects (`chat-channels/*`): poll
//! each enabled channel through Composio, deliver allowed senders' messages
//! into their thread's conversation, hold strangers' until the Board decides,
//! and send the agent's replies back to
//! the same thread. Rules are `org_core::channels`; records are
//! `org_store::channels`. Runs on its own loop beside the orchestrator (see
//! `Engine::spawn`), so a slow app never holds up agents.
//!
//! iMessage channels are local: they read and send through the
//! `LocalMessages` port instead of Composio.
//!
//! The first poll of a new channel only records where "now" is: old history
//! isn't replayed into the agent. Later polls take only messages newer than the
//! saved cursor, whatever the provider returns (found by test: Slack's
//! `oldest` is inclusive and old items came back).

use org_core::channels::{self, IdentityStatus, MessageState, Provider};
use org_core::connectors::{run_request, COMPOSIO_RUN_TOOL};
use org_core::{Actor, Id, OrgError, Result};
use serde_json::Value;

use crate::{Engine, OrgEvent};

/// Where a channel's calls go.
enum Route {
    Composio(org_store::connectors::AppConnection),
    Local(std::sync::Arc<dyn crate::ports::LocalMessages>),
}

/// What one poll did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PollReport {
    pub delivered: usize,
    pub held: usize,
    pub sent: usize,
    pub failed: usize,
}

impl Engine {
    /// Poll every enabled channel once. Errors are recorded on each channel; this keeps going.
    pub async fn poll_channels(&self) -> Result<PollReport> {
        let mut total = PollReport::default();
        for ch in self.store.enabled_channels()? {
            if let Ok(r) = self.poll_channel(&ch.id).await {
                total.delivered += r.delivered;
                total.held += r.held;
                total.sent += r.sent;
                total.failed += r.failed;
            }
        }
        Ok(total)
    }

    /// Poll one channel now: read new messages, route them, then send queued replies.
    pub async fn poll_channel(&self, channel_id: &Id) -> Result<PollReport> {
        let ch = self.store.channel(channel_id)?;
        let mut report = PollReport::default();
        let route = match self.channel_route(ch.provider, &ch.org_id) {
            Ok(c) => c,
            Err(e) => {
                self.store
                    .set_channel_poll(&ch.id, None, Some(&e.to_string()))?;
                return Err(e);
            }
        };
        // Gmail also reads replies from people this channel emailed first.
        let target = if ch.provider == Provider::Gmail {
            channels::gmail_query(&ch.target, &self.store.email_recipients(&ch.id)?)
        } else {
            ch.target.clone()
        };
        let args = channels::fetch_args(ch.provider, &target, ch.cursor.as_deref());
        let body = match self.channel_call(&route, &ch.fetch_action, &args).await {
            Ok(b) => b,
            Err(e) => {
                self.store.set_channel_poll(
                    &ch.id,
                    None,
                    Some(&format!("Couldn't read {}: {e}", ch.provider.label())),
                )?;
                self.emit(OrgEvent::Org(ch.org_id.clone()));
                return Err(e);
            }
        };
        let messages = channels::parse_fetch(ch.provider, &ch.target, &body);
        let newest = messages
            .iter()
            .map(|m| m.cursor.clone())
            .chain(ch.cursor.clone())
            .max_by(|a, b| channels::cursor_cmp(ch.provider, a, b));
        if ch.cursor.is_some() {
            for m in messages
                .iter()
                .filter(|m| !m.from_bot && !m.sender_id.is_empty())
            {
                // Only what's newer than the saved position: providers' filters are
                // "from" rather than "after", and some return older items anyway.
                if ch.cursor.as_deref().is_some_and(|c| {
                    channels::cursor_cmp(ch.provider, &m.cursor, c) != std::cmp::Ordering::Greater
                }) {
                    continue;
                }
                let state = channels::route(self.store.identity_status(&ch.id, &m.sender_id)?);
                if !self.store.record_inbound(&ch.id, m, state)? {
                    continue;
                }
                match state {
                    MessageState::Delivered => {
                        let reply_to =
                            (ch.provider == Provider::Gmail).then_some(m.sender_id.as_str());
                        // Strangers' text is outside text: the prompt-injection guard reads it first.
                        // The mark stays first so the conversation prompt keeps it; the guard reads what follows.
                        let raw = channels::inbound_comment(ch.provider, m);
                        let rest = raw.strip_prefix(channels::INBOUND_MARK).unwrap_or(&raw);
                        let body = format!(
                            "{}{}",
                            channels::INBOUND_MARK,
                            self.guard_incoming(
                                &ch.org_id,
                                &format!("the {} channel {}", ch.provider.label(), ch.name),
                                rest,
                                None,
                                None
                            )
                            .await?
                            .text
                        );
                        let task = self.store.deliver_inbound(&ch.id, m, &body, reply_to)?;
                        self.emit(OrgEvent::Task(task));
                        report.delivered += 1;
                    }
                    MessageState::Held => report.held += 1,
                    _ => {}
                }
            }
        }
        self.store.set_channel_poll(
            &ch.id,
            newest.as_deref().or(ch.cursor.as_deref()).or(Some("")),
            None,
        )?;
        self.fetch_inbound_files(&ch, &route).await?;
        let sent = self.send_replies(&ch.id).await?;
        report.sent = sent.0;
        report.failed = sent.1;
        if report.delivered > 0 {
            self.poke();
        }
        self.emit(OrgEvent::Org(ch.org_id.clone()));
        Ok(report)
    }

    /// Fetch each pending inbound file into its conversation's attachments,
    /// recording transferred or failed (with why) on the file.
    async fn fetch_inbound_files(
        &self,
        ch: &org_store::channels::Channel,
        route: &Route,
    ) -> Result<()> {
        for (f, task_id) in self.store.pending_inbound_files(&ch.id)? {
            let got: Result<org_store::documents::Attachment> = async {
                match &f.source {
                    channels::FileSource::Local { path } => {
                        self.attach_file(&Actor::System, &task_id, std::path::Path::new(path), None)
                    }
                    channels::FileSource::Url { url } => {
                        let bytes = self.download(url).await?;
                        self.attach_bytes(
                            &Actor::System,
                            &task_id,
                            &channels::safe_file_name(&f.name),
                            &bytes,
                            None,
                        )
                    }
                    channels::FileSource::Gmail {
                        message_id,
                        attachment_id,
                    } => {
                        let answer = self
                            .channel_call(
                                route,
                                channels::GMAIL_ATTACHMENT_ACTION,
                                &channels::gmail_attachment_args(
                                    message_id,
                                    attachment_id,
                                    &f.name,
                                ),
                            )
                            .await?;
                        match channels::attachment_payload(&answer) {
                            Some(channels::AttachmentPayload::Bytes(b)) => self.attach_bytes(
                                &Actor::System,
                                &task_id,
                                &channels::safe_file_name(&f.name),
                                &b,
                                None,
                            ),
                            Some(channels::AttachmentPayload::Url(u)) => {
                                let bytes = self.download(&u).await?;
                                self.attach_bytes(
                                    &Actor::System,
                                    &task_id,
                                    &channels::safe_file_name(&f.name),
                                    &bytes,
                                    None,
                                )
                            }
                            None => Err(OrgError::invalid("Gmail's answer had no file in it")),
                        }
                    }
                    channels::FileSource::Unavailable => Err(OrgError::invalid(
                        "The provider didn't say where this file is",
                    )),
                }
            }
            .await;
            match got {
                Ok(a) => self.store.set_channel_file(
                    &f.id,
                    channels::FileState::Transferred,
                    Some(&a.id),
                    None,
                )?,
                Err(e) => self.store.set_channel_file(
                    &f.id,
                    channels::FileState::Failed,
                    None,
                    Some(&e.to_string()),
                )?,
            }
            self.emit(OrgEvent::Task(task_id));
        }
        Ok(())
    }

    /// Send the files the agent attached with this reply (providers that can; the rest were marked unsupported).
    async fn send_outbound_files(
        &self,
        route: &Route,
        out: &org_store::channels::Outbound,
    ) -> Result<()> {
        for f in self.store.outbound_files_to_send(&out.message_id)? {
            let sent = match (route, &f.attachment_id) {
                (Route::Local(m), Some(a)) => m
                    .send_file(&out.external_thread, &self.attachment_path(a)?)
                    .await
                    .map_err(OrgError::invalid),
                // Only local providers queue files as pending; anything else was marked unsupported.
                _ => Err(OrgError::invalid("This channel can't send files")),
            };
            match sent {
                Ok(()) => self.store.set_channel_file(
                    &f.id,
                    channels::FileState::Transferred,
                    None,
                    None,
                )?,
                Err(e) => self.store.set_channel_file(
                    &f.id,
                    channels::FileState::Failed,
                    None,
                    Some(&e.to_string()),
                )?,
            }
        }
        Ok(())
    }

    async fn download(&self, url: &str) -> Result<Vec<u8>> {
        let d = self
            .config
            .downloader
            .as_ref()
            .ok_or_else(|| OrgError::invalid("Downloading files isn't available here"))?;
        d.download(url, org_core::documents::MAX_ATTACHMENT_BYTES)
            .await
            .map_err(OrgError::invalid)
    }

    fn channel_route(&self, provider: Provider, org_id: &str) -> Result<Route> {
        if provider.is_local() {
            return self
                .config
                .local_messages
                .clone()
                .map(Route::Local)
                .ok_or_else(|| OrgError::conflict("iMessage isn't available on this Mac", None));
        }
        self.connection_of(org_id).map(Route::Composio)
    }

    /// One fetch or send: a Composio action, or the local Messages port
    /// (`args` from `org_core::channels`: `target`/`after_rowid`/`limit` to read, `to`/`text` to send).
    async fn channel_call(&self, route: &Route, action: &str, args: &Value) -> Result<Value> {
        match route {
            Route::Composio(conn) => {
                self.composio_call(conn, COMPOSIO_RUN_TOOL, run_request(action, args, None))
                    .await
            }
            Route::Local(m) => {
                let text = |k: &str| {
                    args.get(k)
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string()
                };
                if args.get("to").is_some() {
                    m.send(&text("to"), &text("text"))
                        .await
                        .map(|_| Value::Null)
                        .map_err(OrgError::invalid)
                } else {
                    let limit = args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(u64::from(channels::FETCH_LIMIT))
                        as u32;
                    m.fetch(
                        &text("target"),
                        args.get("after_rowid").and_then(Value::as_i64),
                        limit,
                    )
                    .await
                    .map_err(OrgError::invalid)
                }
            }
        }
    }

    /// Send a channel's queued replies; returns (sent, failed).
    async fn send_replies(&self, channel_id: &Id) -> Result<(usize, usize)> {
        let ch = self.store.channel(channel_id)?;
        let pending = self.store.pending_outbound(channel_id)?;
        if pending.is_empty() {
            return Ok((0, 0));
        }
        let route = self.channel_route(ch.provider, &ch.org_id)?;
        let (mut sent, mut failed) = (0, 0);
        for out in pending {
            // A new email (no provider thread yet) starts one; everything else replies into its thread.
            let new_email = out.external_thread.starts_with(channels::NEW_THREAD_PREFIX);
            let (action, args) = match (&out.subject, new_email) {
                (Some(subject), true) => (
                    channels::NEW_EMAIL_ACTION.to_string(),
                    channels::new_email_args(
                        out.reply_to.as_deref().unwrap_or(""),
                        subject,
                        &out.body,
                    ),
                ),
                _ => (
                    ch.send_action.clone(),
                    channels::send_args(
                        ch.provider,
                        &ch.target,
                        &out.external_thread,
                        &out.body,
                        out.reply_to.as_deref(),
                    ),
                ),
            };
            match self.channel_call(&route, &action, &args).await {
                Ok(answer) => {
                    if new_email {
                        match (channels::sent_thread_id(&answer), &out.thread_id) {
                            (Some(t), Some(thread)) => {
                                self.store.set_thread_external(thread, &t)?
                            }
                            _ => {
                                tracing::warn!(target: "kite::org", "a new email was sent but its thread id wasn't in the answer; replies may open a new conversation")
                            }
                        }
                    }
                    self.store.finish_outbound(&out.message_id, None)?;
                    self.send_outbound_files(&route, &out).await?;
                    sent += 1;
                }
                Err(e) => {
                    let why = format!("Couldn't send to {}: {e}", ch.provider.label());
                    self.store.finish_outbound(&out.message_id, Some(&why))?;
                    self.store.set_channel_poll(&ch.id, None, Some(&why))?;
                    failed += 1;
                }
            }
        }
        Ok((sent, failed))
    }

    /// Start a new email from `task_id` (`chat-channels/outbound-email`): through
    /// `channel_id`, or the company's first enabled Gmail channel, as `agent_id`
    /// (default: the task's assignee, else the channel's agent). The send is
    /// tried at once; a failure leaves it in the channel's activity to retry.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_email(
        &self,
        actor: &Actor,
        task_id: &Id,
        channel_id: Option<&Id>,
        to: &str,
        subject: &str,
        body: &str,
        key: &str,
        agent_id: Option<&Id>,
    ) -> Result<org_store::channels::StartedEmail> {
        let task = self.store.task(task_id)?;
        let ch = match channel_id {
            Some(id) => self.store.channel(id)?,
            None => self
                .store
                .channels(&task.org_id)?
                .into_iter()
                .find(|c| c.provider == Provider::Gmail && c.enabled)
                .ok_or_else(|| {
                    OrgError::conflict(
                        "Set up a Gmail channel (Org → Channels) to send email",
                        None,
                    )
                })?,
        };
        if ch.org_id != task.org_id {
            return Err(OrgError::not_found("Channel"));
        }
        let who = agent_id
            .cloned()
            .or_else(|| task.assignee_agent_id.clone())
            .unwrap_or_else(|| ch.agent_id.clone());
        let started = self
            .store
            .start_email(actor, &ch.id, task_id, &who, to, subject, body, key)?;
        if !started.replayed {
            // A failure is recorded on the message and the channel; the poll retries nothing by itself (Board retry).
            let _ = self.send_replies(&ch.id).await;
        }
        self.emit(OrgEvent::Task(started.task_id.clone()));
        self.emit(OrgEvent::Org(ch.org_id.clone()));
        Ok(started)
    }

    /// Allow, block or reset a sender. Allowing delivers the messages they
    /// sent while held. Returns how many were delivered.
    pub fn set_channel_sender(
        &self,
        actor: &Actor,
        channel_id: &Id,
        sender_id: &str,
        status: IdentityStatus,
    ) -> Result<usize> {
        self.store
            .set_channel_identity(actor, channel_id, sender_id, None, status)?;
        let ch = self.store.channel(channel_id)?;
        let mut delivered = 0;
        if status == IdentityStatus::Allowed {
            for m in self.store.held_messages(channel_id, sender_id)? {
                let reply_to = (ch.provider == Provider::Gmail).then_some(m.sender_id.as_str());
                let raw = channels::inbound_comment(ch.provider, &m);
                let rest = raw.strip_prefix(channels::INBOUND_MARK).unwrap_or(&raw);
                let body = format!(
                    "{}{}",
                    channels::INBOUND_MARK,
                    self.guard_incoming_now(
                        &ch.org_id,
                        &format!("the {} channel {}", ch.provider.label(), ch.name),
                        rest,
                        None
                    )?
                );
                let task = self
                    .store
                    .deliver_inbound(channel_id, &m, &body, reply_to)?;
                self.emit(OrgEvent::Task(task));
                delivered += 1;
            }
            if delivered > 0 {
                self.poke();
            }
        }
        self.emit(OrgEvent::Org(ch.org_id));
        Ok(delivered)
    }

    /// After an agent's turn on a conversation: if it's a channel thread, queue the reply to go out.
    pub(crate) fn queue_channel_reply(
        &self,
        task_id: &Id,
        run_id: &str,
        reply: Option<&str>,
    ) -> Result<()> {
        let Some(text) = reply.map(str::trim).filter(|t| !t.is_empty()) else {
            return Ok(());
        };
        if let Some((_, thread)) = self.store.channel_thread_of(task_id)? {
            let message = self.store.queue_outbound(&thread, text, run_id)?;
            // Files the agent attached during this run go with the reply.
            let files: Vec<(Id, String)> = self
                .store
                .attachments(task_id)?
                .into_iter()
                .filter(|a| a.run_id.as_deref() == Some(run_id))
                .map(|a| (a.id, a.file_name))
                .collect();
            if !files.is_empty() {
                self.store.queue_outbound_files(&message, &files)?;
            }
        }
        Ok(())
    }

    /// Board: put a failed reply back in the queue and try it now.
    pub async fn retry_channel_reply(
        &self,
        actor: &Actor,
        channel_id: &Id,
        message_id: &Id,
    ) -> Result<()> {
        self.store.retry_outbound(actor, message_id)?;
        let (_, failed) = self.send_replies(channel_id).await?;
        if failed > 0 {
            return Err(OrgError::conflict(
                "It failed again; see the channel's last error",
                None,
            ));
        }
        Ok(())
    }
}
