import { render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import ProjectAvatar from '../ProjectAvatar';

vi.mock('boring-avatars', () => ({
  default: ({ size, name, variant }) => (
    <div data-testid="generated-project-avatar" data-size={size} data-name={name} data-variant={variant} />
  ),
}));

describe('ProjectAvatar', () => {
  it('renders the OpenMarket mark as a branded project avatar', () => {
    render(<ProjectAvatar size={48} name="OpenMarket" icon="openmarket" />);

    const avatar = screen.getByTestId('openmarket-project-avatar');
    expect(avatar).toHaveStyle({ width: '48px', height: '48px' });
    expect(avatar.querySelector('svg')).not.toBeNull();
    expect(screen.queryByTestId('generated-project-avatar')).toBeNull();
  });

  it('keeps existing generated avatar variants unchanged', () => {
    render(<ProjectAvatar size={36} name="Board" icon="beam" />);

    expect(screen.getByTestId('generated-project-avatar')).toHaveAttribute('data-variant', 'beam');
    expect(screen.queryByTestId('openmarket-project-avatar')).toBeNull();
  });
});
