import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, waitFor, fireEvent } from '@testing-library/react';

// Board pulls in the whole board surface; stub the leaves so this stays a wiring test.
const inboxCount = vi.fn();
vi.mock('../../../lib/api', () => ({
  api: { getGitHubIssues: vi.fn().mockResolvedValue([]), inboxCount: () => inboxCount() },
  notifyError: vi.fn(),
}));

// Captured so a test can fire an inbox event and watch the badge follow.
let listeners = [];
vi.mock('../../../lib/tauriEvents', () => ({
  IS_TAURI: true,
  tauriListen: (event, cb) => {
    listeners.push({ event, cb });
    return () => {
      listeners = listeners.filter((l) => l.cb !== cb);
    };
  },
}));

vi.mock('../../../i18n/I18nProvider', () => ({
  useTranslation: () => ({ t: (k) => k }),
}));

vi.mock('../Column', () => ({ default: () => <div /> }));
vi.mock('../ListView', () => ({ default: () => <div /> }));
vi.mock('../GitHubIssuesPanel', () => ({ default: () => <div /> }));

vi.mock('../../home/HomeView', () => ({
  default: ({ onOpenAgents }) => (
    <div data-testid="home-view">
      <button onClick={onOpenAgents}>go-to-agents</button>
    </div>
  ),
}));
vi.mock('../../agents/AgentsView', () => ({
  default: () => <div data-testid="agents-view">agents</div>,
}));

const fire = (event, payload) =>
  listeners.filter((l) => l.event === event).forEach((l) => l.cb(payload));

const TASKS = [
  { id: 1, status: 'done', model_used: 'sonnet', tags: '["api"]' },
  { id: 2, status: 'backlog', model_used: 'opus', tags: '["ui"]' },
];

let Board;

beforeEach(async () => {
  vi.clearAllMocks();
  listeners = [];
  inboxCount.mockResolvedValue(0);
  ({ default: Board } = await import('../Board'));
});

afterEach(() => {
  vi.resetModules();
});

const renderBoard = () =>
  render(<Board tasks={TASKS} projectId={42} project={{ name: 'repo' }} onViewDetail={vi.fn()} />);

// Scoped to the tab rather than the page: the board also renders per-model task
// counts, so a bare getByText('1') matches those too.
const homeTab = () => screen.getByText('home.tab').closest('button');

describe('Board home and agents tab wiring', () => {
  it('puts both tabs in the project view strip', () => {
    renderBoard();
    expect(screen.getByText('home.tab')).toBeInTheDocument();
    expect(screen.getByText('agents.tab')).toBeInTheDocument();
  });

  it('leaves the board as the landing view', () => {
    renderBoard();
    // Neither pane is mounted until asked for: both are lazy, and the console
    // carries an event subscription a user who never opens it should not pay for.
    expect(screen.queryByTestId('home-view')).not.toBeInTheDocument();
    expect(screen.queryByTestId('agents-view')).not.toBeInTheDocument();
  });

  it('renders each view when its tab is selected', async () => {
    renderBoard();

    fireEvent.click(screen.getByText('home.tab'));
    await waitFor(() => expect(screen.getByTestId('home-view')).toBeInTheDocument());

    fireEvent.click(screen.getByText('agents.tab'));
    await waitFor(() => expect(screen.getByTestId('agents-view')).toBeInTheDocument());
    expect(screen.queryByTestId('home-view')).not.toBeInTheDocument();
  });

  it('shows the waiting count on the Home tab', async () => {
    inboxCount.mockResolvedValue(3);
    renderBoard();
    await waitFor(() => expect(homeTab()).toHaveTextContent('3'));
  });

  it('hides the badge when nothing is waiting', async () => {
    inboxCount.mockResolvedValue(0);
    renderBoard();
    await waitFor(() => expect(inboxCount).toHaveBeenCalled());
    // A zero badge is noise: an empty inbox should look like an ordinary tab.
    expect(homeTab()).not.toHaveTextContent('0');
  });

  it('re-reads the count when a question arrives or is answered', async () => {
    inboxCount.mockResolvedValue(0);
    renderBoard();
    await waitFor(() => expect(inboxCount).toHaveBeenCalledTimes(1));

    inboxCount.mockResolvedValue(1);
    fire('inbox:changed', { requestId: 7 });
    await waitFor(() => expect(homeTab()).toHaveTextContent('1'));

    inboxCount.mockResolvedValue(2);
    fire('blocker:raised', { taskId: 1, blockerId: 2 });
    await waitFor(() => expect(homeTab()).toHaveTextContent('2'));
  });

  it('follows the empty-state link from Home into Agents', async () => {
    renderBoard();
    fireEvent.click(screen.getByText('home.tab'));
    await waitFor(() => expect(screen.getByTestId('home-view')).toBeInTheDocument());

    fireEvent.click(screen.getByText('go-to-agents'));

    await waitFor(() => expect(screen.getByTestId('agents-view')).toBeInTheDocument());
  });

  it('survives an api surface without the count command', async () => {
    // What an older build or a partial mock looks like. The badge is decoration;
    // it must not be able to take the board down.
    inboxCount.mockImplementation(() => {
      throw new TypeError('api.inboxCount is not a function');
    });

    renderBoard();

    expect(screen.getByText('home.tab')).toBeInTheDocument();
    fireEvent.click(screen.getByText('agents.tab'));
    await waitFor(() => expect(screen.getByTestId('agents-view')).toBeInTheDocument());
  });
});
