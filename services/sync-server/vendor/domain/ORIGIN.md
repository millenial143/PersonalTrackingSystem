# Domain snapshot

This standalone crate is copied from committed `crates/domain` at repository commit 8088a4217237e1da7723da0bbf73b5c70be2047c.
The current desktop source is in `apps/desktop/crates/domain`. The package version, edition and rust-version are explicit so no parent workspace is needed.

When the shared domain contract changes, copy its committed Cargo.toml and src/lib.rs here, replace inherited package fields with explicit values, then update the server lockfile and validate compatibility. Do not copy unrelated uncommitted changes.

The snapshot is mechanically renamed to `pts-domain` 0.8.0 for Personal Tracking System; task validation accepts both `pts.requires_user` and the legacy `ltt.requires_user` extension. IDs and serialized model versions are unchanged.

Idea category compatibility backport (13 December 2026): copied only the task flag reader,
`pts.idea` boolean/exclusive-category validation and its regression test from the
shared domain change in this working tree. This scoped backport deliberately preserves
the snapshot's existing outcome behavior; it is not a full refresh to the shared crate.
The repository commit containing this note identifies the exact patch.

Title autosave compatibility backport (13 December 2026): task updates preserve
leading and trailing title spaces while validating the raw 300-character limit
and rejecting blank titles. Creation still normalizes titles. Copied only title
assignment/validation and its regression test from the shared crate; card close
performs the final trim. This is a scoped backport, not a full snapshot refresh.

Recurring task compatibility backport (23 December 2026): copied the recurrence
metadata model and validation from the shared crate. The server validates
`pts.recurrence` and `pts.recurrence_occurrence` when accepting synced tasks.
Task creation, scheduling and completion use the desktop storage implementation.

Task move compatibility backport (26 December 2026): copied
`crates/domain/src/task_move.rs` verbatim and exported it as `pts_domain::task_move`.
Desktop storage and sync-server use this same planner for branch membership,
recurrence history, merged orders and portable file link rewrites. The server
uses the planner after validating ordinary pre-move changes. The repository
commit containing this note identifies the copied module.

Instruction modules compatibility backport (26 December 2026): copied
`crates/domain/src/instruction_modules.rs` and `instruction_defaults.md` verbatim.
The server uses the same portable template codec and scope validation as desktop
storage. The repository commit containing this note identifies the copied files.
