---
name: verify-pts
description: Verify Personal Tracking System on Linux through its Tauri desktop window, packaged CLI, or isolated sync tests. Use after changes to task workflows, the SQLite database, project instructions, or sync conflict handling.
---

# Verify PTS

Run commands from the repository root. Read the relevant [feature map](features/README.md) before choosing a harness. Find automated suites in [tests](../../../tests/README.md), user guides in [docs](../../../docs/guide/overview.md), product requirements in the [specification](../../../specs/SPECIFICATION.md), and recorded checks in the [implementation status](../../../specs/IMPLEMENTATION_STATUS.md). PTS uses a native Tauri window and a local Rust service over a Unix socket. A desktop check needs a graphical session with access to the actual test window. The portable CLI check uses the real local service without a window.

## Launch

For a fresh CLI from the checkout, build with `(cd apps/desktop && cargo build --locked --offline -p pts-service --bin pts)` from the repository root. Use `target/debug/pts` in the portable checks. To verify a packaged build, use `artifacts/current.AppImage` and record its resolved path. The CLI harness starts and stops its own service.

For a native window, build the checkout with the repository script and launch with a private data directory:

```bash
repo="$PWD"
evidence=$(mktemp -d /tmp/pts-gui-proof.XXXXXX)
data=$(mktemp -d /tmp/pts-gui-data.XXXXXX)
"$repo/build.sh"
PTS_DATA_DIR="$data" "$repo/run.sh" | tee "$evidence/launch.txt"
```

The build script updates the repository's current AppImage reference. The launch uses the separate `data` directory. Stop if launch fails or reports another directory.

## Doctor

For the CLI, run `"$PWD/target/debug/pts" --pts-cli --version` before the harness. For an AppImage, substitute its absolute path. Use `APPIMAGE_EXTRACT_AND_RUN=1` for the CLI harness if mounting the AppImage is unavailable. The harness independently waits for an authenticated service status reply and checks that its data path is the fixture directory.

For the window, run:

```bash
PTS_DATA_DIR="$data" "$repo/status.sh" | tee "$evidence/status.json"
```

Check the returned `data_dir`, `service_pid`, and available AppImage against the launch. Verify the target window is the test instance before sending input. If the runtime cannot reach that window, report native UI coverage as unavailable. The historical `tests/python/scripts/verify_stage2.py` task flow expects legacy `.tasks` files and older labels.

## Drive and collect evidence

Follow the mapped user entry point. Use current accessible names for the window. Verify the resulting task, file, or service reply as well as the visible change. Use synthetic tasks and projects. Avoid connecting to production sync or using the user's data directory.

Keep screenshots, status replies, or transcripts in a unique proof directory outside the data directory. Record the checkout or AppImage used, entry point exercised, and observable result. A test or CLI run verifies its own surface. Report native visual acceptance separately.

## Cleanup

The portable CLI harness stops its owned child service and removes its temporary fixtures. Keep the report outside those fixtures and check it still exists after the harness returns.

For the native window run the repository stop script against the same directory:

```bash
PTS_DATA_DIR="$data" "$repo/stop.sh"
```

Confirm it stopped before removing only the per-run data and synthetic project directories that you created. If shutdown fails, retain the isolated directory and report its path. Keep the evidence directory in either case.
