import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor, fireEvent } from '@testing-library/react';

const listInbox = vi.fn();
const getAgentRequest = vi.fn();
const replyAgentRequest = vi.fn();
const closeAgentRequest = vi.fn();
const answerBlocker = vi.fn();

vi.mock('../../../lib/api', () => ({
  api: { listInbox, getAgentRequest, replyAgentRequest, closeAgentRequest, answerBlocker },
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

let HomeView;
beforeEach(async () => {
  vi.clearAllMocks();
  listeners = [];
  IS_TAURI = true;
  listInbox.mockResolvedValue([]);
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

  it('says the inbox is desktop-only in a browser', async () => {
    IS_TAURI = false;
    vi.resetModules();
    const Fresh = (await import('../HomeView')).default;

    render(<Fresh />);

    expect(screen.getByText('home.desktopOnly')).toBeTruthy();
  });
});
