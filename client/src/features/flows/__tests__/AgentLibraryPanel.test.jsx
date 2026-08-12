import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

const api = {
  listFlowAgents: vi.fn(),
  createFlowAgent: vi.fn(),
  updateFlowAgent: vi.fn(),
  deleteFlowAgent: vi.fn(),
  listCustomSkills: vi.fn(),
  listMcpServers: vi.fn(),
  listAgents: vi.fn(),
};

vi.mock('../../../lib/api', () => ({ api }));
vi.mock('../../../lib/useModels', () => ({
  useModels: () => ({
    models: [
      { value: 'sonnet', label: 'Sonnet' },
      { value: 'opus', label: 'Opus' },
    ],
  }),
}));

const { default: AgentLibraryPanel } = await import('../AgentLibraryPanel');

const existing = {
  id: 4,
  projectId: 7,
  name: 'Builder',
  description: 'Builds features',
  color: '#3B82F6',
  avatarSeed: 'builder',
  prompt: 'Implement carefully.',
  model: 'sonnet',
  thinkingEffort: 'medium',
  permissionMode: 'inherit',
  allowedTools: '',
  skills: [],
  mcpServers: {},
  memory: 'Prefer small commits.',
};

beforeEach(() => {
  vi.clearAllMocks();
  api.listFlowAgents.mockResolvedValue([]);
  api.listCustomSkills.mockResolvedValue([{ name: 'security-review' }]);
  api.listMcpServers.mockResolvedValue([{ name: 'gitlab', status: 'Connected' }]);
  api.listAgents.mockResolvedValue([
    { name: 'code-reviewer', description: 'Reviews code', model: 'opus', tools: 'Read,Edit' },
  ]);
  api.createFlowAgent.mockResolvedValue({ ...existing, id: 10, name: 'Reviewer' });
  api.updateFlowAgent.mockResolvedValue(existing);
  api.deleteFlowAgent.mockResolvedValue(undefined);
});

describe('AgentLibraryPanel', () => {
  it('creates a project Flow agent with selected skills and parsed MCP JSON', async () => {
    render(<AgentLibraryPanel projectId={7} />);
    fireEvent.click(await screen.findByRole('button', { name: /new flow agent/i }));
    fireEvent.change(screen.getByLabelText(/^name$/i), { target: { value: 'Reviewer' } });
    fireEvent.click(screen.getByRole('checkbox', { name: /security-review/i }));
    fireEvent.change(screen.getByLabelText(/additional mcp servers/i), {
      target: { value: '{"gitlab":{"command":"gitlab-mcp"}}' },
    });
    fireEvent.click(screen.getByRole('button', { name: /^create$/i }));

    await waitFor(() =>
      expect(api.createFlowAgent).toHaveBeenCalledWith(
        expect.objectContaining({
          projectId: 7,
          name: 'Reviewer',
          skills: ['security-review'],
          mcpServers: { gitlab: { command: 'gitlab-mcp' } },
        }),
      ),
    );
  });

  it('blocks invalid MCP JSON and explains how to fix it', async () => {
    render(<AgentLibraryPanel projectId={7} />);
    fireEvent.click(await screen.findByRole('button', { name: /new flow agent/i }));
    fireEvent.change(screen.getByLabelText(/^name$/i), { target: { value: 'Reviewer' } });
    fireEvent.change(screen.getByLabelText(/additional mcp servers/i), { target: { value: '{bad' } });
    fireEvent.click(screen.getByRole('button', { name: /^create$/i }));

    expect(await screen.findByText(/valid json object/i)).toBeInTheDocument();
    expect(api.createFlowAgent).not.toHaveBeenCalled();
  });

  it('does not allow an empty selected-tools permission mode', async () => {
    render(<AgentLibraryPanel projectId={7} />);
    fireEvent.click(await screen.findByRole('button', { name: /new flow agent/i }));
    fireEvent.change(screen.getByLabelText(/^name$/i), { target: { value: 'Reviewer' } });
    fireEvent.change(screen.getByLabelText(/permissions/i), { target: { value: 'allow-tools' } });
    fireEvent.click(screen.getByRole('button', { name: /^create$/i }));

    expect(await screen.findByText(/choose at least one allowed tool or skill/i)).toBeInTheDocument();
    expect(api.createFlowAgent).not.toHaveBeenCalled();
  });

  it('edits persistent memory', async () => {
    api.listFlowAgents.mockResolvedValue([existing]);
    render(<AgentLibraryPanel projectId={7} />);
    fireEvent.click(await screen.findByRole('button', { name: /edit builder/i }));
    fireEvent.change(screen.getByLabelText(/persistent memory/i), { target: { value: 'Remember review feedback.' } });
    fireEvent.click(screen.getByRole('button', { name: /save changes/i }));

    await waitFor(() =>
      expect(api.updateFlowAgent).toHaveBeenCalledWith(
        4,
        expect.objectContaining({ memory: 'Remember review feedback.' }),
      ),
    );
  });

  it('clears memory without losing the rest of the agent settings', async () => {
    api.listFlowAgents.mockResolvedValue([existing]);
    render(<AgentLibraryPanel projectId={7} />);
    fireEvent.click(await screen.findByRole('button', { name: /edit builder/i }));
    fireEvent.click(screen.getByRole('button', { name: /clear memory/i }));
    fireEvent.click(screen.getByRole('button', { name: /save changes/i }));

    await waitFor(() => expect(api.updateFlowAgent).toHaveBeenCalledWith(4, expect.objectContaining({
      name: 'Builder', model: 'sonnet', memory: '',
    })));
  });

  it('preserves a shared agent scope when editing from a project', async () => {
    api.listFlowAgents.mockResolvedValue([{ ...existing, projectId: null, name: 'Shared builder' }]);
    render(<AgentLibraryPanel projectId={7} />);
    fireEvent.click(await screen.findByRole('button', { name: /edit shared builder/i }));
    fireEvent.click(screen.getByRole('button', { name: /save changes/i }));

    await waitFor(() =>
      expect(api.updateFlowAgent).toHaveBeenCalledWith(4, expect.objectContaining({ projectId: null })),
    );
  });

  it('requires confirmation before deleting', async () => {
    api.listFlowAgents.mockResolvedValue([existing]);
    render(<AgentLibraryPanel projectId={7} />);
    fireEvent.click(await screen.findByRole('button', { name: /delete builder/i }));
    expect(api.deleteFlowAgent).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: /^delete$/i }));

    await waitFor(() => expect(api.deleteFlowAgent).toHaveBeenCalledWith(4));
  });

  it('imports Claude Manager agent details into a new draft', async () => {
    render(<AgentLibraryPanel projectId={7} />);
    fireEvent.click(await screen.findByRole('button', { name: /new flow agent/i }));
    fireEvent.change(screen.getByLabelText(/import from claude manager/i), {
      target: { value: 'code-reviewer' },
    });

    expect(screen.getByLabelText(/^name$/i)).toHaveValue('code-reviewer');
    expect(screen.getByLabelText(/description/i)).toHaveValue('Reviews code');
    expect(screen.getByLabelText(/model/i)).toHaveValue('opus');
  });

  it('always opens New when optional discovery APIs are missing', async () => {
    const custom = api.listCustomSkills;
    const servers = api.listMcpServers;
    const agents = api.listAgents;
    api.listCustomSkills = undefined;
    api.listMcpServers = undefined;
    api.listAgents = undefined;
    render(<AgentLibraryPanel projectId={7} />);

    fireEvent.click(await screen.findByRole('button', { name: /new flow agent/i }));
    expect(screen.getByLabelText(/^name$/i)).toBeInTheDocument();
    api.listCustomSkills = custom;
    api.listMcpServers = servers;
    api.listAgents = agents;
  });

  it('normalizes malformed discovery responses to empty lists', async () => {
    api.listFlowAgents.mockResolvedValue({ error: 'not an array' });
    api.listCustomSkills.mockResolvedValue(null);
    api.listMcpServers.mockResolvedValue({});
    api.listAgents.mockResolvedValue('bad');
    render(<AgentLibraryPanel projectId={7} />);

    fireEvent.click(await screen.findByRole('button', { name: /new flow agent/i }));
    expect(screen.getByLabelText(/^name$/i)).toBeInTheDocument();
    expect(screen.queryByLabelText(/import from claude manager/i)).not.toBeInTheDocument();
  });
});
