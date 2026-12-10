import { useEffect, useRef, useSyncExternalStore } from "react";
import { LiveDashboard } from "./live";
import type { LiveDashboardSnapshot, LiveOptions } from "./live";

/**
 * React binding for the M102 live dashboard (M102 T1): one hook instance
 * owns one {@link LiveDashboard} for the component's lifetime and maps the
 * reference-stable snapshot into React via `useSyncExternalStore` (INV-04:
 * unchanged state produces no re-render — no polling loop).
 */
export function useLiveDashboard(
  options: LiveOptions = {},
): { snapshot: LiveDashboardSnapshot; controller: LiveDashboard } {
  const controllerRef = useRef<LiveDashboard | null>(null);
  if (controllerRef.current === null) {
    controllerRef.current = new LiveDashboard(options);
  }
  const controller = controllerRef.current;

  useEffect(() => {
    void controller.start();
    return () => {
      void controller.stop();
    };
  }, [controller]);

  const snapshot = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  return { snapshot, controller };
}
