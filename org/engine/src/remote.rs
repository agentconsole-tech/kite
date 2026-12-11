//! Runs on SSH environments (feature `execution-environments/assignment`;
//! plan and bridge in `org_core::environments`). Before the turn:
//! `mkdir` the work folder and a private `.kite/` there, copy the local
//! worktree with rsync (no `.git`, no `.kite`), and put the run's MCP config,
//! the Python tool bridge and its secrets (`env`, 0600, modes kept by `-a`) into `.kite/`. The
//! CLI then runs through `ssh` with Kite's socket forwarded (`-R`), so tools
//! and the permission gate work as they do here and fail closed. When the
//! turn ends (however it ends), the folder is copied back into the local
//! worktree before Kite's usual snapshot, and `.kite/` is removed. Commits
//! stay on this Mac; the remote never sees `.git`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use org_core::environments::{remote_plan, shell_quote, EnvKind, RemotePlan, SshTarget, BRIDGE_PY};
use org_core::{Agent, Id, OrgError, Result, Task};
use org_store::environments::BindTarget;

use crate::ports::{RemoteRun, RunTools};
use crate::Engine;

/// How long one copy or remote command may take.
const SYNC_TIMEOUT: Duration = Duration::from_secs(600);

/// A remote run in flight: what to copy back when it ends.
#[derive(Debug, Clone)]
pub(crate) struct RemoteState {
    plan: RemotePlan,
    workdir: PathBuf,
}

impl Engine {
    fn ssh(&self) -> String {
        self.config
            .ssh_program
            .clone()
            .unwrap_or_else(|| "ssh".into())
    }

    fn rsync(&self) -> String {
        self.config
            .rsync_program
            .clone()
            .unwrap_or_else(|| "rsync".into())
    }

    /// The SSH target a run uses: the agent's environment, else its project's; `None` = this Mac.
    pub(crate) fn remote_target(&self, agent: &Agent, task: &Task) -> Result<Option<SshTarget>> {
        let env = match self.store.bound_environment(BindTarget::Agent, &agent.id)? {
            Some(e) => Some(e),
            None => task
                .project_id
                .as_deref()
                .map(|p| self.store.bound_environment(BindTarget::Project, p))
                .transpose()?
                .flatten(),
        };
        Ok(env.filter(|e| e.kind == EnvKind::Ssh).map(|e| e.target))
    }

    async fn run_cmd(
        &self,
        program: &str,
        args: Vec<String>,
        what: &str,
    ) -> std::result::Result<(), String> {
        let out = self.commands().run(program, &args, SYNC_TIMEOUT).await?;
        if out.ok {
            Ok(())
        } else {
            let why = out
                .stderr
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("no reason given")
                .to_string();
            Err(format!("Couldn't {what}: {why}"))
        }
    }

    fn rsync_args(
        &self,
        plan: &RemotePlan,
        from: String,
        to: String,
        extra: &[&str],
    ) -> Vec<String> {
        let ssh = std::iter::once(self.ssh())
            .chain(plan.ssh_options.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        let mut a: Vec<String> = vec![
            "-a".into(),
            "--delete".into(),
            "--exclude=/.git".into(),
            "--exclude=/.kite".into(),
        ];
        a.extend(extra.iter().map(|s| s.to_string()));
        a.extend(["-e".into(), ssh, from, to]);
        a
    }

    /// Copy the worktree and the run's private files to the target; returns how to launch there.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn prepare_remote(
        &self,
        target: &SshTarget,
        task: &Task,
        run_id: &Id,
        workdir: &Path,
        provider: &str,
        tools: Option<&RunTools>,
        env: &[(String, String)],
        token: Option<&str>,
    ) -> std::result::Result<RemoteRun, String> {
        let plan = remote_plan(target, &task.org_id, &task.identifier, run_id);
        let dest = |sub: &str| format!("{}:{}/{sub}", plan.destination, plan.rsync_dir);
        let mut ssh_args = plan.ssh_options.clone();
        ssh_args.extend([
            plan.destination.clone(),
            "--".into(),
            format!(
                "{stale}; mkdir -p {dir}/.kite && chmod 700 {dir}/.kite",
                stale = plan.stop_stale(provider),
                dir = plan.shell_dir
            ),
        ]);
        self.run_cmd(&self.ssh(), ssh_args, &format!("reach {}", target.host))
            .await?;
        self.run_cmd(
            &self.rsync(),
            self.rsync_args(&plan, format!("{}/", workdir.display()), dest(""), &[]),
            "copy the worktree there",
        )
        .await?;

        // The private folder: MCP config, bridge, secrets. Written here 0600, copied as such, never on a command line.
        let local =
            std::env::temp_dir().join(format!("kite-remote-{}", uuid::Uuid::new_v4().simple()));
        let write = || -> std::io::Result<()> {
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir_all(&local)?;
            std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o700))?;
            let put = |name: &str, text: &str| -> std::io::Result<()> {
                let p = local.join(name);
                std::fs::write(&p, text)?;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))
            };
            put("env", &RemotePlan::env_file(env))?;
            put("kite_mcp.py", BRIDGE_PY)?;
            if let Some(t) = token {
                put("mcp.json", &plan.mcp_config(t).to_string())?;
            }
            Ok(())
        };
        let copied = match write() {
            Ok(()) => {
                // `-a` keeps the 0700/0600 modes set above (macOS's openrsync has no `--chmod=D…,F…`).
                let a = vec![
                    "-a".into(),
                    "-e".into(),
                    std::iter::once(self.ssh())
                        .chain(plan.ssh_options.iter().cloned())
                        .collect::<Vec<_>>()
                        .join(" "),
                    format!("{}/", local.display()),
                    dest(".kite/"),
                ];
                self.run_cmd(&self.rsync(), a, "copy the run's settings there")
                    .await
            }
            Err(e) => Err(format!("Couldn't write the run's settings: {e}")),
        };
        let _ = std::fs::remove_dir_all(&local);
        copied?;

        let mut args = plan.ssh_options.clone();
        let mut path_map = Vec::new();
        if let (Some(t), Some(sock)) = (
            tools,
            self.config.tools.as_ref().map(|c| c.socket_path.clone()),
        ) {
            args.extend([
                "-o".into(),
                "StreamLocalBindUnlink=yes".into(),
                "-R".into(),
                format!("{}:{}", plan.remote_socket, sock.display()),
            ]);
            path_map.push((
                t.mcp_config.display().to_string(),
                ".kite/mcp.json".to_string(),
            ));
        }
        path_map.push((workdir.display().to_string(), ".".to_string()));
        args.extend([plan.destination.clone(), "--".into()]);
        let run = RemoteRun {
            program: self.ssh(),
            args,
            command: plan.cli_command(provider),
            path_map,
        };
        self.remote_runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                run_id.clone(),
                RemoteState {
                    plan,
                    workdir: workdir.to_path_buf(),
                },
            );
        Ok(run)
    }

    /// If `run_id` ran remotely: copy its folder back into the worktree and remove `.kite/` there.
    /// A failed copy is returned (the caller notes it); the remote folder is left for a retry.
    pub(crate) async fn finish_remote(&self, run_id: &Id) -> Result<()> {
        let Some(s) = self
            .remote_runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(run_id)
        else {
            return Ok(());
        };
        let from = format!("{}:{}/", s.plan.destination, s.plan.rsync_dir);
        let back = self
            .run_cmd(
                &self.rsync(),
                self.rsync_args(&s.plan, from, format!("{}/", s.workdir.display()), &[]),
                "copy the changes back",
            )
            .await;
        let mut ssh_args = s.plan.ssh_options.clone();
        ssh_args.extend([
            s.plan.destination.clone(),
            "--".into(),
            format!(
                "rm -rf {}/.kite {}",
                s.plan.shell_dir,
                shell_quote(&s.plan.remote_socket)
            ),
        ]);
        let _ = self.run_cmd(&self.ssh(), ssh_args, "clean up").await;
        back.map_err(OrgError::invalid)
    }
}
