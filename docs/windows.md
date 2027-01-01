# Loka on Windows

Loka runs on Windows 11 from source. There is no desktop app, installer or updater for Windows yet.

> **There is no sandbox on Windows.** Agents work with the full access of your Windows user: they can read, change and delete everything you can, and use your `git` and `gh` logins. Loka refuses to start a task until you switch the sandbox off yourself (`WORLD_TASK_SANDBOX=off` below). Use it only with repositories you trust, or in a separate Windows account.

## What works

- Chat with live text.
- Tasks in their own git worktree, up to the pull request, also several at once.
- Verify commands. They always run in Git Bash.
- A message to a working agent, stopping one step and stopping a task. The programs a task started end with it.
- Restarting Loka during a task. The task goes on in the same Claude session.

This was tried with Claude Code. Codex, Cursor, omp and OpenCode were only tested with stand-in programs.

## What does not work yet

| Area | On Windows |
|---|---|
| Sandbox | None, see above |
| Command rules | Not enforced. A Claude or OpenCode task that has rules is refused |
| Key placeholders in shell commands | Off. Commands see the real value of every key the agent may use |
| GitHub gate | Off. `git` and `gh` use your own login |
| Terminal, commands in chat, script and conditional schedules, agent browser, `loka-agent stop`, T3 Code servers | Off |
| Tool servers started with `npx` | Expected to fail, because Windows has only `npx.cmd` |
| Saving keys in Loka, and connections such as Google or Linear | Only after you set `WORLD_SECRETS_KEY` for the API, see [Configuration](configuration.md#saved-keys) |
| CLIs installed with npm | Not found. Loka needs the native program, for example `claude.exe` |

## What you need

- Rust with the Visual Studio C++ build tools, and Node 24
- PostgreSQL 17 or 18, running on this PC
- Git for Windows
- GitHub CLI, signed in with `gh auth login`
- Claude Code as the native install, signed in
- About 20 GB of free disk and 5 GB of free memory

## Start Loka

Loka needs three PowerShell windows that stay open, and a fourth one for single commands. Open each of them in the folder of this repository and run the commands one by one.

### Once: build and prepare

Fourth window:

```powershell
cargo build -p loka-api --locked
```

```powershell
cargo build -p loka-agent --locked
```

```powershell
npm.cmd ci --prefix frontend
```

Create an empty database. The command asks for the password of the PostgreSQL user `postgres`:

```powershell
& (Get-ChildItem "$env:ProgramFiles\PostgreSQL\*\bin\createdb.exe" | Select-Object -Last 1).FullName -h 127.0.0.1 -U postgres loka
```

### First window: the API

Type the same password when it asks. It stays in this window only.

```powershell
$env:PGPASSWORD = [Net.NetworkCredential]::new('', (Read-Host 'PostgreSQL password' -AsSecureString)).Password
```

```powershell
$env:DATABASE_URL = 'postgres://postgres@127.0.0.1:5432/loka'
```

```powershell
$env:AUTH_DISABLED = 'true'; $env:API_BIND_HOST = '127.0.0.1'; $env:PORT = '8080'; $env:FRONTEND_PORT = '3001'
```

```powershell
$env:LOKA_APP_SESSION_FILE = "$HOME\loka-dev\app-session.key"
```

```powershell
.\target\debug\loka-api.exe
```

The first start creates the tables and the session file. Keep everything in `loka-dev` private: it opens your Loka.

### Once: register this PC

Fourth window, while the API runs:

```powershell
$session = @{ 'x-loka-app-session' = (Get-Content "$HOME\loka-dev\app-session.key" -Raw).Trim() }
```

```powershell
Invoke-RestMethod -Method Post -Uri http://127.0.0.1:8080/api/world/runners -Headers $session -ContentType 'application/json' -Body '{"name":"windows-dev","platform":"windows"}' | ConvertTo-Json -Depth 5 | Set-Content "$HOME\loka-dev\runner.json"
```

### Second window: the runner

```powershell
$runner = Get-Content "$HOME\loka-dev\runner.json" -Raw | ConvertFrom-Json
```

```powershell
$env:WORLD_RUNNER_URL = 'http://127.0.0.1:8080'; $env:WORLD_RUNNER_ID = $runner.runner.id; $env:WORLD_RUNNER_TOKEN = $runner.token
```

```powershell
$env:WORLD_RUNNER_ROOT = "$HOME\loka-run"
```

```powershell
$env:CLAUDE_CODE_GIT_BASH_PATH = (Resolve-Path "$(git --exec-path)\..\..\..\bin\bash.exe").Path; $env:CLAUDE_CODE_USE_POWERSHELL_TOOL = '0'
```

This line switches the sandbox off. Read the warning at the top of this page first.

```powershell
$env:WORLD_TASK_SANDBOX = 'off'
```

```powershell
.\target\debug\loka-agent.exe runner
```

### Third window: the web page

```powershell
Set-Location frontend
```

```powershell
$env:API_URL = 'http://127.0.0.1:8080'
```

```powershell
node node_modules\next\dist\bin\next dev -H 127.0.0.1 -p 3001
```

### Open Loka

Fourth window. This opens your browser with a link that works once and for two minutes:

```powershell
$env:LOKA_APP_SESSION_FILE = "$HOME\loka-dev\app-session.key"
```

```powershell
Start-Process (.\target\debug\loka-api.exe login-link http://127.0.0.1:3001)
```

Create tasks in the chat with your agent, and name the repository and the verify command there.

## Stop Loka

1. Press Ctrl+C in the second window, the runner. Wait until it ends, which can take 40 seconds. A running task is saved and goes on after the next start.
2. Press Ctrl+C in the first window, the API.
3. Press Ctrl+C in the third window, the web page.

This should then show nothing:

```powershell
Get-Process loka-api, loka-agent -ErrorAction SilentlyContinue
```

PostgreSQL keeps running as a Windows service. To start Loka again, repeat everything except the two "Once" parts.

If you ever use a new database, also choose a new `WORLD_RUNNER_ROOT` and register again. Loka deletes the temp folders of tasks that its database does not know.
