/**
 * React binding for the M8 dashboard subscription (M8 T3): `useDashboard`
 * keeps a {@link DashboardFeed} alive for the component's lifetime and maps
 * the reference-stable feed state into React via `useSyncExternalStore`
 * (INV-04: unchanged state produces no re-render).
 *
 * One hook instance owns one feed over one client; pass a stable client
 * (module-level singleton or memoized) so the subscription survives renders.
 */
import { useEffect, useRef, useSyncExternalStore } from "react";
import type { BraidClient } from "./socket";
import { DashboardFeed } from "./subscription";
import type { DashboardSnapshotState } from "./subscription";

export function useDashboard(
  client: BraidClient,
  includeSnapshot = true,
): DashboardSnapshotState {
  const feedRef = useRef<DashboardFeed | null>(null);
  if (feedRef.current === null) {
    feedRef.current = new DashboardFeed(client);
  }
  const feed = feedRef.current;

  useEffect(() => {
    let stopping = false;
    void feed
      .start(includeSnapshot)
      .catch(() => undefined); // surfaced via snapshot recovering state
    return () => {
      if (stopping) return;
      stopping = true;
      void feed.stop().catch(() => undefined);
    };
  }, [feed, includeSnapshot]);

  return useSyncExternalStore(
    (onStoreChange) => feed.subscribe(onStoreChange),
    () => feed.getSnapshot(),
    () => feed.getSnapshot(),
  );
}
