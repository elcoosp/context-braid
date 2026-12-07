/**
 * The delivery seam (M58 T2): one fire-and-forget `braid agent report`
 * invocation per state change. The daemon-absent posture follows the M55
 * hook convention (`docs/milestones/M55.md` T4): a failed delivery is a
 * silent skip — the editor must never break because the cockpit is off.
 */

import { spawn } from 'node:child_process';

/** The injectable process starter (tests fake it; production uses node's). */
export type SpawnImpl = (command: string, args: string[]) => ChildProcessLike;

/** The subset of the child process the deliverer observes. */
export interface ChildProcessLike {
  on(event: 'error', listener: (error: Error) => void): unknown;
  on(event: 'close', listener: (code: number | null) => void): unknown;
}

/**
 * A fire-and-forget deliverer: spawns the CLI with the report argv and
 * swallows every failure (daemon absent, binary missing, refusal).
 */
export function createDeliverer(spawnImpl: SpawnImpl = spawn): (command: string, args: string[]) => void {
  return (command: string, args: string[]) => {
    try {
      const child = spawnImpl(command, args);
      child.on('error', () => {
        // Daemon absent or binary missing: a silent skip (M55 T4).
      });
      child.on('close', () => {
        // A refusing daemon answers a coded error on stdout; the cockpit
        // state stays authoritative — nothing to do here.
      });
    } catch {
      // spawn() itself threw (ENOENT and friends): silent skip.
    }
  };
}
