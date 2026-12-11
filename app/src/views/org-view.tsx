// The company's main area: one section at a time. The app sidebar
// (components/org/app-nav.tsx) owns navigation; this file only maps the
// selected section to its screen. The app areas (Office, Social, Overview,
// Settings) render in the same main area from
// views/workspace-view.tsx, so the company stays the frame of the app.

import { useOrgUiStore } from '../stores/org-ui-store';
import { AgentDetail } from '../components/org/agent-detail';
import { AgentsList } from '../components/org/agents';
import { ArtifactsSection } from '../components/org/artifacts';
import { AuditSection } from '../components/org/audit';
import { CasesSection } from '../components/org/cases';
import { ChannelsSection } from '../components/org/channels';
import { ChatsSection } from '../components/org/chats';
import { CodeIntelSection } from '../components/org/codegraph';
import { ConnectorsSection } from '../components/org/connectors';
import { FlowsSection } from '../components/org/flows';
import { GoalsSection } from '../components/org/goals';
import { Home } from '../components/org/home';
import { InboxSection } from '../components/org/inbox';
import { MapSection } from '../components/org/map';
import { ProjectsSection } from '../components/org/projects';
import { RoutinesSection } from '../components/org/routines';
import { RuntimeSection } from '../components/org/runtime';
import { SearchSection } from '../components/org/search';
import { SecretsSection } from '../components/org/secrets';
import { SkillsSection } from '../components/org/skills';
import { SprintsSection } from '../components/org/sprints';
import { TaskPageSection } from '../components/org/task-page';
import { WorkSection } from '../components/org/work';

function PageHeader({ title, tabs }: { title: string; tabs?: React.ReactNode }) {
  return (
    <header className="h-12 shrink-0 flex items-center gap-5 px-6 border-b border-border">
      <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">{title}</h1>
      {tabs}
    </header>
  );
}

function Page({ title, tabs, children, scroll = true }: { title: string; tabs?: React.ReactNode; children: React.ReactNode; scroll?: boolean }) {
  return (
    <div className="flex flex-col h-full min-h-0">
      <PageHeader title={title} tabs={tabs} />
      <div className={scroll ? 'flex-1 min-h-0 overflow-y-auto' : 'flex-1 min-h-0'}>{children}</div>
    </div>
  );
}

/** Tasks' views: the task list, and Sprints (a view of Tasks, not its own section in the sidebar). */
function TasksTabs({ current }: { current: 'tasks' | 'sprints' }) {
  const { setSection, openSprint } = useOrgUiStore();
  const tab = (id: 'tasks' | 'sprints', label: string, go: () => void) => (
    <button
      onClick={go}
      aria-pressed={current === id}
      className={
        current === id
          ? 'h-7 px-2.5 rounded-md bg-surface-active text-[12px] font-medium text-foreground'
          : 'h-7 px-2.5 rounded-md text-[12px] text-muted-foreground hover:text-foreground hover:bg-surface-hover'
      }
    >
      {label}
    </button>
  );
  return (
    <nav className="flex items-center gap-1" aria-label="Tasks views">
      {tab('tasks', 'All tasks', () => setSection('tasks'))}
      {tab('sprints', 'Sprints', () => openSprint(null))}
    </nav>
  );
}

/** The company screen for the selected section. */
export function OrgMain({ orgId }: { orgId: string }) {
  const { section, selectedAgentId, pageTaskId } = useOrgUiStore();
  switch (section) {
    case 'dashboard':
      return (
        <Page title="Home">
          <Home orgId={orgId} />
        </Page>
      );
    case 'inbox':
      return (
        <Page title="Inbox" scroll={false}>
          <InboxSection orgId={orgId} />
        </Page>
      );
    case 'search':
      return (
        <Page title="Search" scroll={false}>
          <SearchSection orgId={orgId} />
        </Page>
      );
    case 'tasks':
      return (
        <Page title="Tasks" tabs={<TasksTabs current="tasks" />} scroll={false}>
          <WorkSection orgId={orgId} />
        </Page>
      );
    case 'task':
      // An open task is a full-height chat with its own top bar; a new task keeps the section header.
      return pageTaskId ? (
        <TaskPageSection orgId={orgId} />
      ) : (
        <Page title="New task" scroll={false}>
          <TaskPageSection orgId={orgId} />
        </Page>
      );
    case 'sprints':
      return (
        <Page title="Tasks" tabs={<TasksTabs current="sprints" />} scroll={false}>
          <SprintsSection orgId={orgId} />
        </Page>
      );
    case 'projects':
      return <ProjectsSection orgId={orgId} />;
    case 'agents':
      return selectedAgentId ? <AgentDetail key={selectedAgentId} agentId={selectedAgentId} orgId={orgId} /> : <AgentsList orgId={orgId} />;
    case 'audit':
      return <AuditSection orgId={orgId} />;
    case 'routines':
      return <RoutinesSection orgId={orgId} />;
    case 'artifacts':
      return <ArtifactsSection orgId={orgId} />;
    case 'map':
      return <MapSection orgId={orgId} />;
    case 'code':
      return <CodeIntelSection orgId={orgId} />;
    case 'flows':
      return <FlowsSection orgId={orgId} />;
    case 'cases':
      return <CasesSection orgId={orgId} />;
    case 'goals':
      return <GoalsSection orgId={orgId} />;
    case 'chats':
      return <ChatsSection orgId={orgId} />;
    case 'secrets':
      return <SecretsSection orgId={orgId} />;
    case 'skills':
      return <SkillsSection orgId={orgId} />;
    case 'connectors':
      return <ConnectorsSection orgId={orgId} />;
    case 'channels':
      return <ChannelsSection orgId={orgId} />;
    case 'runtime':
      return <RuntimeSection orgId={orgId} />;
  }
}
