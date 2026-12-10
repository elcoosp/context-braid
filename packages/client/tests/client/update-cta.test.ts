/**
 * M23 (`docs/milestones/M23.md`) — the client-side verdict → CTA mapping.
 *
 * Milestone acceptance criteria pinned here (quote for plan-fidelity):
 * - **M23 A1** — "a new Raycast against an old daemon shows an actionable
 *   message": the verdict (computed locally with the same engine the
 *   daemon runs, `braid_proto::v2::evaluate_compatibility`) maps to one
 *   "Update the daemon" call-to-action.
 * - **M23 T3** — "Raycast/app/extension popup show a single clear
 *   'Update X' call-to-action": exactly one target per verdict, `null`
 *   when nothing needs updating.
 */
import { describe, expect, it } from 'vitest';
import { updateCallToAction } from '../../src/update-cta';
import {
  compatibilityVerdictSchema,
  sessionCapabilitiesSchema,
} from '../../src/validators';
import type { CompatibilityVerdict } from '../../src/types';

const okVerdict: CompatibilityVerdict = {
  status: 'ok',
  degraded_features: [],
  reason: 'raycast 0.3.0 is inside the supported window [0.3.0, latest]',
};

const upgradeDaemon: CompatibilityVerdict = {
  status: 'upgrade_daemon',
  degraded_features: [],
  reason:
    'daemon 0.2.0 is older than the supported minimum 0.3.0; update the daemon',
};

const upgradeClient: CompatibilityVerdict = {
  status: 'upgrade_client',
  degraded_features: [],
  reason:
    'extension 0.1.0 is older than the supported minimum 0.2.0; update the extension',
};

const degraded: CompatibilityVerdict = {
  status: 'degraded',
  degraded_features: ['dashboard.subscription', 'asp.v1'],
  reason: 'raycast tops out at v1; 2 feature(s) unavailable on that protocol range',
};

describe('M23 T3 — update call-to-action', () => {
  it('M23 A1: an old daemon produces one actionable "Update the daemon" CTA', () => {
    const cta = updateCallToAction(upgradeDaemon);
    expect(cta.target).toBe('daemon');
    expect(cta.label).toBe('Update the daemon');
    expect(cta.detail).toContain('0.2.0');
  });

  it('M23 T1: a too-old client produces exactly one "Update this app" CTA', () => {
    const cta = updateCallToAction(upgradeClient);
    expect(cta.target).toBe('client');
    expect(cta.label).toBe('Update this app');
  });

  it('M23 T1: degraded names the unavailable features and pushes no update', () => {
    const cta = updateCallToAction(degraded);
    expect(cta.target).toBeNull();
    expect(cta.detail).toContain('dashboard.subscription');
    expect(cta.detail).toContain('asp.v1');
  });

  it('M23 T1: ok produces no CTA at all', () => {
    const cta = updateCallToAction(okVerdict);
    expect(cta.target).toBeNull();
    expect(cta.label).toBe('');
  });
});

describe('M23 T1 — verdict validators match the wire shape', () => {
  it('a real capabilities payload parses through the zod validator', () => {
    const caps = {
      protocol: 'v2',
      heartbeat_ms: 15_000,
      max_frame: 1_048_576,
      events: ['dashboard.updated'],
      features: ['focus.routing'],
      daemon_version: '0.2.0',
      server_time_ms: 1_765_000_000_000,
      compatibility: {
        status: 'upgrade_client',
        degraded_features: [],
        reason: 'extension 0.1.0 is older than the supported minimum 0.2.0; update the extension',
      },
    };
    const parsed = sessionCapabilitiesSchema.safeParse(caps);
    expect(parsed.success).toBe(true);
  });

  it('a capabilities payload without a verdict (pre-M23 daemon) still parses', () => {
    const caps = {
      protocol: 'v2',
      heartbeat_ms: 15_000,
      max_frame: 1_048_576,
      events: ['dashboard.updated'],
      features: ['focus.routing'],
      daemon_version: '0.2.0',
      server_time_ms: 1_765_000_000_000,
    };
    expect(sessionCapabilitiesSchema.safeParse(caps).success).toBe(true);
  });

  it('the verdict schema rejects an unknown status', () => {
    expect(
      compatibilityVerdictSchema.safeParse({
        status: 'incompatible',
        degraded_features: [],
        reason: '',
      }).success,
    ).toBe(false);
  });
});
