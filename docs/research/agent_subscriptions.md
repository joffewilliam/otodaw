# How desktop apps use AI coding subscriptions

Research date: November 6, 2026. Status: draft for review. Nothing is committed.

## Short answer

- Both reference apps start the agent's own command-line program as a hidden child process. They do not call the model APIs themselves, and they do not store your subscription tokens. The user signs in once with the vendor's own login (`claude auth login`, `codex login`). The app then reuses that login.
- Claude Code is driven through the Claude Agent SDK. The SDK starts `claude` with the `stream-json` input and output format. Codex is driven through `codex app-server` (JSON-RPC over stdin and stdout).
- Both apps register their own MCP servers per session. T3 Code does what our app needs: it adds an HTTP MCP server with an `Authorization` header to each agent session.
- Both projects are MIT licensed. We can read and reuse their code. Their code is TypeScript, so for a Rust backend we reuse the design, not the files.
- The terms of service are the real risk, and they differ by vendor:
  - Anthropic: the rules are strict and partly unclear. Running the user's own unmodified `claude` is the closest thing to allowed. Ship it as an optional "use your installed Claude" path, and ask Anthropic in writing before launch.
  - OpenAI: running the user's own `codex` is the intended embedding path. The separate "Sign in with ChatGPT" program is not open to paid apps yet.
  - Google: Gemini CLI no longer serves consumer subscriptions (since June 18, 2026). Google ships an official Antigravity agent over ACP (Agent Client Protocol). Use that, later.

## Repos studied

| Project | URL | Checked commit | Licence |
| --- | --- | --- | --- |
| T3 Code | https://github.com/pingdotgg/t3code | `dd059b40` (November 6, 2026) | MIT, "Copyright (c) 2026 T3 Tools Inc." (`LICENSE`) |
| Orca | https://github.com/stablyai/orca | `8c819869` (November 5, 2026) | MIT, "Copyright (c) 2026 Lovecast Inc." (`LICENSE`) |

I cloned both repos and read the source. File paths below are relative to each repo root.

### Which "Orca"

A web search for "Orca" with Claude Code and Codex returned seven GitHub repos named `orca`: `stablyai/orca`, `franchixco/orca`, `D1DX/orca`, `zaridan/orca`, `m11y/orca`, `geelen/orca`, and `adaex/orca`. I opened only `stablyai/orca`. The search summary said the others look like forks or mirrors. I picked `stablyai/orca` because it matches "a desktop app that runs subscription-based coding agents in a chat UI":

- Its README says "Chat or terminal" and runs Claude Code and Codex in parallel.
- It has a structured Chat UI that talks to the agent directly (`docs/site/content/docs/agents/native-chat.mdx`).
- It is the largest of the seven (about 15.5k stars in the search result).

If you meant a different Orca, tell me.

T3 Code is `pingdotgg/t3code`. Its README calls it an "agent harness control surface" with an Electron desktop app, a web app, and mobile apps.

I did not study a third project. These two cover both approaches, and both are current.

## Comparison

| Question | T3 Code | Orca |
| --- | --- | --- |
| Claude Code: how it runs | Claude Agent SDK (`@anthropic-ai/claude-agent-sdk` ^0.3.316). The SDK starts the `claude` binary. Code: `apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts` | Claude Agent SDK 0.3.284 with a custom spawn hook. Code: `src/main/claude/claude-agent-sdk-process-spawn.ts`, `src/main/claude/structured/` |
| Codex: how it runs | `codex app-server` over stdio, JSON-RPC. Code: `packages/effect-codex-app-server/`, `apps/server/src/provider/codexLaunchArgs.ts` | `codex app-server` over stdio. Code: `src/main/codex/app-server/` |
| Other agents | Cursor, Grok, OpenCode, Pi, Antigravity, Kiro, fx, and any ACP Registry agent | Grok, OpenCode, OMP, Antigravity over ACP (`src/main/acp/`). Gemini and many others run only in a terminal tab |
| Binary source | Uses the user's installed `claude`. Can install and update Codex and Antigravity itself (`CodexInstallation.ts`, `AntigravityInstallation.ts`) | Uses the user's installed CLIs. Downloads Antigravity's ACP server with pinned SHA-256 hashes (`src/main/antigravity/antigravity-acp-runtime.ts`) |
| Login: Claude | Relies on Claude Code's own login. Error text: "Run `claude auth login`". Checks login by reading account info from the SDK initialize result (`ClaudeProvider.ts`) | Relies on Claude Code's login. Also runs `claude auth login --claudeai` itself for its multi-account feature (`src/main/claude-accounts/claude-login-session.ts`) |
| Login: Codex | Two ways. (a) The user's existing `codex login`. (b) Its own "Connect with ChatGPT" OAuth flow, using OpenAI's open-source token-sharing program (`CodexChatGptAuth.ts`, `CodexManagedRuntime.ts`) | Relies on the Codex login in `~/.codex`. Docs: "Log in from any terminal" (`docs/site/content/docs/agents/codex.mdx`) |
| Login: Google | Antigravity agent has its own browser sign-in, or a Gemini API key, or Vertex (`docs/user/providers-antigravity.md`) | Antigravity ACP server sign-in (`antigravity-chat-sign-in.ts`) |
| Reads stored credentials | Not for Claude. For Codex "managed" mode it stores its own OAuth tokens in its secret store | Yes, for multi-account and usage tracking. It copies and swaps credential files, and calls `chatgpt.com/backend-api/wham/usage` with the Codex login (`src/main/rate-limits/codex-backend-usage-client.ts`) |
| What the user installs first | At least one agent CLI, then logs in (README "Installation") | Same. Docs: install Claude Code, log in once, "Orca picks up `~/.claude`" |
| Event stream to chat | Provider-neutral "turn items" saved in SQLite, shown in web, desktop, and mobile | Provider-neutral "journal" and timeline (`src/main/native-chat/agent-session-journal/`, `agent-session-timeline/`) |
| Approvals | Claude: SDK `canUseTool` callback. Codex: server requests `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/permissions/requestApproval` | Claude: `can_use_tool` control request (`claude-structured-inbound-control.ts`). ACP agents: Orca answers permission requests |
| Interrupt | Claude: `query.interrupt()`. Codex: `turn/interrupt` | Same two mechanisms |
| Resume | Claude: app picks a session UUID, then `resume` on later opens. Codex: `thread/resume` | Claude: `--resume` or `--session-id`. Checks that a transcript exists first (`claude-structured-launch-resolution.ts`). Codex: thread resume |
| Extra tools (MCP) | Registers an HTTP MCP server `t3-code` per session with an `Authorization` header | No MCP registration found for agents. It gives agents an `orca` command-line tool plus skills (`docs/site/content/docs/cli/`) |
| Windows | Yes. Desktop app via `winget install T3Tools.T3Code` or `scoop`. Handles `.cmd` launcher shims and `windowsHide` (`Drivers/ClaudeExecutable.ts`) | Yes. README lists macOS, Windows, and Linux. Also handles WSL |
| Licence | MIT | MIT |

## Details by topic

### 1. How each agent runs

**Claude Code in T3 Code.** The adapter builds SDK query options in `ClaudeAdapterV2.ts` (around lines 1795 to 1910). The important ones:

- `pathToClaudeCodeExecutable`: the user's `claude` binary. On Windows the code resolves `.cmd` shims to `node_modules\@anthropic-ai\claude-code\bin\claude.exe`, because the SDK cannot start launcher scripts (`apps/server/src/provider/Drivers/ClaudeExecutable.ts`).
- `includePartialMessages: true`: token-by-token text.
- `permissionMode`, `allowedTools`, `disallowedTools`, `canUseTool`: approvals.
- `resume` or `sessionId`: the app chooses the session ID.
- `systemPrompt: { type: "preset", preset: "claude_code", append: ... }`: the app adds its own instructions.
- `mcpServers`: see topic 4.
- `settingSources`: `["user", "project", "local"]`, or only project and local when a custom config directory is used.

The child process is started with `windowsHide: true` and piped stdio.

**Claude Code in Orca.** Same SDK. The owned flags list in `src/main/claude/structured/launch/claude-structured-launch-args.ts` shows what the SDK or Orca controls: `print`, `input-format`, `output-format`, `resume`, `session-id`, `permission-prompt-tool`, `include-partial-messages`, `setting-sources`, and the system prompt flags.

**What the SDK does underneath.** The SDK runs the CLI as a subprocess in print mode with streaming JSON. Anthropic documents this for non-JavaScript callers: "run the CLI as a subprocess" with `-p` ([headless docs](https://code.claude.com/docs/en/headless)). Relevant flags from the [CLI reference](https://code.claude.com/docs/en/cli-reference): `--output-format stream-json`, `--input-format stream-json`, `--verbose`, `--include-partial-messages`, `--mcp-config`, `--strict-mcp-config`, `--permission-prompt-tool`, `--resume`, `--session-id`. Orca's `claude-stream-json-connection.ts` is a worked example of the raw line protocol, including `control_request` messages with subtype `can_use_tool`.

There is no Rust or Tauri SDK. For our Rust backend we speak the same line protocol directly. I did not verify the exact flag list the SDK passes. Record a real session (T3 ships a recorder: `apps/server/scripts/record-claude-agent-sdk-replay-fixture.ts`) and copy that.

**Codex in both apps.** Both start `codex app-server` and speak JSON-RPC 2.0 over newline-delimited JSON ([app-server docs](https://learn.chatgpt.com/docs/app-server)). Methods used:

- Handshake: `initialize`, then the `initialized` notification.
- `account/read`: returns the account, or `requiresOpenaiAuth` when signed out (`CodexProvider.ts`, line 542).
- `thread/start`, `thread/resume`, `turn/start`, `turn/interrupt`, `turn/steer`.
- Notifications: `turn/started`, `turn/completed`, `item/started`, `item/completed`, `item/agentMessage/delta`, `item/commandExecution/outputDelta`, `item/reasoning/summaryTextDelta`, `item/plan/delta`.
- Server requests (the agent asks the app): the three `requestApproval` methods and `item/tool/requestUserInput`.

The command `codex app-server generate-json-schema --out <dir>` writes the exact protocol schema for the installed version. For Rust, generate serde types from that schema and pin them per Codex version. T3 keeps generated types in `packages/effect-codex-app-server/src/_generated`.

### 2. Subscription and login

- **Claude, both apps:** the app never sees the Claude token. The `claude` process reads its own login from its config directory and keychain. T3 documents an optional second account through the `CLAUDE_CONFIG_DIR` variable (`docs/user/providers-claude.md`). T3 warns that setting `HOME` instead puts credentials where the app will not find them.
- **Claude login check in T3:** it starts the CLI and reads `account` (email, `subscriptionType`, `tokenSource`, `apiProvider`) from the initialize result. Only `tokenSource: "none"` with no key and no email counts as "not signed in". Message shown: "Claude Code is not authenticated. Run `claude auth login` and try again."
- **Claude login check we can use:** `claude auth status` prints JSON, exits 0 when signed in and 1 when not. The `authMethod` field is one of `none`, `claude.ai`, `oauth_token`, `api_key`, `api_key_helper`, or `third_party` ([CLI reference](https://code.claude.com/docs/en/cli-reference)).
- **Claude `--bare` mode does not work with a subscription.** Anthropic says bare mode "never reads OAuth credentials or the system keychain" ([headless docs](https://code.claude.com/docs/en/headless)). Do not pass `--bare` if the user signs in with a subscription.
- **Codex, "existing login" mode (both apps):** the user runs `codex login`. The CLI caches the login in `~/.codex/auth.json` or the OS credential store ([Codex auth docs](https://learn.chatgpt.com/docs/auth)). `codex login status` shows the method. `codex login --device-auth` works when the browser callback is blocked.
- **Codex, T3 "Connect with ChatGPT" mode:** T3 runs OAuth itself against `auth.openai.com`, with scope `chatgpt.tokens.use.direct` and a client ID that starts with `oaiapp_`. It then points Codex at a custom model provider named `openai_token_sharing` through `-c` config flags (`CodexManagedRuntime.ts`, `CodexChatGptAuth.ts`). This uses OpenAI's "Sign in with ChatGPT" token-sharing program. T3 is listed on OpenAI's page as an open-source integration ([page](https://learn.chatgpt.com/docs/sign-in-with-chatgpt)). Our app should not copy this mode (see the terms section).
- **Google:** Gemini CLI consumer login stopped working on June 18, 2026. Google points users to the Antigravity CLI ([Google notice](https://developers.google.com/gemini-code-assist/docs/deprecations/code-assist-individuals)). T3 and Orca both run Google's Antigravity ACP agent, which has its own sign-in, plus a Gemini API key option.

### 3. Event stream to chat thread

Both apps convert each vendor's events into one internal model, then draw the chat from that model. Never draw directly from vendor events.

- **Messages:** text arrives as deltas (`stream_event` text deltas for Claude with partial messages on, `item/agentMessage/delta` for Codex). T3 coalesces deltas before saving (`ProviderTextDeltaCoalescer.ts`).
- **Tool calls:** Claude `tool_use` and `tool_result` blocks, and Codex `item/started` and `item/completed`, become "tool call" items. T3 has a per-provider presentation step (`CodexToolPresentation.ts`) that turns raw tool names into readable rows.
- **Approvals:** the agent pauses and waits for the app. T3 holds the pending request in a deferred value, shows a card with Approve and Decline, then returns allow or deny. For Claude it can also return a "for this session" grant (`permissionResultFromDecision` in `ClaudeAdapterV2.ts`). A cancel returns `interrupt: true`. Codex replies with `acceptForSession` when the user chose that earlier.
- **Questions from the agent:** Claude `AskUserQuestion` and Codex `item/tool/requestUserInput` render as a question card. T3 notes that Codex "async questions" are answered with a new user message, not an RPC reply (`docs/internals/providers.md`).
- **Interrupt:** send the vendor's interrupt (`query.interrupt()` or `turn/interrupt`), and wait for the turn to end with an interrupted status. Do not kill the process. T3 notes that iterating the raw SDK generator can deadlock interruption (comment near line 882).
- **Resume:** save the vendor's session or thread ID with the chat. On reopen, pass `resume` (Claude) or call `thread/resume` (Codex). Orca checks first that the Claude transcript file exists, because `--resume` fails without one and `--session-id` collides with an existing one.
- **Usage limits:** Claude Code holds the turn until the limit window reopens, so the chat looks "working". T3 shows which limit was hit and the wait time (`docs/user/providers-claude.md`). Handle `system/api_retry` events, whose `error` field includes `rate_limit`, `authentication_failed`, `oauth_org_not_allowed`, and `account_on_hold` ([headless docs](https://code.claude.com/docs/en/headless)).

### 4. Extra tools (MCP)

**T3 Code** is the model for us.

- Claude: `claudeMcpQueryOverrides()` in `ClaudeAdapterV2.ts` (around line 2017) sets one server named `t3-code` with `type: "http"`, a `url`, and `headers: { Authorization: ... }`. It also adds `mcp__t3-code__*` to `allowedTools` so those calls need no approval. In read-only sandbox mode it allows only a read-only subset.
- T3 sends MCP credentials over stdin, not on the command line, "to keep them out of SDK argv" (comment near line 1188). Do the same, or use a temp file that only the current Windows user can read. A token in argv is visible to other local processes.
- Codex: `codexThreadRuntimeParams()` in `CodexAdapterV2.ts` (around line 1395) passes `config` to `thread/start` with `mcp_servers.t3-code = { url, tool_timeout_sec, http_headers: { Authorization } }`. It overrides only its own server name, so MCP servers from the user's Codex config survive.
- T3 adds usage instructions to the system prompt (Claude `append`) and to Codex developer instructions (`CodexDeveloperInstructions.ts`).
- One MCP entry per thread (named by thread) is used where the agent keeps MCP config per directory (OpenCode).

**Orca** does not register an MCP server for its agents. It installs an `orca` command-line tool and skills, and writes hook scripts into the agent's config (`src/main/agent-hooks/`, `src/main/codex/hooks/`). It also manages Codex `config.toml` MCP sections (`src/main/codex/configuration/toml/config-toml-mcp-servers.ts`). Writing into the user's agent config is more invasive than T3's per-session approach. Prefer T3's way.

For our app, the per-session pattern is:

- Claude: `--mcp-config` (or the stdio control message) with `{"mcpServers":{"<name>":{"type":"http","url":"http://127.0.0.1:7391/mcp","headers":{"Authorization":"Bearer <token>"}}}}`.
- Codex: `config` object on `thread/start`, as above.
- Use a new token per app run or per session. Bind the server to 127.0.0.1 only (already planned).
- Decide whether the agent also gets its built-in tools (shell, file edit). For a music editor, start with them off or read-only. Claude has `--tools` and `--allowedTools`. For Codex, set a read-only sandbox and an approval policy on the thread. I did not verify the exact Codex parameter names; check the generated schema.

### 5. Licences and terms

**Code licences**

| Item | Licence | Can we reuse it in a closed, paid app? |
| --- | --- | --- |
| T3 Code | MIT | Yes. Keep the copyright and licence text in a notices file. T3's own third-party notices are in `third-party-licenses/`. |
| Orca | MIT | Yes, same condition. |
| Codex CLI and app-server | Apache-2.0 ([repo](https://github.com/openai/codex)) | Yes. If we ship the binary, keep the licence and notices. |
| Claude Code binary and Agent SDK | Anthropic terms, not open source. SDK use is governed by the [Commercial Terms](https://www.anthropic.com/legal/commercial-terms) ([SDK overview](https://code.claude.com/docs/en/agent-sdk/overview)) | Do not bundle Claude Code. See below. |
| OpenAI "Sign in with ChatGPT" DevKit | "Noncommercial License v1.0" ([repo](https://github.com/openai/sign-in-with-chatgpt-devkit)) | No. |

Do not copy T3 or Orca logos, names, or icons.

**Anthropic (Claude)**

Sources: [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance), [Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview), [Consumer Terms](https://www.anthropic.com/legal/consumer-terms), [help article on SDK and plan limits](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan).

- The legal page says developers building products, "including those using the Agent SDK", should use API key authentication. It says Anthropic does not permit third-party developers to offer Claude.ai login in their apps, or to route requests through Free, Pro, Max, or Ultra plan credentials for their users.
- It also says developers "may not collect, store, or intermediate Claude.ai credentials or session tokens". Sign-in must finish "through Anthropic's own flow".
- The same page leaves one door open. It does not stop an end user from signing in to "the unmodified Claude Code binary with their own Claude subscription", including where a platform hosts Claude Code.
- If we preinstall or run Claude Code in our product, the legal page requires the Commercial Terms, an unmodified binary, and each end user signing in with their own credentials. We must not pay for or resell their usage.
- The SDK overview note says that unless previously approved, Anthropic does not allow third-party developers to offer claude.ai login or rate limits for their products, including agents built on the Agent SDK.
- Anthropic "reserves the right" to enforce this "without prior notice".
- The Consumer Terms bar automated access (bots, scripts) except through an API key or where Anthropic "explicitly" permits it (section 3). Reading this together with the legal page, a subscription user driving `claude` from a third-party app sits in a gray area. Nothing I found says it is explicitly permitted.
- Billing status: on June 15, 2026 Anthropic paused a planned change that would have moved SDK and `claude -p` usage to a separate credit. Today, SDK, `claude -p`, and third-party app usage "still draw from your subscription limits" (help article, updated October 7, 2026). It says paused, not cancelled. On October 7, 2026 Max, Ultra, and Team plans got monthly API credits, which apply only with an API key from a linked Console organization.
- Enforcement history: secondary reports say Anthropic blocked subscription tokens in third-party tools starting January 9, 2026, with a "credential only authorized for Claude Code" error, and that OpenCode removed its Claude login. I did not find Anthropic's own page for these dates. See [one report](https://winbuzzer.com/2026/02/19/anthropic-bans-claude-subscription-oauth-in-third-party-apps-xcxwbn/).
- Branding: the SDK page lets partners say "Claude Agent" or "Claude". It does not permit "Claude Code" or "Claude Code Agent" as a name. The legal page lets you say in plain text that your product runs Claude Code, but not use the name or logo in your product name or logo, or imply Anthropic endorses you.

What this means: T3 and Orca both ship this exact approach and are open and popular, but that is not permission. Our app is paid and closed, so we are more visible than they are.

**OpenAI (Codex)**

Sources: [Codex auth](https://learn.chatgpt.com/docs/auth), [app-server](https://learn.chatgpt.com/docs/app-server), [Sign in with ChatGPT](https://learn.chatgpt.com/docs/sign-in-with-chatgpt), [open-source token sharing overview](https://developers.openai.com/siwc/token-sharing-open-source.md), [request a client ID](https://developers.openai.com/siwc/request-client-id.md), [GitHub discussion 8338](https://github.com/openai/codex/discussions/8338).

- OpenAI supports ChatGPT sign-in in the Codex CLI. The app-server page describes the app-server as the interface for "a deep integration inside your own product", including authentication, history, and approvals.
- OpenAI runs a "Sign in with ChatGPT" program where an app can use the user's plan for AI requests. It has two tracks:
  - Open-source and locally hosted apps. T3, OpenCode, Pi, and OpenClaw are listed. The overview says paid or remotely hosted apps should use the interest form instead.
  - Commercial apps. The client ID page says this is "currently offered to a select group of commercial partners" and there is a waitlist.
- So the T3-style "Connect with ChatGPT" mode is not available to our paid closed app without OpenAI approval.
- Running the user's own `codex` with the user's own `codex login` is a different path. I found no written OpenAI rule that blocks it, and no written rule that allows a paid app to do it. In GitHub discussion 8338, a maintainer said on February 9, 2026 that the terms and code licence are "quite permissive", named OpenCode as similar, and added he is not a lawyer. Three later questions about paid desktop apps that ship the app-server (May 5, July 20, and August 27, 2026) have no visible answer.
- OpenAI's consumer terms also mention programmatic use. A poster in that discussion quoted a ban on "automatically or programmatically" extracting data from the services. I did not read OpenAI's current terms of use directly, so confirm this with a lawyer.
- Preview limits when using token sharing: no stored conversation state over HTTP, and hosted tools such as image generation and file search do not run ([preview limitations](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations)). Those limits apply to token sharing, not to the plain Codex login.

**Google (Gemini and Antigravity)**

Sources: [Gemini CLI terms](https://github.com/google-gemini/gemini-cli/blob/main/docs/resources/tos-privacy.md), [Google's March 18, 2026 notice](https://github.com/google-gemini/gemini-cli/discussions/22970), [deprecation notice](https://developers.google.com/gemini-code-assist/docs/deprecations/code-assist-individuals).

- The Gemini CLI terms say accessing the services "using third-party software" is a violation, with the example "using OpenClaw with Gemini CLI OAuth". The terms warn of suspension.
- Google said on March 18, 2026 that it is adding detection for policy-violating use, naming OAuth with third-party software.
- No Google answer was found on whether running the CLI as a child process (`--acp`, `--prompt`) counts. Commenters asked; no official reply was visible.
- Since June 18, 2026, Gemini CLI no longer serves consumer accounts (Code Assist for individuals, Google AI Pro, Google AI Ultra). The replacement is the Antigravity CLI, which is closed source.
- Google publishes an official Antigravity ACP agent in the [ACP Registry](https://github.com/agentclientprotocol/registry/blob/main/antigravity-acp/agent.json). It has its own sign-in. T3 and Orca both run it and download the binary from `dl.google.com`. This is the sanctioned route for a third-party app. I did not find Google terms that say whether a paid app may use a consumer subscription through it. Treat that as open.
- API keys (AI Studio or Vertex AI) are the clearly allowed path for third-party tools.

### 6. Windows support

- T3 Code: Windows desktop app (`winget install T3Tools.T3Code`, `scoop`), PowerShell installer. It resolves `.cmd` shims, hides child windows, and has WSL notes (`docs/user/install.md`).
- Orca: Windows build and WSL support (`src/main/codex-cli/windows-only-agent-cli.ts`, `src/main/claude-accounts/claude-profile-wsl-*.ts`).
- Claude Code on Windows: native install with `irm https://claude.ai/install.ps1 | iex` or `winget install Anthropic.ClaudeCode`. Git for Windows is optional. Without it, Claude uses PowerShell for shell commands. The npm package installs the same native binary. Windows 10 1809 or later ([setup](https://code.claude.com/docs/en/setup)).
- Codex on Windows: `powershell -ExecutionPolicy ByPass -c "irm https://chatgpt.com/codex/install.ps1 | iex"`, or `npm install -g @openai/codex` ([repo](https://github.com/openai/codex)). I did not test Codex's Windows sandbox.
- Antigravity ACP: managed install for Windows x64 and ARM64 (`docs/user/providers-antigravity.md`).

## Recommendation for our app

Tauri 2, Windows, Rust backend, TypeScript UI.

### Which agents first

1. **Codex first to build, Claude in the same release.** Build the Codex adapter first: it has a typed protocol, one long-lived process, and the clearest "embed this" documentation. Build Claude second on the same internal interface. Ship both. Claude is the most requested, but gate it behind the terms decision below.
2. **API key mode for each.** Anthropic Console key, OpenAI API key. These are the unambiguously allowed paths and also the fallback if a vendor closes the subscription path. They also give users without a subscription a way in.
3. **Later: Antigravity over ACP.** One ACP client would also unlock the other agents in the ACP Registry. Do not build ACP for v1.
4. **Skip Gemini CLI.** It no longer serves consumer subscriptions.

### How to run each

Keep one internal event model (message delta, tool call, approval request, question, turn end, error), one adapter per vendor, and a chat UI that only reads the internal model. This is what both reference apps do.

- **Claude:** the Rust backend starts the user's installed `claude` with print mode and `stream-json` in both directions, `--verbose`, `--include-partial-messages`, our MCP config, and a session ID that we choose. It answers `can_use_tool` control requests with the user's Approve or Decline. Do not use `--bare`. Do not bundle the binary. Use the SDK's line protocol, not the Node SDK, so we do not ship Node. Record a real session first and write the parser from that recording.
- **Codex:** the Rust backend starts `codex app-server`, sends `initialize` and `initialized`, then `account/read`, `thread/start` with our MCP server in `config`, and `turn/start`. It answers approval requests and calls `turn/interrupt` on Stop. Generate Rust types from `codex app-server generate-json-schema` and pin a minimum Codex version.
- **Both:**
  - Hidden window (`CREATE_NO_WINDOW`), piped stdio, and kill the whole process tree on exit (Windows job object).
  - Resolve the binary the way T3 does: check `PATH`, `%USERPROFILE%\.local\bin\claude.exe`, and the npm shim target. Let the user set a path.
  - Never read, copy, or log `auth.json`, `.credentials.json`, or keychain entries. Do not set `HOME`. Honor `CLAUDE_CONFIG_DIR` and `CODEX_HOME` if the user set them.
  - Pass the MCP token without putting it in the command line.
  - Show the vendor's own words for limit and account errors.

### What the onboarding agent step checks

Run these checks in the background when the step opens, and again when the user clicks **Check again**. Do not start sessions or open a browser as a side effect of a check. T3 documents this rule for health checks (`docs/internals/providers.md`).

For each agent, in order:

1. **Installed?** Find the binary, run `--version` with a short timeout.
2. **Recent enough?** Compare against our minimum version.
3. **Signed in?**
   - Claude: `claude auth status` (JSON; exit code 0 or 1; read `authMethod`).
   - Codex: `codex app-server` then `account/read`, or `codex login status`.
4. **Which login type?** Subscription or API key. Show it, so the user sees what is billed.
5. **Can it reach our MCP server?** After the first session starts, confirm our server shows as connected (Claude's init event lists `mcp_servers` with a status; check Codex the same way).

### What to show when it fails

Keep text short and plain, one action per state.

| State | Show | Button |
| --- | --- | --- |
| Not installed | "Claude is not installed." | **Install** (shows the official command and a copy button; optional: run the official installer after the user confirms) |
| Too old | "Update Claude." | **Update** (runs `claude update` or `codex update`) |
| Not signed in | "Sign in to Claude." | **Sign in** (runs `claude auth login` or `codex login`, which opens the browser; our app never sees the token) |
| Sign-in in progress | "Finish signing in in your browser." | **Cancel** |
| Signed in with API key | "Signed in. Billed by use." | None |
| Rate limit reached | The vendor's message and reset time | **Stop** |
| Account blocked or policy error | The vendor's message | **Open help** |
| Process crashed | "Claude stopped." | **Restart** |
| Agent unavailable (disabled by us) | Nothing in the chat; the agent is hidden from the picker | None |

If no agent is ready, the chat shows one line, "Connect an agent to chat", with a **Set up** button that opens this step. Per your UI rules, no helper text next to buttons.

### Terms decisions you need to make

1. **Claude with a subscription.** Options:
   - A. Ship it as "use your installed Claude" and accept the gray-area risk, like T3 and Orca.
   - B. Ship API key only for Claude at launch, and add subscription after Anthropic answers in writing.
   - C. Both, with the subscription path behind a setting that we can switch off remotely.

   My pick is C with a written question to Anthropic sales before launch (the legal page tells developers to contact sales). The question: "May a paid desktop app start the user's own unmodified `claude` binary, signed in with the user's Pro or Max plan, and show the output in its own chat?"
2. **Codex with a subscription.** The same question to OpenAI, plus a request to be added to the known clients list that the app-server page mentions. Do not use T3's `openai_token_sharing` mode unless OpenAI approves us.
3. **Product naming.** Call the agents "Claude" and "Codex" in plain text. Do not use "Claude Code" or the logos in our product name or branding.
4. **Do not bundle** the Claude binary. Bundling brings the Commercial Terms conditions into play.

## Not verified

- The exact flags the Agent SDK passes to `claude`. Record a session to confirm.
- Exact Codex `thread/start` parameter names for sandbox and approval policy. Read the generated schema.
- Whether `--mcp-config` expands environment variables in headers. T3 avoids the question by sending MCP config over stdin.
- OpenAI's current consumer terms of use. I read the GitHub discussion and the Sign in with ChatGPT pages, not the terms themselves.
- Google's rules for a paid app using a consumer subscription through the Antigravity ACP agent.
- I did not run either app. Everything above comes from the source code and the documents linked here.
- Enforcement dates for Anthropic's blocks come from secondary reports.
- This is research, not legal advice.

## Update, 2026-11-06: Anthropic's current wording, OpenCode, and ACP

- **Anthropic's legal page** (https://code.claude.com/docs/en/legal-and-compliance, read 2026-11-06)
  still tells developers using the Agent SDK to use API keys and bars routing requests through
  plan credentials. It now also has a section "Can customers offer Claude Code in their products?":
  running Claude Code in a product needs the Commercial Terms, an unmodified binary with its
  sign-in methods intact, and each end user signing in with their own key or subscription, billed
  to them. It says the rule doesn't prevent "an end user from signing in to the unmodified Claude
  Code binary with their own Claude subscription". So: running the user's own installed `claude`,
  signed in through Anthropic's own flow, with our app never touching the credentials, fits the
  written terms. Going through the Agent SDK stays the grey part.
- **OpenCode** 2.2.3 (October 30, 2026) added a "Claude Agent" provider that runs the user's own
  Claude Code through the Agent SDK and never reads the credentials. Anthropic hasn't commented in
  public. In March 2026 OpenCode had removed its earlier Claude Pro/Max plugin after legal requests
  from Anthropic; that plugin used the subscription login directly.
- **ACP (Agent Client Protocol)** lists about 50 agents a client can run through one protocol,
  including Claude (adapter: github.com/zed-industries/claude-agent-acp, built on the Agent SDK),
  Codex CLI (adapter: github.com/agentclientprotocol/codex-acp), Gemini CLI, GitHub Copilot,
  Cursor, OpenCode and Goose. Each agent keeps its own sign-in. Using ACP as the app's agent layer
  means one chat-thread implementation for every agent instead of one per agent.
