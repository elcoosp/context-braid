/**
 * The `context-braid-vscode` companion extension (M58 T2,
 * `docs/milestones/M58.md`, `docs/adr/0011-editor-companion-asp-acp.md`):
 * publishes editor focus, workspace folders, the git branch and agent
 * state to the local daemon over ASP.
 *
 * The vscode-dependent surface stays thin: the pure logic lives in
 * `report.ts` / `delivery.ts` (unit-tested with vitest), and the actual
 * ACP translation is the shipped Rust bridge (`braid agent acp-bridge`,
 * single source of truth — no TS mirror to drift).
 */

import { spawn } from 'node:child_process';
import * as vscode from 'vscode';
import { COMPANION_AGENT, reportArgs, sessionIdFor, type AspState } from './report.js';
import { createDeliverer } from './delivery.js';

/** The git extension API surface this companion reads (optional at runtime). */
interface GitRepository {
  rootUri: vscode.Uri;
  state: {
    HEAD?: { name?: string | undefined } | undefined;
    onDidChange: vscode.Event<unknown>;
  };
}
interface GitApi {
  getRepositories(): GitRepository[];
  onDidChangeState?: vscode.Event<unknown> | undefined;
}

/** One registered listener with its disposable, for orderly teardown. */
interface Subscription {
  disposable: vscode.Disposable;
}

/** The per-workspace session identity the cockpit binds reports to. */
function workspaceKey(folder: vscode.WorkspaceFolder): string {
  return sessionIdFor(COMPANION_AGENT, folder.uri.fsPath);
}

/** Reads the checked-out branch through the git extension, honestly absent when it cannot answer. */
function readBranch(git: GitApi | undefined, folder: vscode.WorkspaceFolder): string | undefined {
  try {
    const repo = git
      ?.getRepositories()
      .find((candidate) => candidate.rootUri.fsPath === folder.uri.fsPath);
    return repo?.state.HEAD?.name ?? undefined;
  } catch {
    return undefined;
  }
}

/** Delivers one companion report (fire-and-forget, M55 T4 posture). */
function report(
  deliver: (command: string, args: string[]) => void,
  cliPath: string,
  folder: vscode.WorkspaceFolder,
  state: AspState,
  focused: boolean,
  branch?: string,
  title?: string,
): void {
  deliver(cliPath, reportArgs({ workspaceRoot: folder.uri.fsPath, branch, focused, state, title }));
}

/** Activates the companion: workspace/focus/git listeners plus the optional ACP bridge. */
export function activate(context: vscode.ExtensionContext): void {
  const deliver = createDeliverer();
  const subscriptions: Subscription[] = [];

  const cliPath = () =>
    vscode.workspace.getConfiguration('contextBraid').get<string>('cliPath') ?? 'braid';
  const git = vscode.extensions.getExtension<{ getRepositories(): GitRepository[] }>(
    'vscode.git',
  )?.exports as GitApi | undefined;

  const folders = () => vscode.workspace.workspaceFolders ?? [];

  const reportAll = (state: AspState, focused: boolean): void => {
    for (const folder of folders()) {
      report(
        deliver,
        cliPath(),
        folder,
        state,
        focused,
        readBranch(git, folder),
        `${vscode.env.appName} — ${folder.name}`,
      );
    }
  };

  // Presence: the workspace folders map to repos (M58 A1) — one calm idle
  // report per folder, focused per the editor window state.
  const windowState = vscode.window.state;
  reportAll('idle', windowState.focused);

  // Focus changes ride the same session (M58 T2 `focused` field).
  const focusSubscription = vscode.window.onDidChangeWindowState((state) => {
    reportAll('idle', state.focused);
  });
  subscriptions.push({ disposable: focusSubscription });

  // Folder changes re-anchor the sessions (workspace folders, M58 T2).
  const foldersSubscription = vscode.workspace.onDidChangeWorkspaceFolders(() => {
    reportAll('idle', vscode.window.state.focused);
  });
  subscriptions.push({ disposable: foldersSubscription });

  // Branch changes re-report per folder (M58 T2 `branch`).
  try {
    const repos = git?.getRepositories() ?? [];
    for (const repo of repos) {
      const subscription = repo.state.onDidChange(() => {
        const folder = folders().find(
          (candidate) => candidate.uri.fsPath === repo.rootUri.fsPath,
        );
        if (folder) {
          report(
            deliver,
            cliPath(),
            folder,
            'idle',
            vscode.window.state.focused,
            readBranch(git, folder),
            `${vscode.env.appName} — ${folder.name}`,
          );
        }
      });
      subscriptions.push({ disposable: subscription });
    }
  } catch {
    // The git extension is optional; the reports keep flowing without a branch.
  }

  // Optional ACP bridge (M58 T1): drive the configured editor-embedded
  // agent so its session updates reach the cockpit. One bridge per
  // activation; the bridge itself never auto-approves (INV-12).
  const acpCommand = vscode.workspace
    .getConfiguration('contextBraid')
    .get<string>('acpCommand');
  if (acpCommand && acpCommand.trim().length > 0 && folders().length > 0) {
    const folder = folders()[0];
    const argv = acpCommand.trim().split(/\s+/);
    const child = spawn(cliPath(), [
      'agent',
      'acp-bridge',
      '--repo',
      folder.uri.fsPath,
      '--',
      ...argv,
    ]);
    child.on('error', () => {
      // The CLI is absent: the cockpit simply shows nothing (M55 T4).
    });
    // One turn per invocation by design; killing it on teardown is the
    // extension's only cleanup duty.
    context.subscriptions.push({
      dispose: () => {
        child.kill();
      },
    });
  }

  context.subscriptions.push(...subscriptions.map((entry) => entry.disposable));
}

/** Deactivates: nothing to flush — every delivery was fire-and-forget. */
export function deactivate(): void {
  // The sessions expire by TTL (60 s) once the reports stop; the cockpit
  // closes their tabs exactly like any other ASP reporter.
}
