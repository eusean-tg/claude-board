import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor, fireEvent } from '@testing-library/react';

const listExtAgents = vi.fn();
const getExtAgentLogs = vi.fn();
const pauseExtAgent = vi.fn();
const resumeExtAgent = vi.fn();
const deleteExtAgent = vi.fn();
const createExtAgent = vi.fn();
const updateExtAgent = vi.fn();
const clearExtAgentLogs = vi.fn();

vi.mock('../../../lib/api', () => ({
  api: {
    listExtAgents,
    getExtAgentLogs,
    pauseExtAgent,
    resumeExtAgent,
    deleteExtAgent,
    createExtAgent,
    updateExtAgent,
    clearExtAgentLogs,
  },
  notifyError: vi.fn(),
}));

let IS_TAURI = true;
// Captured so a test can fire a backend event itself.
let listeners = [];
vi.mock('../../../lib/tauriEvents', () => ({
  get IS_TAURI() {
    return IS_TAURI;
  },
  tauriListen: (event, cb) => {
    listeners.push({ event, cb });
    return () => {
      listeners = listeners.filter((l) => l.cb !== cb);
    };
  },
}));

vi.mock('../../../i18n/I18nProvider', () => ({
  useTranslation: () => ({ t: (k, p) => (p ? `${k}:${JSON.stringify(p)}` : k) }),
}));

const fire = (event, payload) =>
  listeners.filter((l) => l.event === event).forEach((l) => l.cb(payload));

const agent = (over = {}) => ({
  id: 1,
  name: 'canary',
  avatarVariant: 'beam',
  avatarSeed: 'seed-1',
  sourceKind: 'command',
  source: 'kubectl logs -f deploy/canary',
  enabled: true,
  idleAfterSecs: 45,
  workingPattern: '',
  errorPattern: '',
  helpPattern: '',
  donePattern: '',
  status: 'idle',
  lastLine: '',
  lastSeenAt: null,
  maxLines: 5000,
  watching: true,
  ...over,
});

let AgentsView;
beforeEach(async () => {
  vi.clearAllMocks();
  listeners = [];
  IS_TAURI = true;
  listExtAgents.mockResolvedValue([]);
  getExtAgentLogs.mockResolvedValue([]);
  clearExtAgentLogs.mockResolvedValue();
  vi.resetModules();
  AgentsView = (await import('../AgentsView')).default;
});

describe('AgentsView', () => {
  it('offers a way in when nothing is being watched yet', async () => {
    render(<AgentsView />);
    await waitFor(() => expect(screen.getByText('agents.empty.title')).toBeTruthy());
    expect(screen.getByText('agents.register')).toBeTruthy();
  });

  it('renders a card per agent with its status and last line', async () => {
    listExtAgents.mockResolvedValue([
      agent({ id: 1, name: 'canary', status: 'working', lastLine: 'remediating' }),
      agent({ id: 2, name: 'nightly', status: 'idle' }),
    ]);

    render(<AgentsView />);

    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());
    expect(screen.getByText('nightly')).toBeTruthy();
    expect(screen.getByText('agents.status.working')).toBeTruthy();
    expect(screen.getByText('remediating')).toBeTruthy();
  });

  it('flips a card to needing help when the backend says so', async () => {
    listExtAgents.mockResolvedValue([agent({ status: 'working' })]);
    render(<AgentsView />);
    await waitFor(() => expect(screen.getByText('agents.status.working')).toBeTruthy());

    // This is the path that makes the view live: a status event patches the card
    // in place, with no refetch.
    fire('agent:status', { agentId: 1, status: 'needs_help', prevStatus: 'working' });

    await waitFor(() => expect(screen.getByText('agents.status.needsHelp')).toBeTruthy());
    expect(screen.queryByText('agents.status.working')).toBeNull();
    expect(listExtAgents).toHaveBeenCalledTimes(1);
  });

  it('shows the newest output line as it streams in', async () => {
    listExtAgents.mockResolvedValue([agent({ status: 'working' })]);
    render(<AgentsView />);
    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());

    fire('agent:log', {
      agentId: 1,
      lines: [{ line: 'first', kind: 'line' }, { line: 'second', kind: 'line' }],
    });

    // The last line of a batch is what the card shows — it is the most recent
    // thing the agent said.
    await waitFor(() => expect(screen.getByText('second')).toBeTruthy());
  });

  it('sorts whoever needs you above whoever is merely busy', async () => {
    listExtAgents.mockResolvedValue([
      agent({ id: 1, name: 'busy', status: 'working' }),
      agent({ id: 2, name: 'stuck', status: 'needs_help' }),
    ]);
    render(<AgentsView />);

    await waitFor(() => expect(screen.getByText('stuck')).toBeTruthy());
    const names = screen.getAllByRole('button').map((b) => b.textContent);
    const stuckAt = names.findIndex((n) => n?.includes('stuck'));
    const busyAt = names.findIndex((n) => n?.includes('busy'));
    expect(stuckAt).toBeLessThan(busyAt);
  });

  it('drops an agent from the grid when it is deleted elsewhere', async () => {
    listExtAgents.mockResolvedValue([agent()]);
    render(<AgentsView />);
    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());

    fire('agent:deleted', { id: 1 });

    await waitFor(() => expect(screen.queryByText('canary')).toBeNull());
  });

  it('adds an agent registered from another window', async () => {
    render(<AgentsView />);
    await waitFor(() => expect(screen.getByText('agents.empty.title')).toBeTruthy());

    fire('agent:updated', agent({ id: 9, name: 'newcomer' }));

    await waitFor(() => expect(screen.getByText('newcomer')).toBeTruthy());
  });

  it('opens the console for the agent you click', async () => {
    listExtAgents.mockResolvedValue([agent({ status: 'working' })]);
    getExtAgentLogs.mockResolvedValue([
      { id: 1, agentId: 1, line: 'stored output', kind: 'line', createdAt: null },
    ]);

    render(<AgentsView />);
    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());
    fireEvent.click(screen.getByText('canary'));

    // History is seeded from the database, so the pane is not blank on open.
    await waitFor(() => expect(getExtAgentLogs).toHaveBeenCalledWith(1, 500));
    await waitFor(() => expect(screen.getByText('stored output')).toBeTruthy());
  });

  it('creates an agent from the form and reports a rejected pattern', async () => {
    render(<AgentsView />);
    await waitFor(() => expect(screen.getByText('agents.register')).toBeTruthy());
    fireEvent.click(screen.getByText('agents.register'));

    fireEvent.change(screen.getByLabelText('agents.form.name'), {
      target: { value: 'nightly' },
    });
    fireEvent.change(screen.getByLabelText('agents.form.source'), {
      target: { value: '~/logs/a.log' },
    });

    // The backend validator is the same code the watcher uses, so its message is
    // what the user needs to see — not a generic failure.
    createExtAgent.mockRejectedValueOnce(new Error('Error pattern: unclosed group'));
    fireEvent.click(screen.getByText('agents.form.create'));
    await waitFor(() => expect(screen.getByText('Error pattern: unclosed group')).toBeTruthy());

    createExtAgent.mockResolvedValueOnce(agent({ id: 5, name: 'nightly' }));
    fireEvent.click(screen.getByText('agents.form.create'));

    await waitFor(() =>
      expect(createExtAgent).toHaveBeenLastCalledWith(
        expect.objectContaining({ name: 'nightly', source: '~/logs/a.log', sourceKind: 'file' })
      )
    );
  });

  it('pauses through the card menu', async () => {
    listExtAgents.mockResolvedValue([agent()]);
    pauseExtAgent.mockResolvedValue(agent({ status: 'paused', enabled: false }));

    render(<AgentsView />);
    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());

    fireEvent.click(screen.getByLabelText('agents.actions'));
    fireEvent.click(screen.getByText('agents.pause'));

    await waitFor(() => expect(pauseExtAgent).toHaveBeenCalledWith(1));
  });

  it('says the feature is desktop-only in a browser', async () => {
    IS_TAURI = false;
    vi.resetModules();
    const Fresh = (await import('../AgentsView')).default;

    render(<Fresh />);

    expect(screen.getByText('agents.desktopOnly')).toBeTruthy();
  });
});
