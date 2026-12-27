import { i18n } from "../i18n";

/**
 * The Review Queue command's message catalogue (M159 slice 2), extracted
 * to keep the command within the M101 A1 line budget — the same
 * module-level labels convention the M139 pane's option tables use. Every
 * entry stays a literal `i18n._` call so lingui's extractor sees it
 * (INV-07); templates carry the {placeholders} the local fold consumes.
 */
export const reviewQueueLabels = {
  searchPlaceholder: i18n._({
    id: "reviewQueueSearchPlaceholder",
    message: "Filter the queue by artifact, repo or branch",
  }),
  sectionTitle: i18n._({
    id: "reviewQueueSectionTitle",
    message: "Waiting for review",
  }),
  emptyTitle: i18n._({
    id: "reviewQueueEmptyTitle",
    message: "The queue is clear",
  }),
  emptyBody: i18n._({
    id: "reviewQueueEmptyBody",
    message:
      "Finished agent artifacts land here — apply, test or discard them from the keyboard",
  }),
  queueRefusedTitle: i18n._({
    id: "reviewQueueQueueRefusedTitle",
    message: "The queue refused",
  }),
  batchRefusedTemplate: i18n._({
    id: "reviewQueueBatchRefusedToast",
    message: "Refused {refused} of {total}",
  }),
  appliedToast: i18n._({
    id: "reviewQueueAppliedToast",
    message: "Applied",
  }),
  discardedToast: i18n._({
    id: "reviewQueueDiscardedToast",
    message: "Discarded",
  }),
  testsRecordedToast: i18n._({
    id: "reviewQueueTestsRecordedToast",
    message: "Test run recorded",
  }),
  batchDoneTemplate: i18n._({
    id: "reviewQueueBatchDoneToast",
    message: "Discarded {count}",
  }),
  confirmApplyTitle: i18n._({
    id: "reviewQueueConfirmApplyTitle",
    message: "Apply this artifact?",
  }),
  confirmApplyAction: i18n._({
    id: "reviewQueueConfirmApplyAction",
    message: "Apply",
  }),
  confirmDiscardTitle: i18n._({
    id: "reviewQueueConfirmDiscardTitle",
    message: "Discard this artifact?",
  }),
  confirmDiscardAction: i18n._({
    id: "reviewQueueConfirmDiscardAction",
    message: "Discard",
  }),
  confirmDiscardBody: i18n._({
    id: "reviewQueueConfirmDiscardBody",
    message:
      "The capture leaves the queue; its stored file stays for the retention window.",
  }),
  confirmBatchTitleTemplate: i18n._({
    id: "reviewQueueConfirmBatchTitle",
    message: "Discard {count} failing artifacts?",
  }),
  confirmBatchBody: i18n._({
    id: "reviewQueueConfirmBatchBody",
    message: "One decide call folds them; refusals name themselves.",
  }),
  noDiffToast: i18n._({
    id: "reviewQueueNoDiffToast",
    message: "No diff recorded for this artifact yet",
  }),
  noFailingToast: i18n._({
    id: "reviewQueueNoFailingToast",
    message: "No failing rows to discard",
  }),
};
