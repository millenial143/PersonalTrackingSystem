# Project instructions

## Sub-features

Apply a managed instruction block, preserve existing content, and resolve inherited and project-specific templates.

## How to get to it (user POV)

Open a connected project. Use **AGENTS.md** below the project header to view and apply its instructions. Global instructions are available from the application settings.

## Driving it with the portable CLI harness

Run the [portable database procedure](portable-database.md). In the same JSON report verify `agents_append_repeat_preserves_existing_content` and `global_inheritance_override_safe_update`. The harness writes a synthetic prefix before invoking the service to apply the managed block. It repeats the operation, changes the inherited template, and applies a project override. The assertions check that the prefix stays intact and that the managed content appears only once.

## Gotchas

Keep the target project synthetic. This test proves the CLI calls preserve managed-file content. For a change to the instructions editor, exercise the current UI separately.
