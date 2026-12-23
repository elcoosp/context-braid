import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import {
  Icon,
  Toast,
  __recorded,
  __resetRaycastMock,
  environment,
  getPreferenceValues,
  launchCommand,
  open,
  showHUD,
  showToast,
} from './raycast-api';

describe('raycast-api mock (M24 T2)', () => {
  beforeEach(() => {
    __resetRaycastMock({
      preferences: { favoriteEditor: 'zed' },
      environment: { variables: { LC_ALL: 'en' } },
    });
  });

  it('records toasts, HUDs and opens in call order', async () => {
    await showToast({ style: Toast.Style.Failure, title: 'Cycle failed', message: 'boom' });
    await showHUD('Jumped to next agent alert');
    await open('/logs/ContextBraid');

    const recorded = __recorded();
    expect(recorded.toasts).toEqual([
      { style: 'failure', title: 'Cycle failed', message: 'boom' },
    ]);
    expect(recorded.huds).toEqual(['Jumped to next agent alert']);
    expect(recorded.opened).toEqual(['/logs/ContextBraid']);
  });

  it('resets state and injects preferences/environment per test', () => {
    expect(getPreferenceValues()).toEqual({ favoriteEditor: 'zed' });
    expect(environment.variables).toEqual({ LC_ALL: 'en' });
    __resetRaycastMock({ preferences: { favoriteEditor: 'vscode' } });
    expect(getPreferenceValues()).toEqual({ favoriteEditor: 'vscode' });
    expect(__recorded().toasts).toEqual([]);
  });

  it('exposes the real Environment surface with a mutable appearance (M104 T2)', () => {
    expect(environment.appearance).toBe('light');
    __resetRaycastMock({ environment: { appearance: 'dark' } });
    expect(environment.appearance).toBe('dark');
    expect(environment.raycastVersion).toBe('1.100.0');
    __resetRaycastMock();
    expect(environment.appearance).toBe('light');
    expect(environment.variables).toEqual({});
  });

  it('can be made to fail, modelling a denied opener', async () => {
    __resetRaycastMock({ openShouldFail: true });
    await expect(open('/logs/ContextBraid')).rejects.toThrow('open failed in the mock');
    expect(__recorded().opened).toEqual([]);
  });

  it('records launchCommand payloads', async () => {
    await launchCommand({ name: 'context-braid.show-logs' });
    expect(__recorded().launchedCommands).toEqual([{ name: 'context-braid.show-logs' }]);
  });

  it('exposes an Icon catalogue whose members are stable tokens', () => {
    expect(Object.keys(Icon)).toContain('Globe');
  });
});

afterEach(() => {
  __resetRaycastMock();
});
