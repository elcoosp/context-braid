import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import {
  Action,
  ActionPanel,
  Clipboard,
  Icon,
  List,
  Toast,
  __recorded,
  __recordedActions,
  __recordedEffects,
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

  it('can be made to fail, modelling a rejected clipboard write (M129 round 3)', async () => {
    __resetRaycastMock({ clipboardShouldFail: true });
    await expect(Clipboard.copy('braid repos add /path/to/repo')).rejects.toThrow(
      'clipboard write failed in the mock',
    );
    expect(__recordedEffects().clipboardCopies).toEqual([]);
  });

  it('records the rendered actions so command suites can press them (M129 round 3)', () => {
    __resetRaycastMock();
    // The inert stubs are plain function components: invoking them directly
    // records the action exactly as a React render would (no DOM needed).
    Action({ title: 'Copy stored path', onAction: () => undefined });
    Action.CopyToClipboard({
      title: 'Copy Session Id',
      content: 'sess-1',
      onAction: () => undefined,
    });
    Action({ title: 'no handler' });
    const actions = __recordedActions();
    expect(actions).toHaveLength(2);
    expect(actions[0]?.name).toBe('Action');
    expect(actions[0]?.title).toBe('Copy stored path');
    expect(typeof actions[0]?.onAction).toBe('function');
    expect(actions[1]?.name).toBe('Action.CopyToClipboard');
  });

  it('records launchCommand payloads', async () => {
    await launchCommand({ name: 'context-braid.show-logs' });
    expect(__recorded().launchedCommands).toEqual([{ name: 'context-braid.show-logs' }]);
  });

  it('records the owning row so multi-row suites press the selected action (M159 slice 2)', () => {
    __resetRaycastMock();
    // A titled List.Item renders its ActionPanel with an untitled wrapper:
    // the action's owner is the nearest titled ancestor (the row's name).
    // A real (static) render reconciles the element props, so the nested
    // Action function actually runs — a direct invocation would not.
    renderToStaticMarkup(
      createElement(
        List.Item,
        {
          title: 'demo--fix-7.zip',
          actions: createElement(ActionPanel, undefined, createElement(Action, {
            title: 'Discard',
            onAction: () => undefined,
          })),
        },
      ),
    );
    const actions = __recordedActions();
    expect(actions).toHaveLength(1);
    expect(actions[0]?.owner).toBe('demo--fix-7.zip');
    // The direct-invocation path (no React render) has no owner — honest
    // absence instead of a crash.
    Action({ title: 'standalone', onAction: () => undefined });
    expect(__recordedActions().at(-1)?.owner).toBeUndefined();
  });

  it('exposes an Icon catalogue whose members are stable tokens', () => {
    expect(Object.keys(Icon)).toContain('Globe');
  });
});

afterEach(() => {
  __resetRaycastMock();
});
