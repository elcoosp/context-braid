# Forge capability matrix

Generated from the provider declarations (`crates/braid-git/src/forge_capabilities.rs`); `tests/forge_providers.rs` keeps this file in sync.

| Provider | repo_info | branch_checks | branch_ci | pr_receipts | pr_awareness | pr_actions | run_monitor | run_jobs | run_rerun | issues | issue_fetch | file_upload |
|---|||||||||||||
|`github` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
|`gitlab` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
|`gitea` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — |
|`bitbucket` | ✓ | ✓ | ✓ | ✓ | ✓ | — | ✓ | — | — | ✓ | — | — |
|`azure-devops` | ✓ | ✓ | ✓ | ✓ | ✓ | — | ✓ | ✓ | — | — | — | — |

A provider answers every verb it declares; an undeclared verb degrades to `ForgeError::Unsupported` and the UI renders no action for it (M79 T3).
