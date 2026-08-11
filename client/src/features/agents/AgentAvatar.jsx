import Avatar from 'boring-avatars';
import { AVATAR_COLORS } from '../../lib/constants';
import { statusMeta } from './agentStatus';

/**
 * An agent's face, with its state drawn around it rather than next to it.
 *
 * The avatar is seeded by `avatarSeed` and not by the name, so renaming an agent
 * keeps the face you have learned to recognise. The seed is set once at creation;
 * falling back to the name only matters for rows written before that.
 */
export default function AgentAvatar({ agent, size = 40, showPulse = true }) {
  const meta = statusMeta(agent.status);
  const seed = agent.avatarSeed || agent.name;
  const pulse = showPulse && meta.animated;
  const pulseClass = agent.status === 'needs_help' ? 'animate-agent-alert' : 'animate-agent-ring';

  return (
    <span className="relative inline-flex shrink-0" style={{ width: size, height: size }}>
      <span
        className={`inline-flex rounded-full ring-2 ${meta.ring} ${pulse ? pulseClass : ''}`}
        style={{ width: size, height: size }}
      >
        <Avatar
          size={size}
          name={seed}
          variant={agent.avatarVariant || 'beam'}
          colors={AVATAR_COLORS}
        />
      </span>
      {/* Status dot doubles as the non-animated carrier of the same information,
          which is what a reduced-motion viewer is left with. */}
      <span
        className={`absolute -bottom-0.5 -right-0.5 rounded-full border-2 border-surface-900 ${meta.dot}`}
        style={{ width: Math.max(9, size * 0.28), height: Math.max(9, size * 0.28) }}
      />
    </span>
  );
}
