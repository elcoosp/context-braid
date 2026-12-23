import { useEffect, useRef, useSyncExternalStore } from "react";
import { RepoSessionsController } from "./repoSessions";
import type { SessionsSnapshot } from "./repoSessions";
import type { Envelope } from "@context-braid/client";

/**
 * React binding for the M104 session-summaries seam
 * (`docs/milestones/M104.md` T1: "detail shows turn timeline, artifact
 * list and context actions"). One {@link RepoSessionsController} for the
 * component's lifetime, the reference-stable snapshot mapped into React
 * through `useSyncExternalStore` (INV-04) — mirroring `useLiveDashboard`
 * (M102). The fetches are triggered by the dashboard's own project
 * changes via `sync`; no timer runs while the cockpit is quiet (M102 A1:
 * no periodic daemon work), and unmounting stops the controller.
 */
export function useRepoSessions(
  /** The live connection's action runner (`LiveDashboard.requestAction`). */
  request: (
    method: string,
    params?: Record<string, unknown>,
  ) => Promise<Envelope>,
): {
  snapshot: SessionsSnapshot;
  sync: (projects: Array<{ repo_name: string }>) => void;
} {
  const controllerRef = useRef<RepoSessionsController | null>(null);
  if (controllerRef.current === null) {
    controllerRef.current = new RepoSessionsController({ request });
  }
  const controller = controllerRef.current;

  useEffect(() => {
    return () => {
      controller.stop();
    };
  }, [controller]);

  const snapshot = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  return { snapshot, sync: (projects) => controller.sync(projects) };
}
