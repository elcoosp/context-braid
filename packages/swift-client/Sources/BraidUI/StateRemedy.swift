/// The M125 remedy vocabulary (`docs/milestones/M125.md` T1): the primary
/// action each honest empty/error/denied state carries. The state layer
/// owns the decision (unit-tested per state enum); the view maps it to the
/// real view-model calls. `docsLinkOnly` states have no in-surface fix —
/// their remedy is the states-catalogue link (A1), never a dead end (A2).
public enum StateRemedy: Equatable, Sendable {
    /// Re-run the surface's connection start (the honest retry).
    case reconnect
    /// Copy the `braid repos add` command to the clipboard.
    case copyReposAdd
    /// Clear the surface's search text and filters.
    case clearSearchAndFilters
    /// Re-query the daemon for the surface's describe (permissions,
    /// shortcuts, settings panes).
    case refresh
    /// No in-surface fix exists; the surface links the documentation.
    case docsLinkOnly
}
