// Brain's company cockpit: the Board describes the business, Brain designs the
// virtual team, and this hires it. Company pages stay as they are — the setup
// lives here, on top of Brain.
//
// The design call is the engine's `design_company` (one model call, strict
// JSON). Hiring is the same commands the Company pages use, so the result is an
// ordinary company: paused employees, budgets, one goal planned into the Inbox.

import { useEffect, useState } from "react";
import { Building2, Check, Loader2, X } from "lucide-react";
import { listProviders } from "../../lib/agent-api";
import {
  createGoal,
  createOrg,
  designCompany,
  hireAgent,
  orgErrorMessage,
  planGoal,
  resumeAgent,
  setBudget,
} from "../../lib/org-api";
import { useAppStore } from "../../stores/app-store";
import { useOrgUiStore } from "../../stores/org-ui-store";
import type { ProviderInfo } from "../../types/agent";
import type { AgentRole, CompanyBlueprint, StarterAgent } from "../../types/org";

const ROLE_LABEL: Record<AgentRole, string> = {
  ceo: "Leadership",
  cto: "Technology",
  cmo: "Marketing",
  cfo: "Finance",
  security: "Security",
  engineer: "Engineering",
  designer: "Design",
  pm: "Product",
  qa: "Quality",
  devops: "DevOps",
  researcher: "Research",
  general: "Operations",
};

const QUESTIONS = [
  {
    key: "build",
    question: "What do you want this company to build or do?",
    hint: "A product, a service, a studio, a research desk — say it in your own words.",
    placeholder: "A SaaS that helps small clinics book patients without phone calls…",
  },
  {
    key: "output",
    question: "Who is it for — and what should land in your inbox first?",
    hint: "The first real output you want, not a task list.",
    placeholder: "For independent clinics. First output: a working booking page and a launch plan.",
  },
  {
    key: "tools",
    question: "What should the team work with?",
    hint: "A repo, folders, tools or channels. Optional — skip if you just want the team.",
    placeholder: "A repo at ~/projects/clinic-booking, Stripe, and email.",
  },
] as const;

const DESIGNING_LINES = [
  "Reading what you want to build…",
  "Choosing the functions this company needs…",
  "Writing a charter for each virtual employee…",
  "Picking a lead and the first goal…",
  "Checking the roster…",
];

type Turn = { question: string; answer: string };

/** Managers before their reports, so every `reportsTo` has a hired id. */
function hireOrder(agents: StarterAgent[], lead: StarterAgent): StarterAgent[] {
  const byName = new Map(agents.map((a) => [a.name.toLowerCase(), a]));
  const done = new Set<string>();
  const out: StarterAgent[] = [];
  const visit = (agent: StarterAgent, seen: Set<string>) => {
    const key = agent.name.toLowerCase();
    if (done.has(key) || seen.has(key)) return;
    seen.add(key);
    const manager = agent.manager ? byName.get(agent.manager.toLowerCase()) : undefined;
    if (manager && manager !== agent) visit(manager, seen);
    done.add(key);
    out.push(agent);
  };
  for (const agent of agents) visit(agent, new Set());
  return [lead, ...out.filter((a) => a !== lead)];
}

/** How far below the lead an employee sits, for the preview tree. */
function depthOf(agent: StarterAgent, all: StarterAgent[]): number {
  let depth = 0;
  let manager = agent.manager;
  const seen = new Set<string>();
  while (manager && !seen.has(manager) && depth < all.length) {
    seen.add(manager);
    const boss = all.find((a) => a.name === manager);
    if (!boss) break;
    depth += 1;
    manager = boss.manager;
  }
  return depth;
}

function AgentCard({
  agent,
  included,
  onToggle,
}: {
  agent: StarterAgent;
  included: boolean;
  onToggle: () => void;
}) {
  return (
    <label className={`company-agent${included ? "" : " company-agent-off"}`}>
      <input type="checkbox" checked={included} disabled={agent.lead} onChange={onToggle} aria-label={`Hire ${agent.name}`} />
      <div className="company-agent-main">
        <div className="company-agent-head">
          <span className="company-agent-name">{agent.name}</span>
          <span className="company-agent-role">{ROLE_LABEL[agent.role] ?? "Operations"}</span>
        </div>
        <p className="company-agent-title">{agent.title}</p>
        <p className="company-agent-instructions">{agent.instructions}</p>
        <span className="company-agent-budget">
          ${Math.round(agent.monthlyBudget / 1_000_000)}/mo
          {agent.lead ? " · leads the team" : ` · reports to ${agent.manager ?? "the Board"}`}
        </span>
      </div>
    </label>
  );
}

export default function CompanyBuilder({ onClose, initialBrief }: { onClose: () => void; initialBrief?: string }) {
  const start = initialBrief?.trim() ?? "";
  const { setActiveOrg, setSection } = useOrgUiStore();
  const [phase, setPhase] = useState<"questions" | "designing" | "preview" | "creating" | "done">("questions");
  const [step, setStep] = useState(start ? 1 : 0);
  const [answer, setAnswer] = useState("");
  const [turns, setTurns] = useState<Turn[]>(
    start ? [{ question: QUESTIONS[0].question, answer: start }] : [],
  );
  const [plan, setPlan] = useState<CompanyBlueprint | null>(null);
  const [included, setIncluded] = useState<Set<string>>(new Set());
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [harness, setHarness] = useState("claude");
  const [status, setStatus] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [created, setCreated] = useState<{ orgId: string; name: string; hired: number; started: boolean; error?: string } | null>(null);
  const [designLine, setDesignLine] = useState(0);
  const [startNow, setStartNow] = useState(false);

  useEffect(() => {
    listProviders()
      .then((all) => {
        const verified = all.filter((p) => p.verified);
        setProviders(verified);
        if (verified.length > 0 && !verified.some((p) => p.id === "claude")) setHarness(verified[0].id);
      })
      .catch(() => setProviders([]));
  }, []);

  useEffect(() => {
    if (phase !== "designing") return;
    const timer = setInterval(() => setDesignLine((n) => (n + 1) % DESIGNING_LINES.length), 2600);
    return () => clearInterval(timer);
  }, [phase]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && phase !== "creating") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, phase]);

  const design = async (all: Turn[]) => {
    setError(null);
    setPhase("designing");
    setDesignLine(0);
    const brief = all.map((t) => `${t.question}\n${t.answer}`).join("\n\n");
    try {
      const designed = await designCompany(brief);
      setPlan(designed);
      setIncluded(new Set(designed.agents.map((a) => a.name)));
      setPhase("preview");
    } catch (e) {
      setError(orgErrorMessage(e));
      const last = all[all.length - 1];
      setTurns(all.slice(0, -1));
      setAnswer(last?.answer ?? "");
      setStep(QUESTIONS.length - 1);
      setPhase("questions");
    }
  };

  const submit = () => {
    const text = answer.trim();
    if (!text) {
      // Past the first question, an empty answer means "use what I've said".
      if (step > 0) void design(turns);
      return;
    }
    const q = QUESTIONS[step];
    const next = [...turns, { question: q.question, answer: text }];
    setTurns(next);
    setAnswer("");
    if (step < QUESTIONS.length - 1) {
      setStep(step + 1);
    } else {
      void design(next);
    }
  };

  const create = async () => {
    if (!plan) return;
    const chosen = plan.agents.filter((a) => included.has(a.name));
    if (chosen.length === 0) {
      setError("Keep at least one virtual employee.");
      return;
    }
    const lead = chosen.find((a) => a.lead) ?? chosen[0];
    setError(null);
    setPhase("creating");

    let org: { id: string; name: string };
    try {
      setStatus("Creating the company…");
      org = await createOrg({ name: plan.name, description: plan.mission });
    } catch (e) {
      setError(orgErrorMessage(e));
      setPhase("preview");
      return;
    }

    const ids = new Map<string, string>();
    try {
      for (const agent of hireOrder(chosen, lead)) {
        setStatus(`Hiring ${agent.name} (${ids.size + 1}/${chosen.length})…`);
        const managerId = agent.lead ? null : (agent.manager ? ids.get(agent.manager) : undefined) ?? ids.get(lead.name) ?? null;
        const hired = await hireAgent({
          orgId: org.id,
          name: agent.name,
          role: agent.role,
          title: agent.title,
          reportsTo: managerId,
          provider: harness || agent.provider || "claude",
          instructions: agent.instructions,
        });
        ids.set(agent.name, hired.agent.id);
        // A budget is a safety rail, not a reason to lose the hire.
        await setBudget(org.id, "agent", hired.agent.id, agent.monthlyBudget).catch(() => {});
      }

      const leadId = ids.get(lead.name) ?? null;
      setStatus("Writing the first goal…");
      const goal = await createGoal({
        orgId: org.id,
        title: plan.firstGoal,
        description: plan.mission,
        level: "company",
        ownerAgentId: leadId ?? undefined,
      });

      // Off by default: the Board may want to inspect the roster first. When
      // on, only the lead and the design's start-first people are resumed.
      if (startNow) {
        setStatus("Starting the lead…");
        for (const agent of chosen.filter((a) => a.lead || a.startFirst)) {
          const id = ids.get(agent.name);
          if (id) await resumeAgent(id).catch(() => {});
        }
        // The lead turns the goal into a plan in the Inbox. A failure here is
        // recoverable from Company → Goals, so it must not undo the setup.
        await planGoal(goal.id).catch(() => {});
      }

      setActiveOrg(org.id);
      setSection("dashboard");
      setCreated({ orgId: org.id, name: org.name, hired: chosen.length, started: startNow });
      setPhase("done");
    } catch (e) {
      // The company exists now; show what was hired instead of inviting a
      // retry that would create a duplicate.
      setActiveOrg(org.id);
      setCreated({ orgId: org.id, name: org.name, hired: ids.size, started: startNow, error: orgErrorMessage(e) });
      setPhase("done");
    }
  };

  const openCompany = () => {
    if (created) {
      setActiveOrg(created.orgId);
      setSection("dashboard");
    }
    useAppStore.getState().setActiveMode("org");
    onClose();
  };

  const toggle = (name: string) => {
    setIncluded((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  return (
    <div className="company-builder" role="dialog" aria-modal="true" aria-label="Build a company with Brain">
      <div className="company-builder-card">
        <header className="company-builder-head">
          <div>
            <p className="company-builder-kicker"><Building2 size={13} /> Company cockpit</p>
            <h2 className="company-builder-title">Build a company with Brain</h2>
          </div>
          <button className="icon-btn" onClick={onClose} disabled={phase === "creating"} title="Close" aria-label="Close company setup">
            <X size={14} strokeWidth={2} />
          </button>
        </header>

        {phase === "questions" && (
          <div className="company-chat">
            {turns.map((turn) => (
              <div key={turn.question} className="company-turn company-turn-past">
                <p className="company-turn-question">{turn.question}</p>
                <p className="company-turn-answer">{turn.answer}</p>
              </div>
            ))}
            {error && <p className="company-error">{error}</p>}
            <div className="company-turn">
              <p className="company-turn-question">{QUESTIONS[step].question}</p>
              <p className="company-turn-hint">{QUESTIONS[step].hint}</p>
              <textarea
                key={step}
                autoFocus
                className="company-input"
                rows={4}
                value={answer}
                placeholder={QUESTIONS[step].placeholder}
                onChange={(e) => setAnswer(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                    e.preventDefault();
                    submit();
                  }
                }}
              />
              <div className="company-actions">
                {step > 0 && (
                  <button
                    className="company-link"
                    onClick={() => {
                      const last = turns[turns.length - 1];
                      setTurns(turns.slice(0, -1));
                      setAnswer(last?.answer ?? "");
                      setStep(step - 1);
                    }}
                  >
                    Back
                  </button>
                )}
                <span className="company-actions-spacer" />
                {step > 0 && (
                  <button
                    className="company-link"
                    onClick={() => {
                      const text = answer.trim();
                      const all = text ? [...turns, { question: QUESTIONS[step].question, answer: text }] : turns;
                      setTurns(all);
                      void design(all);
                    }}
                  >
                    Skip · design now
                  </button>
                )}
                <button
                  className="company-primary"
                  disabled={step === 0 && !answer.trim()}
                  onClick={submit}
                >
                  {answer.trim()
                    ? step === QUESTIONS.length - 1
                      ? "Design my team"
                      : "Continue"
                    : "Design with what I have"}
                </button>
              </div>
              <p className="company-keyhint">↵ to continue · ⇧↵ for a new line</p>
            </div>
          </div>
        )}

        {phase === "designing" && (
          <div className="company-status">
            <Loader2 size={18} className="company-spin" />
            <p>{DESIGNING_LINES[designLine]}</p>
            <span>Brain is designing the company. This can take a minute.</span>
          </div>
        )}

        {phase === "preview" && plan && (
          <div className="company-plan">
            <div className="company-plan-head">
              <div>
                <h3>{plan.name}</h3>
                <p>{plan.mission}</p>
              </div>
              {providers.length > 0 && (
                <label className="company-harness">
                  Run on
                  <select value={harness} onChange={(e) => setHarness(e.target.value)} aria-label="Harness for the team">
                    {providers.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
                  </select>
                </label>
              )}
            </div>

            {plan.outputs.length > 0 && (
              <div className="company-outputs">
                {plan.outputs.map((o) => <span key={o}>{o}</span>)}
              </div>
            )}

            <p className="company-goal"><strong>First goal</strong> {plan.firstGoal}</p>
            {error && <p className="company-error">{error}</p>}

            <div className="company-tree" aria-label="Reporting tree">
              <p className="company-tree-label">Reporting tree</p>
              {hireOrder(plan.agents, plan.agents.find((a) => a.lead) ?? plan.agents[0]).map((a) => (
                <div key={a.name} className="company-tree-row" style={{ paddingLeft: depthOf(a, plan.agents) * 16 }}>
                  <span className={a.lead ? "company-tree-name company-tree-lead" : "company-tree-name"}>{a.name}</span>
                  <span className="company-tree-title">{a.title}</span>
                </div>
              ))}
            </div>

            <div className="company-team">
              {plan.agents.map((a) => (
                <AgentCard key={a.name} agent={a} included={included.has(a.name)} onToggle={() => toggle(a.name)} />
              ))}
            </div>

            <label className="company-start">
              <input type="checkbox" checked={startNow} onChange={(e) => setStartNow(e.target.checked)} />
              Start the lead now and plan the first goal
            </label>

            <div className="company-actions">
              <button className="company-link" onClick={() => { setTurns([]); setStep(0); setAnswer(""); setPlan(null); setIncluded(new Set()); setError(null); setPhase("questions"); }}>Start over</button>
              <span className="company-actions-spacer" />
              <button className="company-primary" onClick={() => void create()}>
                Create company · {included.size} {included.size === 1 ? "employee" : "employees"}
              </button>
            </div>
            <p className="company-keyhint">
              {startNow
                ? "The lead and the start-first employees are resumed after hiring; the lead plans the first goal into your Inbox."
                : "Everyone is hired paused. The first goal is created, and nothing runs until you start the team."}
            </p>
          </div>
        )}

        {phase === "creating" && (
          <div className="company-status">
            <Loader2 size={18} className="company-spin" />
            <p>{status}</p>
            <span>Keep this window open — the team is being hired.</span>
          </div>
        )}

        {phase === "done" && created && (
          <div className="company-status company-done">
            <span className="company-done-mark"><Check size={20} /></span>
            <h3>{created.name} is live</h3>
            {created.error ? (
              <p>
                {created.hired} {created.hired === 1 ? "employee was" : "employees were"} hired before setup stopped: {created.error}
                {" "}You can finish the rest in Company.
              </p>
            ) : (
              <p>
                {created.hired} virtual {created.hired === 1 ? "employee" : "employees"} hired.{" "}
                {created.started
                  ? "The lead is planning the first goal into your Inbox."
                  : "Everyone is paused; the first goal is ready in Company → Goals."}
              </p>
            )}
            <div className="company-actions">
              <button className="company-link" onClick={onClose}>Stay in Brain</button>
              <span className="company-actions-spacer" />
              <button className="company-primary" onClick={openCompany}>Open Company</button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
