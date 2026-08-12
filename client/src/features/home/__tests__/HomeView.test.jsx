import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor, fireEvent } from '@testing-library/react';

const listInbox = vi.fn();
const getAgentRequest = vi.fn();
const replyAgentRequest = vi.fn();
const closeAgentRequest = vi.fn();
const answerBlocker = vi.fn();
const getExtAgent = vi.fn();
const getExtAgentLogs = vi.fn();
const clearExtAgentLogs = vi.fn();
const createAgentRequest = vi.fn();

vi.mock('../../../lib/api', () => ({
  api: {
    listInbox,
    getAgentRequest,
    replyAgentRequest,
    closeAgentRequest,
    answerBlocker,
    getExtAgent,
    getExtAgentLogs,
    clearExtAgentLogs,
    createAgentRequest,
  },
  notifyError: vi.fn(),
}));

let IS_TAURI = true;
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

const request = (over = {}) => ({
  kind: 'request',
  id: 3,
  who: 'canary',
  title: 'Needs your input',
  preview: 'Retry or roll back?',
  status: 'open',
  waiting: true,
  createdAt: '2026-08-11 08:47:00',
  lastActivityAt: '2026-08-11 08:47:00',
  taskId: null,
  taskKey: null,
  projectId: null,
  projectName: null,
  answerKind: null,
  context: null,
  options: [],
  agentId: 1,
  ...over,
});

const blocker = (over = {}) => ({
  kind: 'blocker',
  id: 7,
  who: 'Scout',
  title: 'Auth flow',
  preview: 'Which auth flow should the client use?',
  status: 'open',
  waiting: false,
  createdAt: '2026-08-11 09:00:00',
  lastActivityAt: '2026-08-11 09:00:00',
  taskId: 42,
  taskKey: 'PROJ-4',
  projectId: 1,
  projectName: 'Kiyotaka',
  answerKind: 'single_choice',
  context: 'The router already assumes a redirect.',
  options: [
    { id: 1, label: 'PKCE', description: 'recommended' },
    { id: 2, label: 'Implicit', description: '' },
  ],
  agentId: null,
  ...over,
});

const agentItem = (over = {}) => ({
  kind: 'agent',
  id: 5,
  who: 'perf-sentinel',
  title: '',
  preview: '{"status":"preflight_failed"}',
  status: 'open',
  waiting: false,
  createdAt: '2026-08-11 18:28:00',
  lastActivityAt: '2026-08-11 18:28:00',
  taskId: null,
  taskKey: null,
  projectId: null,
  projectName: null,
  answerKind: null,
  context: null,
  options: [],
  agentId: 5,
  agentStatus: 'error',
  ...over,
});

const AGENT = {
  id: 5,
  name: 'perf-sentinel',
  avatarVariant: 'bauhaus',
  avatarSeed: 'perf-1',
  status: 'error',
  lastLine: '{"status":"preflight_failed"}',
  lastSeenAt: '2026-08-11 18:28:00',
  enabled: true,
  watching: true,
};

let HomeView;
beforeEach(async () => {
  vi.clearAllMocks();
  listeners = [];
  IS_TAURI = true;
  listInbox.mockResolvedValue([]);
  getExtAgent.mockResolvedValue(AGENT);
  getExtAgentLogs.mockResolvedValue([]);
  vi.resetModules();
  HomeView = (await import('../HomeView')).default;
});

describe('HomeView', () => {
  it('says all clear when nothing is waiting', async () => {
    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('home.empty.title')).toBeTruthy());
  });

  it('lists questions from tasks and from outside agents in one place', async () => {
    listInbox.mockResolvedValue([request(), blocker()]);

    render(<HomeView />);

    // The point of the page: one list, whatever the asker is.
    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());
    expect(screen.getByText('Scout')).toBeTruthy();
    expect(screen.getByText('home.kindRequest')).toBeTruthy();
    expect(screen.getByText('home.kindBlocker')).toBeTruthy();
    // A task question carries its key, or it cannot be identified across projects.
    expect(screen.getByText('PROJ-4')).toBeTruthy();
  });

  it('counts only what is still unanswered in the header', async () => {
    listInbox.mockResolvedValue([request(), request({ id: 4, status: 'answered' })]);

    render(<HomeView />);

    await waitFor(() =>
      expect(screen.getByText('home.subtitleOpen:{"count":1}')).toBeTruthy()
    );
  });

  it('opens a conversation and sends a reply', async () => {
    listInbox.mockResolvedValue([request()]);
    getAgentRequest.mockResolvedValue({
      id: 3,
      agentId: 1,
      agentName: 'canary',
      title: 'Needs your input',
      status: 'open',
      messages: [
        { id: 1, requestId: 3, role: 'agent', body: 'Retry or roll back?', createdAt: null },
      ],
    });

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindRequest'));

    await waitFor(() => expect(screen.getByText('Retry or roll back?')).toBeTruthy());
    // Something is parked on this answer, so the composer promises it will be
    // released rather than merely stored.
    expect(screen.getByText('home.replyReleases')).toBeTruthy();

    replyAgentRequest.mockResolvedValue({
      id: 3,
      agentName: 'canary',
      status: 'answered',
      messages: [
        { id: 1, requestId: 3, role: 'agent', body: 'Retry or roll back?', createdAt: null },
        { id: 2, requestId: 3, role: 'user', body: 'roll back', createdAt: null },
      ],
    });

    fireEvent.change(screen.getByPlaceholderText('home.replyPlaceholder'), {
      target: { value: 'roll back' },
    });
    fireEvent.click(screen.getByLabelText('home.send'));

    await waitFor(() => expect(replyAgentRequest).toHaveBeenCalledWith(3, 'roll back'));
    await waitFor(() => expect(screen.getByText('roll back')).toBeTruthy());
  });

  it('tells you a reply will only be stored when nothing is parked', async () => {
    listInbox.mockResolvedValue([request({ waiting: false })]);
    getAgentRequest.mockResolvedValue({ id: 3, agentName: 'canary', status: 'open', messages: [] });

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindRequest'));

    await waitFor(() => expect(screen.getByText('home.replyStored')).toBeTruthy());
    expect(screen.queryByText('home.waitingNow')).toBeNull();
  });

  it('refuses to send an empty reply', async () => {
    listInbox.mockResolvedValue([request()]);
    getAgentRequest.mockResolvedValue({ id: 3, agentName: 'canary', status: 'open', messages: [] });

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindRequest'));

    await waitFor(() => expect(screen.getByLabelText('home.send')).toBeTruthy());
    fireEvent.click(screen.getByLabelText('home.send'));

    expect(replyAgentRequest).not.toHaveBeenCalled();
  });

  it('answers a task question through the shared blocker control', async () => {
    listInbox.mockResolvedValue([blocker()]);
    answerBlocker.mockResolvedValue({ summary: 'PKCE' });

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('Scout')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindBlocker'));

    // The options the agent offered, rendered by the same panel the task modal
    // uses rather than a second implementation.
    await waitFor(() => expect(screen.getByText('PKCE')).toBeTruthy());
    expect(screen.getByText('Kiyotaka · PROJ-4')).toBeTruthy();
  });

  it('reloads when a new question arrives while you are looking at the page', async () => {
    listInbox.mockResolvedValue([]);
    render(<HomeView />);
    await waitFor(() => expect(listInbox).toHaveBeenCalledTimes(1));

    listInbox.mockResolvedValue([request()]);
    fire('inbox:changed', { requestId: 3 });

    await waitFor(() => expect(screen.getByText('canary')).toBeTruthy());
  });

  it('also reloads for a blocker raised by a running task', async () => {
    render(<HomeView />);
    await waitFor(() => expect(listInbox).toHaveBeenCalledTimes(1));

    listInbox.mockResolvedValue([blocker()]);
    fire('blocker:raised', { taskId: 42, blockerId: 7 });

    await waitFor(() => expect(screen.getByText('Scout')).toBeTruthy());
  });

  it('surfaces a load failure instead of spinning', async () => {
    listInbox.mockRejectedValue(new Error('database is locked'));

    render(<HomeView />);

    await waitFor(() => expect(screen.getByText('database is locked')).toBeTruthy());
  });

  it('shows a broken agent even though it asked nothing', async () => {
    listInbox.mockResolvedValue([agentItem()]);

    render(<HomeView />);

    // The gap this closes: an agent failing every run needed to reach Home, not
    // just colour a card on a tab you might not be looking at.
    await waitFor(() => expect(screen.getByText('perf-sentinel')).toBeTruthy());
    expect(screen.getByText('home.kindAgent')).toBeTruthy();
    // Localised from the status rather than a label the backend wrote in English.
    expect(screen.getByText('agents.status.error')).toBeTruthy();
    expect(screen.getByText('{"status":"preflight_failed"}')).toBeTruthy();
  });

  it('counts a broken agent as something waiting on you', async () => {
    listInbox.mockResolvedValue([agentItem()]);
    render(<HomeView />);
    await waitFor(() =>
      expect(screen.getByText('home.subtitleOpen:{"count":1}')).toBeTruthy()
    );
  });

  it('opens logs and an ask pane for a broken agent', async () => {
    listInbox.mockResolvedValue([agentItem()]);

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('perf-sentinel')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindAgent'));

    await waitFor(() => expect(getExtAgent).toHaveBeenCalledWith(5));
    expect(screen.getByText('home.agent.logs')).toBeTruthy();
    expect(screen.getByText('home.agent.ask')).toBeTruthy();
    // Logs first: the reason it is here is usually visible in them.
    await waitFor(() => expect(getExtAgentLogs).toHaveBeenCalled());
  });

  it('sends a question to the agent from the ask pane', async () => {
    listInbox.mockResolvedValue([agentItem()]);
    createAgentRequest.mockResolvedValue({ id: 9 });

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('perf-sentinel')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindAgent'));
    await waitFor(() => expect(screen.getByText('home.agent.ask')).toBeTruthy());
    fireEvent.click(screen.getByText('home.agent.ask'));

    const box = await waitFor(() => screen.getByPlaceholderText('home.agent.askPlaceholder'));
    fireEvent.change(box, { target: { value: 'why did preflight fail?' } });
    fireEvent.click(screen.getByText('home.agent.askSend'));

    await waitFor(() =>
      expect(createAgentRequest).toHaveBeenCalledWith(
        5,
        'perf-sentinel',
        'home.agent.askTitle',
        'why did preflight fail?'
      )
    );
    // Reloaded, because the new thread only appears via the inbox.
    await waitFor(() => expect(listInbox).toHaveBeenCalledTimes(2));
  });

  it('refuses to send an empty question', async () => {
    listInbox.mockResolvedValue([agentItem()]);
    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('perf-sentinel')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindAgent'));
    await waitFor(() => expect(screen.getByText('home.agent.ask')).toBeTruthy());
    fireEvent.click(screen.getByText('home.agent.ask'));

    await waitFor(() => expect(screen.getByText('home.agent.askSend')).toBeTruthy());
    fireEvent.click(screen.getByText('home.agent.askSend'));

    expect(createAgentRequest).not.toHaveBeenCalled();
  });

  it('shows the existing thread rather than starting a second one', async () => {
    // A thread the user already started with this agent: waiting on the agent, so
    // it is in the list but not in the count.
    const thread = request({ id: 9, agentId: 5, who: 'perf-sentinel', status: 'answered' });
    listInbox.mockResolvedValue([agentItem(), thread]);
    getAgentRequest.mockResolvedValue({
      id: 9,
      agentName: 'perf-sentinel',
      status: 'answered',
      messages: [{ id: 1, requestId: 9, role: 'user', body: 'why did preflight fail?' }],
    });

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('home.kindAgent')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindAgent'));
    await waitFor(() => expect(screen.getByText('home.agent.ask')).toBeTruthy());
    fireEvent.click(screen.getByText('home.agent.ask'));

    // The conversation, not a fresh composer — an agent collecting one message at a
    // time should not be handed a pile of separate threads.
    await waitFor(() => expect(screen.getByText('why did preflight fail?')).toBeTruthy());
    expect(screen.queryByPlaceholderText('home.agent.askPlaceholder')).toBeNull();
  });

  const action = (over = {}) => ({
    ...request({ id: 12, status: 'open' }),
    requestKind: 'action',
    link: 'https://git.kiyotaka.dev/x/-/merge_requests/24',
    title: 'Ready for you to merge',
    preview: '{"status":"draft_mr_created","url":"https://git.kiyotaka.dev/x/-/merge_requests/24"}',
    who: 'canary-remediator',
    waiting: false,
    ...over,
  });

  it('shows a produced merge request as something ready for you', async () => {
    listInbox.mockResolvedValue([action()]);

    render(<HomeView />);

    await waitFor(() => expect(screen.getByText('canary-remediator')).toBeTruthy());
    // Its own label: this is not a question and not a broken agent.
    expect(screen.getByText('home.kindAction')).toBeTruthy();
  });

  it('offers the merge request as a link, not a chat', async () => {
    listInbox.mockResolvedValue([action()]);

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('home.kindAction')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindAction'));

    const link = await waitFor(() => screen.getByText('home.action.open').closest('a'));
    expect(link.getAttribute('href')).toBe('https://git.kiyotaka.dev/x/-/merge_requests/24');
    expect(link.getAttribute('target')).toBe('_blank');
    // Nothing to say back to a merge request.
    expect(screen.queryByPlaceholderText('home.replyPlaceholder')).toBeNull();
    // And the board does not claim to merge it for you.
    expect(screen.getByText('home.action.doneHint')).toBeTruthy();
  });

  it('clears an action when you mark it handled', async () => {
    listInbox.mockResolvedValue([action()]);
    closeAgentRequest.mockResolvedValue();

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('home.kindAction')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindAction'));
    await waitFor(() => expect(screen.getByText('home.action.done')).toBeTruthy());

    fireEvent.click(screen.getByText('home.action.done'));

    await waitFor(() => expect(closeAgentRequest).toHaveBeenCalledWith(12));
    await waitFor(() => expect(listInbox).toHaveBeenCalledTimes(2));
  });

  it('copes with an action whose line carried no link', async () => {
    listInbox.mockResolvedValue([action({ link: '' })]);

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('home.kindAction')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindAction'));

    await waitFor(() => expect(screen.getByText('home.action.noLink')).toBeTruthy());
    expect(screen.queryByText('home.action.open')).toBeNull();
    // Still clearable, so it cannot get stuck in the inbox.
    expect(screen.getByText('home.action.done')).toBeTruthy();
  });

  it('does not treat an action as the agent conversation', async () => {
    // Both for the same agent: the Ask pane must offer a composer, not adopt the
    // merge request as a thread to reply into.
    listInbox.mockResolvedValue([agentItem({ agentId: 5 }), action({ agentId: 5 })]);

    render(<HomeView />);
    await waitFor(() => expect(screen.getByText('home.kindAgent')).toBeTruthy());
    fireEvent.click(screen.getByText('home.kindAgent'));
    await waitFor(() => expect(screen.getByText('home.agent.ask')).toBeTruthy());
    fireEvent.click(screen.getByText('home.agent.ask'));

    await waitFor(() =>
      expect(screen.getByPlaceholderText('home.agent.askPlaceholder')).toBeTruthy()
    );
  });

  it('says the inbox is desktop-only in a browser', async () => {
    IS_TAURI = false;
    vi.resetModules();
    const Fresh = (await import('../HomeView')).default;

    render(<Fresh />);

    expect(screen.getByText('home.desktopOnly')).toBeTruthy();
  });
});
