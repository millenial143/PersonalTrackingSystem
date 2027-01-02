# Sync conflicts

## Sub-features

Keep a task edit made during sync queued for upload. Keep a genuine competing server edit available for conflict resolution.

## How to get to it (user POV)

In a private test instance connected to a test server, edit a task while a sync is in progress. The sync settings show **Конфликты синхронизации** for held records. An active conflict can also be opened from **Устранить конфликты** in the main window.

## Driving it with the isolated Rust sync tests

From the repository root:

```bash
set -e -o pipefail
proof=$(mktemp -d /tmp/pts-sync-proof.XXXXXX)
cd apps/desktop
cargo test --locked --offline -p pts-storage \
  sync_keeps_local_edits_made_after_capturing_an_unchanged_or_acknowledged_task \
  2>&1 | tee "$proof/local-edits.log"
cargo test --locked --offline -p pts-storage \
  pending_replay_local_edit_and_conflict_resolution_are_durable \
  2>&1 | tee "$proof/remote-conflict.log"
```

Check that each command ran at least one test. The regression exercises the exchange with explicit captured, live, and server versions on a temporary database. The complementary test verifies that a genuine remote edit still creates a conflict and can be resolved.

## Gotchas

These tests exercise storage reconciliation with synthetic snapshots. A claim about the deployed server or sync settings UI needs its own isolated end-to-end run. Do not select a resolution on the user's existing conflicts while verifying.
