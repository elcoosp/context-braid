import { describe, expect, it } from 'vitest';
import {
  dashboardPayloadSchema,
  projectWorkspaceSchema,
  tabContextPayloadSchema,
} from '@context-braid/client';
import {
  dashboardFixture,
  projectWorkspaceFixture,
  tabContextFixture,
} from './fixtures';

describe('M6-schema fixtures (M24 T2)', () => {
  it('every fixture validates against the generated zod validators', () => {
    expect(tabContextPayloadSchema.safeParse(tabContextFixture()).success).toBe(true);
    expect(
      projectWorkspaceSchema.safeParse(projectWorkspaceFixture({ repoIndex: 3 })).success,
    ).toBe(true);
    expect(dashboardPayloadSchema.safeParse(dashboardFixture(5)).success).toBe(true);
  });

  it('overrides keep validator parity only when fields are legal', () => {
    const tab = tabContextFixture({ status: 'needs_attention', tab_id: 99 });
    expect(tab.status).toBe('needs_attention');
    expect(tabContextPayloadSchema.safeParse(tab).success).toBe(true);
    expect(() => tabContextFixture({ status: 'totally-bogus' as never })).toThrow(
      /does not satisfy the M6 schema/,
    );
  });

  it('multi-repo dashboards are distinct and stable', () => {
    const dashboard = dashboardFixture(3);
    const names = dashboard.projects.map((p) => p.repo_name);
    expect(names).toEqual(['repo-001', 'repo-002', 'repo-003']);
    expect(dashboard.projects[0]?.tabs[0]?.is_focused).toBe(true);
    expect(dashboardFixture(3)).toEqual(dashboard);
  });
});
