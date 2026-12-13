# Web UI polish with shadcn — design

## Intent
Make the admin web UI (`apps/web`) look consistent and easier to scan, using
shadcn/ui components throughout. Personal tool; no behaviour, URL or API change.

## Goals
- Every control is a shadcn component: no raw `<textarea>`/`<button>`, no
  `NativeSelect` (browser `<select>`).
- Navigation grouped: **Overview** (Status, Usage, Requests, Account) and
  **Configure** (Providers, Models, Routing, Quota, Settings), shadcn Sidebar,
  collapsible to icons.
- Config screens: title + one-line description, content in Cards, max width
  ~960px; Save/Discard in a bar stuck to the bottom of the viewport, shown only
  when there are unsaved changes.
- Routing split into Cards: Rules, Retries & timeout, Session affinity.
  Models: one Card per alias, targets as rows.
- Feedback: Skeleton while loading, Empty for empty lists, Sonner toast on
  save success/failure (load errors keep the inline banner).
- Requests: clicking a row opens a Sheet with the full row (error message,
  translation, provider, requested and upstream model, tokens, cost).

## Non-goals
URL/API/behaviour changes, theming beyond the existing tokens, proxy-tui.

## Approaches
- **A. Swap components in place, add shared layout pieces (chosen):**
  `PageHeader`, `SectionCard`, sticky `SaveBar`, `AppSidebar`, shared
  `OptionSelect`. Screens keep their models and tests' intent.
- B. Rebuild screens from a shadcn block template — larger diff, little gain.

## Decisions
- Select: shadcn `Select` (Radix). `ProviderSelect` becomes a Combobox
  (Popover + Command) with search. Tests drive them through a shared helper
  `chooseOption(user, label, option)`.
- "Unsaved changes" stays visible text (tests rely on it); the bar is fixed
  to the bottom of `main`.
- Toasts complement, not replace, the "Not saved" error banner (tests and
  screen-reader users rely on it).
- Lint rules that only flag vendored shadcn code are switched off for
  `src/components/ui/**` in `biome.json`.
