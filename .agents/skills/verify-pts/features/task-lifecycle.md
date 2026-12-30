# Task lifecycle

## Sub-features

Connect a project directory, create and edit a task, complete it, and confirm the result survives a restart.

## How to get to it (user POV)

Open **Подключить пространство**, enter the path of a synthetic project directory in **Папка пространства**, then open the project in the sidebar. Use **Добавить задачу** in the project header.

## Driving it with native accessibility controls

Launch a private window using the skill. Create a synthetic project directory outside the private data directory and use its absolute path in the connect dialog. Open the created task, edit its title, and enter a distinct result in **Итог**. Complete it and open the completed group. Capture the edit and the completed state, then restart with the same private `PTS_DATA_DIR` and the repository's `restart.sh`. Confirm the edited title and result are still present.

## Gotchas

Use the window's current accessible tree and scope interactions to the test window. Check resulting task data through the same private service when possible. Current databases are SQLite. Legacy `.tasks` files are not proof that the current task persisted.
