# Configuration & Profiles

Magi is configured in Lua using a registration-style API: settings are assigned, registrars declare behavior, and files return nothing.

## Search Paths & Project Sandboxing

Configuration files load in order (later files override earlier ones):

1. `$XDG_CONFIG_HOME/magi/init.lua` (fallback: `~/.config/magi/init.lua`)
2. `~/.config/magi/plugin/*.lua` (alphabetical)
3. `~/.local/share/magi/site/pack/*/start/*/plugin/*.lua` (only after `magi acknowledge`)
4. `~/.config/magi/after/plugin/*.lua`
5. `.magi.lua` in the project directory

**Project file sandbox**: Because `.magi.lua` travels with git checkouts, untrusted project files run in an isolated VM with no filesystem, socket, environment, or `load` access (capped by an instruction budget and 16 MiB memory ceiling). Untrusted `.magi.lua` files may only set `magi.model` (excluding the `safety` helper), `magi.thinking`, and `magi.ui`. Any privileged setting or registrar call aborts startup by name.

To trust checkouts under specific directories (including descendants), list them in your personal `init.lua`:

```lua
magi.trusted = { "/home/you/work" }
```

## Models & Helper Roles

`magi.model` selects the main model and optional specialized helper roles (each named as `provider/model` from `magi models`):

```lua
magi.model = {
  main = "openrouter/z-ai/glm-5.3-flash",
  helper = {
    decision = "decisions/typesafe/jev-1.13",
    -- memory  = "...",  -- default for balthasar tasks (`false` disables notes)
    -- summary = "...",  -- running summary once turns drop out of window
    -- notes   = "...",  -- project note extraction and tidying
    -- curate  = "...",  -- pre-prompt context curation
    -- safety  = "...",  -- second-model permission judge (`magi.mode = "auto"`)
  },
}

magi.helpers = {
  timeout_ms = 20000,
  budget = { per_prompt = 0.05 },
}
```

## Role Programs & Sibling Settings

`magi` discovers sibling programs by role name on `$PATH` (defaulting to `balthasar`, `casper`, and `melchior`) and forwards sibling-scoped configuration tables directly:

```lua
-- Swap any role implementation:
-- magi.memory   = "balthasar"
-- magi.tools    = "casper"
-- magi.melchior = "melchior"

-- Forward settings to siblings in their own vocabulary:
magi.melchior  = { max_tokens = 8192 }
magi.balthasar = { promote_floor = 0.6 }
magi.casper    = { tools = { dino = { off = true }, birdy = { hidden = true } } }
```

## Permissions & Approval Modes

Every tool declares a permission verb (`read`, `write`, `run`, `reach`, or none). Rules match by `anything = true`, `directory = "/path"`, or `program = "name"`. Shell commands are parsed structurally with `rune` so chained commands (`true && sudo ...`) or env prefixes (`PATH=... git`) cannot bypass rules.

```lua
magi.mode = "ask"   -- "ask" | "edits" | "auto" | "locked"
magi.allow = {
  { verb = "run", program = "melchior" },
}
magi.ask  = { { verb = "run", program = "git" } }
magi.deny = { { verb = "run", program = "sudo" } }
magi.may_spawn = true   -- allow `spawn` / `magi fork` without prompting
```

- `magi.deny` and `magi.ask` hold in **every** mode (including `auto`) and are privileged settings.
- `magi rules --apply` compiles project rules from `AGENTS.md` / `CLAUDE.md` into enforced `magi.deny` and `magi.ask` grants.
- Underneath the permission ledger, `casper` enforces kernel-level containment (`bwrap` + Landlock).

## Session Profiles

Profiles bundle an operating mode you can switch into at startup (`magi --profile <name>`) or mid-session (`:profile`, `Alt+P`): prompt additions, model/thinking/helper overrides, skill filters (`preload`/`allow`), permission overlays (`mode`, `allow`, `ask`, `deny`), tool filters (`tools.allow`/`tools.deny`), and allowed subagents (`agents = {}` disables spawning).

Profiles can be declared in `init.lua` or dropped as Markdown files with frontmatter in `~/.config/magi/profiles/*.md` (or inside installed `site/pack/` packs):

```lua
magi.default_profile = "executor"

magi.profiles = {
  planner = {
    description = "Explores the codebase and writes an implementation plan; edits nothing.",
    prompt = "You are in planning mode. Do not modify files.",
    thinking = "high",
    permissions = { mode = "ask", deny = { "write" } },
    tools = { deny = { "write", "edit" } },
    agents = { "explorer" },
  },
  executor = {
    description = "Implements an approved plan cleanly and verifies builds and tests.",
    permissions = { mode = "edits" },
    agents = { "explorer", "builder", "reviewer" },
  },
}
```

## Subagent Roles (`magi.agents`)

`magi.agents` defines named roles a coordinator can spawn via `spawn` or `magi fork --role <name>`:

```lua
magi.agents = {
  explorer = {
    description = "Reads code and docs to answer a question; changes nothing.",
    prompt = "You are an explorer. Do not create, edit or delete files.",
    tools = { deny = { "write", "edit" } },
    permissions = { deny = { "write" } },
    delegate = false,
  },
  builder = {
    description = "Implements one part of a plan, in the files its brief gives it.",
    prompt = "Build and test what you wrote before reporting.",
  },
  reviewer = {
    description = "Reviews a change against its brief for bugs and gaps; changes nothing.",
    tools = { deny = { "write", "edit" } },
    permissions = { deny = { "write" } },
    delegate = false,
  },
}
```

## Hooks, Watchers & Inline `/commands`

- **Watchers (`magi.watch`)**: Passive post-facto observers of session, turn, tool, permission, compaction, and retry events.
- **Lifecycle hooks (`magi.hook`)**: Intercept tool and turn lifecycle stages (pre/post tool execution, turn start/end, footer status pills).
- **Inline `/commands` (`magi.command`)**: Register custom slash commands usable anywhere in a prompt (distinct from TUI `:command` mode).

See [Extending Any Program](../extending/overview.md) for the exact registrar signatures and sandbox rules.

## UI Customization (`magi.ui`)

Every TUI colour (0–255 palette index or `"#rrggbb"`), glyph (borders, spinners, heartbeat beacon), and layout budget (`footer_rows`, `live_share`, `prompt_share`, `beacon_ms`, `beacon_cells`, `footer_pad`, etc.) is configurable under `magi.ui`. See `config/init.lua` for the complete list of keys.
