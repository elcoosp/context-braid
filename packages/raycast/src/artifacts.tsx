import "./i18n";
import { i18n } from "./i18n";
import { useEffect, useMemo, useState } from "react";
import { Clipboard, List, open, showToast, Toast } from "@raycast/api";
import {
  artifactDiscard,
  artifactExport,
  artifactList,
  artifactOpen,
  artifactPath,
  artifactPreview,
  artifactReveal,
} from "./lib/artifactStore";
import { toCodedFailure, type CodedActionFailure } from "./lib/actionErrors";
import { FailureState } from "./components/FailureState";
import {
  ArtifactFilterDropdown,
  ArtifactListItem,
  type ArtifactRowActions,
} from "./components/ArtifactListPane";
import {
  filterArtifacts,
  previewDetail,
  repoLabelOf,
  type ArtifactFilter,
  type ArtifactRow,
} from "./view-model/artifacts";
import type { Artifact } from "@context-braid/client";

/**
 * The Artifacts command (M139 T3, `docs/milestones/M139.md`: "Raycast
 * 'Artifacts' command with equivalent actions"): the daemon's artifact
 * store over `artifact.list` / `artifact.preview` — the bounded page with
 * the repo/session/kind/state filters, the search, the size and safety
 * badges (T1's catalogue nouns) and the actions that need no repo binding
 * (T2: Copy path, Open in editor, Reveal, Export, Discard — the daemon's
 * opener seam and the Downloads export; `artifact.apply` stays the app's
 * detail-view flow because it needs a repo target + the INV-12
 * confirmations). Keyboard: every action stays on ⌘K/arrow keys (A2).
 */

async function showActionFailure(err: unknown): Promise<void> {
  const failure = toCodedFailure(err);
  await showToast({
    style: Toast.Style.Failure,
    title: `${failure.codeId} · ${failure.title}`,
    message: failure.remedy,
  });
}

export default function Command() {
  const [rows, setRows] = useState<ArtifactRow[] | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [failure, setFailure] = useState<CodedActionFailure | null>(null);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<ArtifactFilter>({
    query: "",
    kind: "all",
    state: "all",
  });
  const [previewText, setPreviewText] = useState<string | null>(null);

  const loadPreviewFor = async (artifact: Artifact) => {
    setPreviewText(null);
    try {
      const preview = await artifactPreview(artifact.id);
      setPreviewText(previewDetail(preview));
    } catch (err) {
      setPreviewText(
        i18n._({
          id: "artifactPreviewUnavailable",
          message:
            "The preview is unavailable — the store answered with an error.",
        }),
      );
      await showActionFailure(err);
    }
  };

  const refresh = async () => {
    try {
      const page = await artifactList();
      const nextRows = page.artifacts.map((artifact: Artifact) => ({
        artifact,
        repoLabel: repoLabelOf(artifact),
      }));
      setRows(nextRows);
      setFailure(null);
      // The detail pane follows the default selection (the newest row);
      // the Preview action re-drives the same bounded read on demand.
      if (nextRows.length > 0) {
        await loadPreviewFor(nextRows[0].artifact);
      }
    } catch (err) {
      setFailure(toCodedFailure(err));
      await showActionFailure(err);
    } finally {
      setLoaded(true);
    }
  };

  useEffect(() => {
    void refresh();
    // The catalogue loads once per launch; Retry and the row actions call
    // `refresh` explicitly (the M102 one-shot reads rule, INV-01).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const visible = useMemo(
    () => filterArtifacts(rows ?? [], { ...filter, query }),
    [rows, filter, query],
  );

  const copyPath = async (artifact: Artifact) => {
    try {
      const answer = await artifactPath(artifact.id);
      if (answer.path) {
        await Clipboard.copy(answer.path);
        await showToast({
          style: Toast.Style.Success,
          title: i18n._({ id: "artifactPathCopied", message: "Path copied" }),
          message: answer.path,
        });
      } else {
        await showToast({
          style: Toast.Style.Failure,
          title: i18n._({
            id: "artifactPathMissing",
            message: "No stored file for this id",
          }),
        });
      }
    } catch (err) {
      await showActionFailure(err);
    }
  };

  const openInEditor = async (artifact: Artifact) => {
    try {
      const answer = await artifactOpen(artifact.id);
      await open(answer.path);
    } catch (err) {
      await showActionFailure(err);
    }
  };

  const reveal = async (artifact: Artifact) => {
    try {
      const answer = await artifactReveal(artifact.id);
      await open(answer.path);
    } catch (err) {
      await showActionFailure(err);
    }
  };

  const exportArtifact = async (artifact: Artifact) => {
    try {
      const answer = await artifactExport(artifact.id);
      await showToast({
        style: Toast.Style.Success,
        title: i18n._({ id: "artifactExported", message: "Exported" }),
        message: answer.path,
      });
    } catch (err) {
      await showActionFailure(err);
    }
  };

  const discard = async (artifact: Artifact) => {
    try {
      const result = await artifactDiscard(artifact.id);
      await showToast({
        style: result.discarded ? Toast.Style.Success : Toast.Style.Failure,
        title: result.discarded
          ? i18n._({ id: "artifactDiscarded", message: "Discarded" })
          : i18n._({
              id: "artifactDiscardGone",
              message: "Already discarded",
            }),
      });
      await refresh();
    } catch (err) {
      await showActionFailure(err);
    }
  };

  const rowActions: ArtifactRowActions = {
    onPreview: (artifact) => void loadPreviewFor(artifact),
    onCopyPath: (artifact) => void copyPath(artifact),
    onOpen: (artifact) => void openInEditor(artifact),
    onReveal: (artifact) => void reveal(artifact),
    onExport: (artifact) => void exportArtifact(artifact),
    onDiscard: (artifact) => void discard(artifact),
  };

  return (
    <List
      isLoading={!loaded}
      searchBarPlaceholder={i18n._({
        id: "artifactSearchPlaceholder",
        message: "Search artifacts by name, repo or session",
      })}
      onSearchTextChange={(next) => {
        setQuery(next);
      }}
      searchBarAccessory={
        <ArtifactFilterDropdown filter={filter} onChange={setFilter} />
      }
    >
      {failure ? (
        <FailureState
          failure={failure}
          handlers={{
            onRetry: () => void refresh(),
            onOpenCockpit: () => undefined,
          }}
        />
      ) : visible.length === 0 ? (
        <List.EmptyView
          title={i18n._({
            id: "artifactEmptyTitle",
            message: "No artifacts match",
          })}
          description={i18n._({
            id: "artifactEmptyBody",
            message:
              "The store page is empty for this filter — captures land here from the extension, the Drop Inbox and the daemon fetch.",
          })}
        />
      ) : (
        visible.map(({ artifact, repoLabel }) => (
          <ArtifactListItem
            key={artifact.id}
            artifact={artifact}
            repoLabel={repoLabel}
            previewText={previewText}
            actions={rowActions}
          />
        ))
      )}
    </List>
  );
}
