import { beforeEach, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

const api = {
  getRoles: vi.fn(),
  createRole: vi.fn(),
  updateRole: vi.fn(),
  deleteRole: vi.fn(),
  promoteRoleToAgent: vi.fn(),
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
  useModels: () => ({ models: [{ value: 'sonnet', label: 'Sonnet' }] }),
}));
vi.mock('../../../i18n/I18nProvider', () => ({
  useTranslation: () => ({
    t: (key) => ({ 'roles.title': 'Roles', 'roles.noRoles': 'No roles yet', 'roles.addRole': 'Add Role' })[key] || key,
  }),
}));

const { default: RolesModal } = await import('../RolesModal');

beforeEach(() => {
  vi.clearAllMocks();
  api.getRoles.mockResolvedValue([
    {
      id: 3,
      project_id: 7,
      name: 'Developer',
      description: 'Builds the product',
      prompt: 'Write solid code.',
      color: '#3B82F6',
    },
  ]);
  api.promoteRoleToAgent.mockResolvedValue({ id: 12, projectId: 7, name: 'Developer' });
  api.listFlowAgents.mockResolvedValue([]);
  api.listCustomSkills.mockResolvedValue([]);
  api.listMcpServers.mockResolvedValue([]);
  api.listAgents.mockResolvedValue([]);
});

it('promotes a role and switches to the Flow agents tab', async () => {
  render(<RolesModal projectId={7} projectName="Board" onClose={() => {}} />);
  fireEvent.click(await screen.findByRole('button', { name: /promote developer to flow agent/i }));

  await waitFor(() => expect(api.promoteRoleToAgent).toHaveBeenCalledWith(3, 7));
  expect(await screen.findByRole('heading', { name: /flow agents/i })).toBeInTheDocument();
});
