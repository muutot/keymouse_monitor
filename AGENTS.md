# Workspace instructions

- Do not use Computer Use, browser automation, UI driving, or substitute desktop-control tools for this project. Diagnose and verify through source code, logs, unit tests and command-line tools only.
- Do not close, kill, restart or operate the user's running app unless the user explicitly requests it. Isolated, self-terminating command-line test instances with separate databases are permitted; never inject input into the user's desktop.
- Preserve existing databases, WAL/SHM files and unrelated staged/unstaged changes. Do not change data-directory ACLs or auto-elevate to work around a low-integrity launch.
- Keep tray mode event-driven: no WebViews, UI subscriptions, polling timers or animation work when no window is visible. Keyboard totals remain release-based; optional visual feedback is press-based.
- If workspace outputs inherit a Windows Low mandatory label, deploy a copy to an ordinary output folder for command-line verification. Do not rewrite mandatory labels/ACLs on the workspace or data directories. Ordinary-terminal launching alone does not fix a Low-labelled executable.
