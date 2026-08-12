import { AlertTriangle, Check, HandHelping, Loader, Moon, Pause, PlugZap } from 'lucide-react';

/**
 * How every agent status looks, in one place.
 *
 * The colour is the whole point of the view: at a glance across a grid of cards,
 * orange means an agent is working and red means one is stuck waiting on you.
 * Those two carry meaning, so nothing else is allowed to use them — idle and
 * offline are deliberately colourless so that a screen with nothing wrong on it
 * is quiet.
 *
 * Keys match the status strings in services/agent_watch.rs.
 */
export const AGENT_STATUS = {
  working: {
    labelKey: 'agents.status.working',
    icon: Loader,
    dot: 'bg-claude',
    text: 'text-claude',
    ring: 'ring-claude/60',
    glow: 'shadow-[0_0_18px_-4px_rgba(218,119,86,0.65)]',
    // The only two states worth animating: both mean "this is happening now".
    animated: true,
  },
  needs_help: {
    labelKey: 'agents.status.needsHelp',
    icon: HandHelping,
    dot: 'bg-red-500',
    text: 'text-red-400',
    ring: 'ring-red-500/60',
    glow: 'shadow-[0_0_18px_-4px_rgba(239,68,68,0.7)]',
    animated: true,
  },
  error: {
    labelKey: 'agents.status.error',
    icon: AlertTriangle,
    dot: 'bg-red-500/70',
    text: 'text-red-400/90',
    ring: 'ring-red-500/30',
    glow: '',
    animated: false,
  },
  done: {
    labelKey: 'agents.status.done',
    icon: Check,
    dot: 'bg-emerald-400',
    text: 'text-emerald-400',
    ring: 'ring-emerald-400/40',
    glow: '',
    animated: false,
  },
  idle: {
    labelKey: 'agents.status.idle',
    icon: Moon,
    dot: 'bg-surface-500',
    text: 'text-surface-400',
    ring: 'ring-surface-600/50',
    glow: '',
    animated: false,
  },
  offline: {
    labelKey: 'agents.status.offline',
    icon: PlugZap,
    dot: 'bg-surface-600',
    text: 'text-surface-500',
    ring: 'ring-surface-700/50',
    glow: '',
    animated: false,
  },
  paused: {
    labelKey: 'agents.status.paused',
    icon: Pause,
    dot: 'bg-amber-400/80',
    text: 'text-amber-400/90',
    ring: 'ring-amber-400/30',
    glow: '',
    animated: false,
  },
};

/** Never returns undefined: a status written by a newer build still renders. */
export function statusMeta(status) {
  return AGENT_STATUS[status] || AGENT_STATUS.offline;
}

/** Statuses that mean the user has something to do. Drives sorting and badges. */
export function needsAttention(status) {
  return status === 'needs_help' || status === 'error';
}

/**
 * Sort order for the grid: whoever needs you first, then whoever is busy, then
 * everyone at rest. Within a group, alphabetical, so cards do not swap places
 * every time a line arrives.
 */
const RANK = { needs_help: 0, error: 1, working: 2, done: 3, idle: 4, paused: 5, offline: 6 };

export function compareAgents(a, b) {
  const rank = (s) => (RANK[s] === undefined ? 99 : RANK[s]);
  return rank(a.status) - rank(b.status) || a.name.localeCompare(b.name);
}

/**
 * "3m ago" for a SQLite local-time timestamp.
 *
 * The backend writes `datetime('now','localtime')`, which has no zone suffix, so
 * `new Date()` would read it as UTC and show every agent as hours in the future.
 * The space is replaced to keep Safari/WebKit — which is what Tauri renders in on
 * macOS — from rejecting the string outright.
 */
export function timeAgo(ts, now = Date.now()) {
  if (!ts) return '';
  const parsed = new Date(ts.includes('T') ? ts : ts.replace(' ', 'T'));
  if (Number.isNaN(parsed.getTime())) return '';
  const secs = Math.max(0, Math.round((now - parsed.getTime()) / 1000));
  if (secs < 10) return 'just now';
  if (secs < 60) return `${secs}s ago`;
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}m ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.floor(hours / 24)}d ago`;
}

/** Avatar looks a new agent can be given. Values are boring-avatars variants. */
export const AGENT_AVATAR_VARIANTS = ['beam', 'marble', 'bauhaus', 'ring', 'sunset', 'pixel'];
