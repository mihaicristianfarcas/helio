# AI agents on your hosts (computer use)

An AI agent can use a paired host the way you do through Helio: it sees the
screen, and it drives the keyboard and mouse. It works over the same
post-quantum tunnel, the same stream and the same input path, from anywhere
Helio reaches. You hand it a task from Helio's **Agents** page, or give an
agent you already use (Claude Code, Codex, Claude Desktop, Cursor) your
hosts as tools through `Helio mcp`. Either way you can watch it, take over,
pause or stop it, and the host holds it to rules of its own.

## Using it

### 1. Let the agent use a host

The agent is a client of its own: it pairs once per host, like a device, and
the host lists it as an **AI agent**.

- Helio: **Allow…** beside the host, on the Agents page (under **Your
  hosts**) or in **Agent setup** (under **Hosts the agent may use**). Type
  the PIN into the host's Helio (This computer → Devices), or give it to
  `helio host pair PIN` on the host, as for Helio.
- CLI: `helio pair-agent HOST`.
- By hand (headless hosts): `helio-agent identity` prints the agent's keys;
  `helio host add-client NAME X25519 MLKEM --agent` on the host, and
  `helio-agent add-host NAME ADDR X25519 MLKEM` with `helio host identity`'s keys.

### 2. Work with it: sessions

On Helio's **Agents** page, say what you need, pick the host, the model and
when to ask for your go-ahead, and press Return. That opens a **session**: a
conversation with the agent about one host, listed in the sidebar under
**Sessions** with its state (Working, Waiting for you, Paused, Connected,
Idle). You and the model take turns: ask it something, have it do
something, look over its shoulder, do a bit yourself, ask again.

![An agent session in Helio on a Mac: the agent asks for a go-ahead to empty the Recycle Bin, beside the Windows desktop it saw after its last step, and its plan](images/helio-agent-session.jpg)

- **The model answers in words** (Markdown) and **uses the host when a
  message needs it**. A turn's actions fold into one line ("Used the
  computer, 6 actions") that opens to each action, its result and the
  screen after it.
- **The connection is the session's**: made at the first action (or when
  you log in), kept between turns so the next turn finds the desktop as the
  last one left it, let go after 20 idle minutes (the next message connects
  again), ended with the session.
- **What the agent sees** (the eye at the top) is a side panel: the screen
  after the latest action with a ring where it landed — the picture the
  model got, not a second stream — every step so far, the model's plan as
  it ticks it off, and the session (the host, the agent and its model, who
  has the keyboard and mouse, the connection, this turn's actions and
  minutes left, tokens). The top of the page holds only the session's title
  and its buttons.
- **Log In** opens the session's desktop in a stream window beside the
  agent. **Ctrl+Alt+Shift+T** takes the keyboard and mouse and gives them
  back; closing the window leaves the session running.
- **Pause** holds the agent before its next action, **Stop** stops the turn
  (the session stays), **End Session** ends the conversation and lets the
  host go.
- **Your go-ahead for risky steps** (the default; the hand beside the
  message field switches to every step, or never). Before it deletes files
  or data, spends money, sends or posts for you, changes account, security
  or system settings, installs software or types a password, the model asks
  (with exactly what it will do and why). Rules also catch what it types and
  the keys it presses, whether it asked or not: commands that delete or
  overwrite for good (`rm -rf`, `del /s`, `Remove-Item -Recurse`, `format`,
  `git push --force`, `DROP TABLE`, `curl … | sh`, …), what looks like a
  password, a key or a card number, and Shift+Delete, Ctrl+Alt+Delete,
  emptying the Trash or locking the screen, under any name the agent gives
  the keys and held around a click too. A click is never judged by rule:
  only the model knows what is under it, and clef, if you turn its
  [screen checks](#screen-checks-cloudflare-clef) on. A question about a
  step shows it whole: all of a text the agent would type, a newline as
  `\n`. A question waits up to 15 minutes (not counted against the turn);
  no answer is a no. A yes to the model's own request covers the risky
  actions that carry it out, for 2 minutes, so you are not asked twice:
  those it quoted, each once. A text it types must be a piece of the
  request in backticks or quotes, the same but for case and runs of
  spaces (a line break is not a space: typed, it is Enter); keys may also
  be a plain word of it, such as Return. Anything else, the same keys
  pressed again, or a click clef holds, is asked about again.
- **Notifications** (macOS): when a session is not on screen, Helio tells you
  when the agent asks for your go-ahead (with **Allow** and **Don't** on the
  notification), waits at a sign-in or administrator prompt, is done, or
  stopped.

Your own desktop streams are sessions too: a host you stream from the
**Hosts** page is listed under **Sessions** while the stream is up. You can
stream a host yourself at any time, with or without an agent session on it.

### Who does the thinking

Helio runs no model of its own. Pick one under **Agent setup** (the **Model**
menu):

| Provider | How it runs | What you need |
|---|---|---|
| Codex (ChatGPT plan) | `codex exec`, with Helio's tools only | Codex installed, `codex login` with ChatGPT |
| Claude Code (Claude plan) | `claude -p`, with Helio's tools only | Claude Code installed and signed in |
| Antigravity CLI (Google plan) | `agy -p`, with Helio's tools only | Antigravity CLI installed and signed in (run `agy` once) |
| Anthropic API key | Helio drives Claude's computer toolset itself | a key (`ANTHROPIC_API_KEY`, or saved in Agent setup) |
| OpenAI API key | Helio drives OpenAI's computer tool itself | a key (`OPENAI_API_KEY`, or saved) |
| OpenRouter API key | the actions offered as functions | a key; any model with tools and images (`:free` models cost nothing) |
| OpenAI-compatible endpoint | the same, against your URL | Ollama, LM Studio, a gateway |

Helio looks for Codex, Claude Code and Antigravity CLI as it opens, off its
window's thread (finding Codex or Antigravity CLI runs it for its version): one
installed while Helio runs is found once you quit Helio and open it again. A
program set under **Program** is looked at as you set it.

A turn stops after **60 actions or 15 minutes** by default; both, the
display size (1280x800 by default) and when to ask for your go-ahead are
settings. `ANTHROPIC_BASE_URL` and `OPENAI_BASE_URL` point the API loops at
a gateway or proxy, as the makers' SDKs allow.

**What is kept.** Helio keeps sessions in memory only; each has a working
folder under `agent/conversations/` in Helio's data folder that is removed
when it ends. Codex, Claude Code and Antigravity CLI keep a session's
thread themselves, screenshots included — that is how the next turn resumes
it (Codex under `~/.codex/sessions/`, Claude Code under
`~/.claude/projects/`, Antigravity CLI under `~/.gemini/antigravity-cli/`)
— and ending the session does not remove those. One-off runs (`helio-agent
run`) keep nothing of Helio's: a run's working folder, under `agent/runs/`,
is removed when the run ends, and Codex and Claude Code are told not to
keep the run. Antigravity CLI has no such switch: it keeps every run's
conversation and screenshots in `~/.gemini/antigravity-cli/`. `agy
conversations clean` removes conversations; in agy 1.5.21 it leaves their
screenshots, in the `brain/` folder beside them. (A run that Helio did not
see end, because it crashed or was killed, keeps its folder until you
delete it.) Both of Helio's folders hold the screenshots and what the agent
did and asked you about, so on macOS and Linux they are readable only by
you.
Whatever the provider, the screenshots go to the model's maker as
the model's input; with screen checks on, they also go to Cloudflare.

From the command line:

```sh
helio-agent providers                 # what can run here
helio-agent run --host gaming-pc --provider codex "Open Notepad and write a shopping list"
helio-agent run --host gaming-pc --provider anthropic --max-actions 30 "…"
helio-agent run --host gaming-pc --provider codex --approvals every "…"  # every action asks y/N
helio-agent converse --host gaming-pc --provider codex "What is open?" --then "Close it"
echo "$KEY" | helio-agent set-key openrouter
```

The full list of flags is in [cli.md](cli.md#helio-agent--ai-agents).

### Screen checks (Cloudflare clef)

Clef, Cloudflare's decision model (`@cf/cloudflare/clef` on Workers AI),
can look at the screen before the agent's steps. It answers questions about
a picture with probabilities: it writes nothing and does nothing, so it
never drives the host; it holds steps for you. Turn each check on under
**Agent setup** → **Screen checks**:

| Check | Before | Clef is asked | When it is 50% sure or more |
|---|---|---|---|
| Clicks | A left click, a drag's drop, Enter (a key, a held key, or a new line in typed text) | With a ring where the click lands (none when Helio does not know where the pointer is): does it delete, spend, send or post, change settings, or install? | The step waits for your go-ahead, as a rule's catch does (with **Ask for your go-ahead** on risky steps) |
| Typing a secret | Typing | Is the focus in a field for a password, a PIN, a key or a card number? Clef is told how many characters, never which | The step waits for your go-ahead |
| Personal information | Every screen the model gets | Does it show passwords or keys, payment or bank details, ID numbers, health records, private messages, or people's addresses or phone numbers? | Helio asks whether the model may see it. A yes covers screens with that kind for the rest of the turn; on a no, or no answer in 15 minutes, the model gets no picture, only a note saying why and to stop |

You need a Cloudflare account ID and a Workers AI API token: on the Workers
AI page of Cloudflare's dashboard, **Create a Workers AI API Token**. Save
the token in Agent setup or with `helio-agent set-key cloudflare`, or set
`CLOUDFLARE_AUTH_TOKEN` (and `CLOUDFLARE_ACCOUNT_ID`).

- **Checks only add holds.** A click clef thinks harmless still meets the
  rules and the model's own question.
- **When clef cannot be reached**, clicks and typing go on as they would
  without it; a screen goes to the model only if you allow it.
- **The personal-information check asks whatever the approvals setting.**
  It applies to every agent that uses your hosts from this computer,
  `Helio mcp` included; where nobody can be asked (an agent outside Helio),
  such a screen is withheld.
- **Clicks and Typing a secret apply to `Helio mcp` too.** Nobody can be
  asked there, so a step they hold is refused, as one the rules hold is,
  and the model is told it needs your go-ahead; with **Risky steps** on
  (Agent setup, **Your hosts in other agents**), such steps go ahead.
- **Each check sends the screen to Cloudflare**, at most 1280 pixels
  across, as a JPEG: Workers AI refuses larger pictures (a PNG of
  Windows 11's own desktop is one) before clef sees them. Clef costs $0.24 per million input tokens; clef-flash, smaller
  and faster, $0.09. A check adds clef's time to the step: 209 ms median
  in Cloudflare's own run, plus the network.
- **Not measured on screens yet.** Cloudflare's benchmarks have no
  screenshots in them. `helio-agent check SCREEN.png --click X,Y` (or
  `--enter`, `--typing N`, `--personal`) prints what clef makes of a
  screenshot of yours.

### 3. Or use your hosts from another agent (MCP)

`Helio mcp` is an MCP server on stdin/stdout that acts as this device's
agent:

| System | Command |
|---|---|
| macOS | `/Applications/Helio.app/Contents/MacOS/Helio mcp` |
| Windows | `%LOCALAPPDATA%\Programs\Helio\Helio.exe mcp` |
| Linux | `helio-app mcp` |
| A build | `helio-agent mcp` |

**Agent setup**, under *Your hosts in other agents*, lists the agents on
this computer and adds the server to any of them (**Add**), takes it out
again (**Remove**), or points an entry left by another copy of Helio at this
one (**Update**). From a terminal, `Helio mcp install` does the same:

```sh
Helio mcp status                      # each agent, and whether it has the server
Helio mcp install codex claude-code   # or --all: every agent found here
Helio mcp uninstall opencode
```

| Agent | `APP` | Where the entry goes |
|---|---|---|
| Claude Code | `claude-code` | `~/.claude.json` (or `$CLAUDE_CONFIG_DIR/.claude.json`) |
| Codex | `codex` | `~/.codex/config.toml` (or `$CODEX_HOME`) |
| OpenCode | `opencode` | `~/.config/opencode/opencode.json`, with a 60 s timeout |
| Gemini CLI | `gemini` | `~/.gemini/settings.json` |
| Antigravity CLI | `antigravity` (or `agy`) | `~/.gemini/config/mcp_config.json` |
| Qwen Code | `qwen` | `~/.qwen/settings.json` (or `$QWEN_HOME`) |
| Cursor | `cursor` | `~/.cursor/mcp.json` |
| GitHub Copilot CLI | `copilot` | `~/.copilot/mcp-config.json` |
| Factory Droid | `droid` | `~/.factory/mcp.json` |
| Amp | `amp` | `~/.config/amp/settings.json` (`amp.mcpServers`) |
| Kiro | `kiro` | `~/.kiro/settings/mcp.json` |
| Crush | `crush` | `~/.config/crush/crush.json` (or `$CRUSH_GLOBAL_CONFIG`) |
| Cline CLI | `cline` | `~/.cline/data/settings/cline_mcp_settings.json` (or where `$CLINE_MCP_SETTINGS_PATH`, `$CLINE_DATA_DIR` or `$CLINE_DIR` say) |
| Kilo Code | `kilo` | the first of `kilo.jsonc`, `kilo.json`, `opencode.jsonc`, `opencode.json` and `config.json` in `~/.config/kilo` (or `$KILO_CONFIG_DIR`), else a new `kilo.json`; with a 60 s timeout |
| Claude Desktop | `claude-desktop` | `claude_desktop_config.json` in its settings folder |
| Diri | `diri` | each of Diri's agent accounts with a settings folder of its own; the others use Claude Code's and Codex's |

The entry is called `helio`. The rest of each file stays as it was (its
keys in their order, Codex's comments). A file with comments in its JSON
(OpenCode's `opencode.jsonc`, Kilo Code's `kilo.jsonc`) is not rewritten:
add the entry there by hand. `~/.config` is where `XDG_CONFIG_HOME` says,
on every system.
An agent reads its servers when a session starts, so start a new one. By
hand, in any agent:

```sh
claude mcp add --scope user helio -- /Applications/Helio.app/Contents/MacOS/Helio mcp
codex mcp add helio -- /Applications/Helio.app/Contents/MacOS/Helio mcp
# elsewhere: {"mcpServers": {"helio": {"command": "…/Helio", "args": ["mcp"]}}}
```

The tools, named as in Claude's computer-use toolset:

- `list_hosts`, `connect` (host, width, height), `disconnect`, `wake_host`
- `screenshot`, `zoom` (a region, enlarged)
- `left_click`, `right_click`, `middle_click`, `double_click`,
  `triple_click` (at `coordinate`, with modifier keys in `text`: shift,
  ctrl, alt or super, no other key)
- `left_click_drag`, `mouse_move`, `left_mouse_down`, `left_mouse_up`,
  `scroll`
- `type`, `key` (xdotool names: `ctrl+s`, `Return`, `alt+Tab`, `super`),
  `hold_key`
- `wait`, `cursor_position`, `wait_for_control`, `session_status`
- `share_plan` (the model's plan, for the person watching)

Every action answers with a screenshot of the screen once it has settled.
After 10 minutes without a call the server lets the host go; the next call
connects again. Nobody can be asked for a go-ahead here: a step the
[rules](#design-decisions-and-why) or your [screen
checks](#screen-checks-cloudflare-clef) would hold is refused, unless
**Risky steps** under **Your hosts in other agents** in **Agent setup** is
on. That switch is for these agents alone: **Ask for your go-ahead** is for
the runs and sessions Helio starts, and neither changes the other.

### 4. Watch, take over, stop

- **Log In** (a session's page), or `helio watch HOST`, opens the agent's
  screen in a stream window (waiting up to 25 s for an agent still
  starting). **Ctrl+Alt+Shift+T** takes the keyboard and mouse; pressing it
  again hands them back. While another person has them it does nothing:
  they are that person's to hand back, or the host's own Helio's.
- **While you have them, the agent waits** — up to 15 minutes, not against
  the turn's minutes. Its next action is then not done: the model gets the
  screen as you left it and decides again. The same goes when you pause it
  (in Helio or Helio Host), use the host's own keyboard or mouse, a secure screen
  is up, or nobody watches an agent that may act only while watched.
  **Stop** or **End Session** end the wait at once.
- **The host's Helio (This computer)** shows an agent's session — who watches, what
  holds the agent, and each action as the agent described it — with
  **Pause**, **Resume**, **Hand back** and **Stop**. Under **Devices**, each
  agent's permissions: **See the screen**, **Keyboard**, **Mouse** and **Act
  while nobody watches**, or in one go **See and control**, **Only while
  watched** or **See only** (a change applies to a running session at
  once; [usage.md](usage.md#what-each-device-may-do)). A person needs
  **Watch AI agents** among their device's permissions to watch, and the
  keyboard or mouse to take over. Under **Settings > AI agents**:
  whether agents are allowed at all, and how long someone using the host's
  own keyboard or mouse holds an agent (10 s).
- **A hold outlasts the agent's session.** A pause, a take-over and
  someone at the host hold the agent's next session too, if it ends its
  session and starts another: until you **Resume** or **Hand back**, or the
  host's keyboard and mouse are left alone for the hold's length. They are
  kept for as long as Helio Host runs. **Stop** ends the agent's session and
  turns its next ones away, across restarts of the host, until you press
  **Allow Again** on **This computer** (or pair it again).

## The rules the host holds agents to

Helio Host enforces these on what arrives, whatever the agent's model does.
Two of them lean on the agent's program, so a modified one holding an
agent's key gets around them: the host tells someone at it from the agent
by time (rule 4), and what it logs is what the agent says (rule 8).

1. **Never over a person.** An agent is refused while a person streams, even
   with take-over allowed.
2. **A person always wins.** A person who starts a stream takes over from an
   agent, even with take-over off.
3. **A secure screen is a person's.** On the sign-in screen, the lock
   screen, a UAC prompt or Ctrl+Alt+Del, the agent's input is held. A
   Linux host sees only a lock screen that tells logind
   ([platforms/linux.md](platforms/linux.md#ai-agents)).
4. **Someone at the host comes first.** Input at the host itself holds the
   agent until 10 s after it stops. On a Windows host whose monitors the
   session turned off, it ends the agent's session instead, and refuses its
   next until then: the person there would otherwise sit at a dark screen.
   The host tells their input from the agent's by time, which input
   injected without a 300 ms break hides (**Telling someone at the host
   from the agent**, [below](#design-decisions-and-why)). A Linux host under
   Wayland cannot see it at all
   ([platforms/linux.md](platforms/linux.md#ai-agents)).
5. **Permissions per agent.** Without **See the screen** it is refused.
   Without the keyboard or the mouse, an action that needs it is refused,
   and the model is told what it may use instead; without both, it may
   only look. Without **Act while nobody watches**, its input is held until
   a person watches its session.
6. **Watchers and take-over.** People whose devices may watch agents may
   watch an agent's session; a watcher who takes over drives the host, as
   far as their own permissions go, while the agent's input is held. No
   other agent takes over a session a person paused or took over.
7. **A person's hold lasts.** A pause, a take-over or a stop is not undone
   by the agent ending its session and starting another. A pause or a
   take-over is not undone by another person watching either: only by the
   person who took it, or on the host's own Helio.
8. **Everything is written down.** Helio's agent says what each action is
   before doing it, and Helio Host logs it and shows it. The words are the
   agent's: the host does not check them against the input, and a note
   lost on the way is missing (control messages are not resent).

The agent hears why it is held. Its next action waits for the hold to end
(up to 15 minutes in the runs and sessions Helio starts; 50 s for `Helio mcp`,
whose clients give a call about a minute) and then answers with what
happened and the screen, so the model decides again. If the hold outlasts
the wait, the action fails and the model is told to stop and report.

## Design decisions, and why

**Helio is the tool, not the agent.** Models change every month, and
people already pay for some: a subscription through the maker's own program,
or a key. A subscription is only ever used through that program (Codex,
Claude Code, Antigravity CLI), as its terms want; Helio never reads their
credentials.

**An agent is a client of its own.** It pairs with a separate key, and the
role is sealed with the PIN's key, so the host knows it by key rather than
by what it claims. So the rules cannot be skipped by an agent that forgets
to say it is one; a person can watch the agent from the same computer; and
the agent's permissions can be changed or revoked without touching the
person's.

**Permissions say what, the rules say when.** An agent's permissions are a
person's device's (Apollo's per-client permissions), less what an agent may
never do — share the clipboard, start apps, watch, take over a person — and
with one of its own: acting only while watched, for the work you want to
see done. A keyboard-only agent works by shortcuts; the model is told so
before anything is sent, rather than finding its clicks did nothing.
The agent keeps its identity and hosts in `agent/` in Helio's data folder.

**The display is the model's size.** Windows and Mac hosts make their
virtual display the size the agent asks for (1280x800 by default, the size
Anthropic and OpenAI suggest for computer use). Screenshot, display and
coordinates are then one space: nothing is scaled. A Linux host scales its
screen to it, as it does for Helio.

**A settled screenshot after every action.** Agents look after every step
anyway, and a picture mid-animation misleads them. An action waits at least
150 ms, then until nothing but a caret's blink has changed for 350 ms (a
coarse 16x16-block luma fingerprint), at most 2.5 s. One round trip per
step, not two.

**The tools are Claude's computer toolset's** (`left_click` with
`coordinate`, `key` with xdotool names): models of every maker handle them,
and for Claude they are the trained names. OpenAI's actions and chat-model
functions map onto the same code.

**The MCP server is written here** (JSON-RPC over stdio), not taken from an
SDK: the protocol is small, the Rust SDKs change fast, and nothing but
protocol may reach stdout. It answers protocol versions 2024-11-05 to
2025-11-25. A session lends it to Codex, Claude Code and Antigravity CLI
over HTTP on 127.0.0.1 instead, with a token of its own
([SECURITY.md](../SECURITY.md#the-model) says what that exposes).

**The CLI agents run with Helio's tools and nothing else.** Codex runs
with its shell, its own computer use, browser, apps, plugins and sub-agents
off, without the user's Codex config, in an empty directory with a
read-only sandbox; Claude Code with no built-in tools, only Helio's, and
a strict MCP config. Antigravity CLI has no switch for its tools, so it
runs as a custom agent of Helio's, in a working folder of its own: the
agent has Helio's prompt in place of agy's and, of agy's tools, only
`read_file`, which agy needs to show the model a screenshot (signed in
with a Google account, it hands the model an MCP tool's image as a file,
for Claude and Gemini models alike). Helio's server is offered
under a name of its own (`helio_run`, as a server you added as `helio`
would win over it), and the run's settings allow that server's tools and
reading in agy's own folder, nothing else. A hook, Helio itself
(`Helio mcp agy-hook`), refuses the few built-in tools a custom agent
keeps (two of them read your other MCP servers without asking), and lets
`read_file` open only the screenshots of that conversation. None of the
three can touch the client machine, beyond agy opening the screenshots it
saved: only the host.

**The API loops follow each API's own shape**: Anthropic's computer toolset
with adaptive thinking and prompt caching over an append-only history;
OpenAI's Responses API with its computer tool (a safety check stops the run
until the user says go on); for chat APIs the actions as functions and the
screen as an image in a user message, keeping the last three screenshots.

**Keys are kept like the tunnel's private key**: in
`agent/credentials.toml`, readable only by the user; an environment
variable wins over a saved key.

**A run is bounded twice.** The runner stops a run after its minutes and
kills the agent's program; the MCP server enforces the action budget and
the run's end itself, and stops acting once the process that started it is
gone. A Helio that crashes mid-run leaves no agent acting. A run or session
is also kept to the host you picked: its model's `connect` and `wake_host`
refuse every other host the agent is paired with, and `connect` is refused
after the run's end or between a session's turns.

**Approvals and pausing go through a folder.** Whatever does the actions —
Helio itself, or the MCP server Codex or Claude Code started — checks the
run's control folder before each input action: a `pause` file holds it; a
step to approve is written as `ask-N.json` and waits for `answer-N`. One
mechanism for every provider, with no socket. Whoever can write in the
folder answers, so on macOS and Linux it is made readable only by you, and
one that is a link or another user's is not used: every question is then
a no, and a pause there is ignored.

**Risky steps: the model asks, rules back it up** (`helio-agent/src/risk.rs`).
The model sees the screen and knows what a click will do, so it is told
which steps need a go-ahead and has a tool to ask. A model can forget, so
what can be judged without the screen — typed text and key chords — is
judged by rule too, tuned to stay quiet for everyday typing: a gate that
asks all the time gets clicked through.

**Clef looks where the rules cannot** (`helio-agent/src/judge.rs`). What is
under a click, or whether a field takes a password, is on the screen, so a
check needs a model that sees it. Clef is a decision model: one pass
returns a probability per answer, with no text to parse, which suits a gate
before every click. Clef (27B) is the default over clef-flash (9B): in
Cloudflare's run of its Decision Index, clef tells what fits none of the
options far better (CLINC150+OOS: 97.4 against 66.8), and most clicks fit
none. A text-only decision model, such as TypeSafe's Jev, would need the
screen read out first (OCR or an accessibility tree).

**Watching is a second recipient of the same encode**: no second encoder,
and the watcher sees exactly what the agent sees. Watching is for agents'
sessions only; a person's session is not watchable.

**Telling someone at the host from the agent.** Helio Host cannot see where input
comes from on every system, so it compares times: input at the host more
recent than the last the session injected, by more than 300 ms, is someone
else's (a session's first three seconds excepted). It is a heuristic: a
person pressing a key within 300 ms of the agent's own input goes unseen
until their next one, and input injected without a 300 ms break (a long
text typed, a key held) hides theirs for as long as it lasts. Helio's agent
leaves a longer break after every action, while it waits for the screen to
settle; a modified client that never leaves one keeps someone at the host
from holding it.

**Text types at 66 characters a second on a Windows host.** Windows 11's
WinUI text fields stall for a moment after each word and read the Unicode
keystrokes queued meanwhile as whichever came last, so Helio Host types one
character every 15 ms, on a thread of its own (8 ms garbled; 12 ms and more
typed a 200-character sentence exactly).

**A session is a conversation, and Helio stores none of it.** Keeping
sessions across launches would mean a database of transcripts and
screenshots of a user's computers, with its own retention and security
questions.

## Threat model

It protects against an agent that is confused, or instructed by something on
the screen (prompt injection), acting through helio. Such an agent cannot
act while a person streams, over a person, on a secure screen, while someone
uses the host (each as far as the host's system lets it tell:
[platforms/linux.md](platforms/linux.md#ai-agents)), beyond its
permissions, beyond its run's budget or after its run, or unseen: Helio's
agent puts every action in Helio Host's log, and a person can watch and
stop it. The log names a text the agent typed by its length, never what it
says: it is often a password.

It does not protect against:

- **A malicious program on the client machine.** It can read the agent's
  key, as it can read Helio's: whoever owns the client owns its pairings.
  With the key, a program of its own can act without a word in the log,
  and inject input without a break so that someone at the host does not
  hold it (rules 4 and 8). Unpair the device on the host.
- **An agent outside Helio's runner with other tools.** Claude Code, Codex
  or Antigravity CLI run interactively with Helio added as an MCP server
  still have their shell on the client machine; that is their sandbox's
  business.
- **What an agent does within its permissions.** It is a real computer. Use
  See only for looking, Only while watched for the first runs, and prefer a
  host account without administrator rights for agents' work.

## Status

Verified on a Windows host and a Mac host, and in the Linux container
desktop (`tools/linux/agent-desktop`): pairing an agent, MCP sessions,
Codex and Claude Code runs and sessions, the API loops against a scripted
mock of all three APIs (`tools/linux/agent-tests/mock-llm.py`), OpenRouter's
free models, watching and taking over, the host's rules (a UAC prompt, input
at the host, a person starting a stream, See only set mid-session), typing
Unicode on every host, and approvals across processes. Permissions in the
Linux container desktop: a keyboard-only agent (clicks refused with the
reason, typing done), an agent that may act only while watched (its action
waited 9 s for a watcher, then went on), See only, turned away, and a
person whose watching was refused, then taken away mid-watch.
Antigravity CLI 1.5.21 on a Mac, signed in with a Google account,
against the Windows host: with Claude Sonnet 5.5, a run (it saw the
screen in its screenshots, opened Start and closed it) and a two-turn
session (the second turn resumed the first and remembered it); with
agy's default model (Gemini 4 Neon), a run that took a screenshot and
described the screen. Its hook's decisions (a screenshot
of the conversation opened; another file, a link, `..`, another
conversation's screenshot and the other built-in tools refused) are
unit-tested on macOS and Windows.
A local model driving a Mac host: qwen3-vl:4b, served by Ollama 0.40.21
on a Mac and reached as an OpenAI-compatible endpoint (`helio-agent run
--provider custom`), against a macOS 26.6 virtual machine on that Mac took a
screenshot, named TextEdit as the window in front and typed AGENT into it
(read back from TextEdit). `Helio mcp install` against Claude Code, Codex,
OpenCode and Antigravity CLI: Claude Code, Codex and Antigravity CLI list
the entry, and Claude Code and Antigravity CLI connect to it. In fresh home
folders on a Mac, Gemini CLI 0.72.0, Qwen Code 0.29.4 and Kilo Code 7.8.40
connect to the entry it writes (each one's `mcp list`; Gemini CLI only in a folder it
trusts, as it does with every server); GitHub Copilot CLI 1.0.121 and Amp
list it as enabled, and check no further without an account.

Not verified yet:

- Someone at a Mac host during an agent's session (the idle reading
  itself is unit-tested).
- The real Anthropic and OpenAI APIs (checked against the mock only), and
  paid OpenRouter models.
- Claude Desktop, Cursor, Droid, Kiro, Crush and Cline CLI as MCP
  clients: their entries follow each one's documented format (Crush's and
  Cline CLI's as their published source reads them). `Helio mcp install`
  wrote Crush's and Cline CLI's, which have no command that reads them
  back, and was not run for the other four. Copilot CLI and Amp have not
  connected to it (both list it; each needs an account to go further).
- Sessions with Claude Code (`--session-id`, then `--resume`) and with an
  API key's model: built, not run.
- Antigravity CLI on a Windows or Linux client: the runner and its hook's
  launcher (a `.cmd` file on Windows) are unit-tested, and agy has not run
  there.
- The screen checks against Cloudflare's API: the requests and answers are
  unit-tested against a local stand-in, and clef has not judged a real
  screen yet.

## Tests

Unit tests: `cargo test -p helio-agent -p helio-host -p helio-proto -p
helio-pairing`. `tools/linux/agent-desktop` starts a desktop in the Linux
container for agents to work on, and `tools/linux/agent-tests/` has the
helpers used above (a scripted MCP client, a watcher, a person streaming, the
host's API, the mock model APIs); see its
[README](../tools/linux/agent-tests/README.md).
