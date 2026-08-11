import { describe, it, expect } from 'vitest';
import { compareAgents, needsAttention, statusMeta, timeAgo } from '../agentStatus';

describe('statusMeta', () => {
  it('gives working and needs-help the two meaningful colours', () => {
    // The whole view is read by colour, so these two are the contract: orange for
    // busy, red for stuck. Everything else must stay out of that vocabulary.
    expect(statusMeta('working').dot).toBe('bg-claude');
    expect(statusMeta('needs_help').dot).toBe('bg-red-500');
    expect(statusMeta('idle').dot).not.toMatch(/claude|red/);
    expect(statusMeta('offline').dot).not.toMatch(/claude|red/);
  });

  it('animates only the states that mean something is happening now', () => {
    expect(statusMeta('working').animated).toBe(true);
    expect(statusMeta('needs_help').animated).toBe(true);
    expect(statusMeta('idle').animated).toBe(false);
    expect(statusMeta('done').animated).toBe(false);
    expect(statusMeta('paused').animated).toBe(false);
  });

  it('falls back rather than returning undefined for an unknown status', () => {
    // A status written by a newer backend must still render a card.
    expect(statusMeta('teleporting')).toBe(statusMeta('offline'));
    expect(statusMeta(undefined).labelKey).toBeDefined();
  });
});

describe('needsAttention', () => {
  it('is true only for states the user has to act on', () => {
    expect(needsAttention('needs_help')).toBe(true);
    expect(needsAttention('error')).toBe(true);
    expect(needsAttention('working')).toBe(false);
    expect(needsAttention('idle')).toBe(false);
  });
});

describe('compareAgents', () => {
  const agent = (name, status) => ({ name, status });

  it('puts whoever needs you first and whoever is resting last', () => {
    const sorted = [
      agent('idle-one', 'idle'),
      agent('busy', 'working'),
      agent('stuck', 'needs_help'),
      agent('off', 'offline'),
      agent('broken', 'error'),
    ]
      .sort(compareAgents)
      .map((a) => a.name);

    expect(sorted).toEqual(['stuck', 'broken', 'busy', 'idle-one', 'off']);
  });

  it('breaks ties alphabetically so cards do not shuffle on every log line', () => {
    const sorted = [agent('zeta', 'working'), agent('alpha', 'working')]
      .sort(compareAgents)
      .map((a) => a.name);
    expect(sorted).toEqual(['alpha', 'zeta']);
  });
});

describe('timeAgo', () => {
  // The backend writes datetime('now','localtime') — no zone suffix. Parsed as
  // UTC that reads hours into the future, which showed every agent as "just now"
  // forever. The space has to become a T for WebKit, which is what Tauri renders
  // in on macOS.
  const local = (d) =>
    `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')} ` +
    `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}:${String(d.getSeconds()).padStart(2, '0')}`;

  it('reads a SQLite localtime stamp as local, not UTC', () => {
    const now = new Date('2026-08-11T12:00:00');
    const fiveMinutesAgo = new Date(now.getTime() - 5 * 60 * 1000);
    expect(timeAgo(local(fiveMinutesAgo), now.getTime())).toBe('5m ago');
  });

  it('scales the unit with the gap', () => {
    const now = new Date('2026-08-11T12:00:00');
    const at = (ms) => timeAgo(local(new Date(now.getTime() - ms)), now.getTime());

    expect(at(2 * 1000)).toBe('just now');
    expect(at(30 * 1000)).toBe('30s ago');
    expect(at(3 * 60 * 1000)).toBe('3m ago');
    expect(at(4 * 3600 * 1000)).toBe('4h ago');
    expect(at(3 * 24 * 3600 * 1000)).toBe('3d ago');
  });

  it('also accepts an ISO stamp, which live events carry', () => {
    const now = Date.parse('2026-08-11T12:00:00Z');
    expect(timeAgo('2026-08-11T11:58:00Z', now)).toBe('2m ago');
  });

  it('never shows a negative age for a clock skewed into the future', () => {
    const now = new Date('2026-08-11T12:00:00');
    const ahead = new Date(now.getTime() + 60 * 1000);
    expect(timeAgo(local(ahead), now.getTime())).toBe('just now');
  });

  it('returns empty for nothing and for junk rather than Invalid Date', () => {
    expect(timeAgo(null)).toBe('');
    expect(timeAgo(undefined)).toBe('');
    expect(timeAgo('not a date')).toBe('');
  });
});
