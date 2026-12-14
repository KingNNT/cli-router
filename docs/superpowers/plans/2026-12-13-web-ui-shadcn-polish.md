# Web UI shadcn polish Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans. Steps use checkbox syntax.

**Goal:** Restyle `apps/web` with shadcn components and a grouped sidebar, no behaviour change.
**Architecture:** Shared layout components (`AppSidebar`, `PageHeader`, `SectionCard`, sticky `SaveBar`, `OptionSelect`, `ProviderSelect` combobox) adopted screen by screen.
**Tech Stack:** React 19, shadcn/ui (radix-nova), Tailwind 4, vitest + testing-library, bun.
**Spec:** `docs/superpowers/specs/2026-12-13-web-ui-shadcn-polish-design.md`

## Global Constraints
- No API/URL/behaviour change; every existing web test keeps its intent.
- Gates per task: `bun run typecheck && bun run lint && bun run test && bun run build` in `apps/web`.
- No `NativeSelect`, raw `<select>`, `<textarea>` or `<button>` left in `src/routes` or `src/components` (outside `ui/`) by the end.

## Review Focus
- Keyboard: Select/Combobox reachable and operable by keyboard.
- Sticky save bar must not cover the last form field (bottom padding).
- Sidebar collapsed state keeps labels as tooltips.
- Toast must not be the only place an error appears.
- Mobile width: sidebar becomes a sheet; tables scroll horizontally.

---

### Task 1: Shell — AppSidebar, Toaster, PageHeader, SectionCard, sticky SaveBar, OptionSelect, test helper
Files: `src/components/{AppSidebar,PageHeader,SectionCard,OptionSelect}.tsx`, `SaveBar.tsx`, `RootLayout.tsx`, delete `Sidebar.tsx`, `src/test/select.ts`, `src/test/setup.ts` (jsdom shims for Radix Select: pointer capture, scrollIntoView, matchMedia).
- [ ] Test: sidebar shows the two groups with all nine links; save bar hidden when clean, shown with "Unsaved changes" when dirty.
- [ ] Implement; gates; commit `feat(web): grouped shadcn sidebar and shared page layout`.

### Task 2: Selects everywhere
Files: `ProviderSelect.tsx` (combobox), routes using `NativeSelect` (routing, models, quota, requests, providers index + fields), their tests (use `chooseOption`), delete `ui/native-select.tsx`.
- [ ] Update tests to the helper first (fail), implement, gates, commit `feat(web): shadcn select and provider combobox`.

### Task 3: Config screens layout — Routing, Models, Quota, Settings, Providers
Cards, PageHeader descriptions, Textarea, Switch, removable Badge buttons, Empty states, Skeleton loading, toast on save.
- [ ] Tests: toast text after save ("Routing saved" etc.), empty states; gates; commit `feat(web): card layout for config screens`.

### Task 4: Overview screens — Status, Usage, Requests (+ detail Sheet), Account
Skeletons, Empty states, Requests row Sheet.
- [ ] Test: clicking a request row opens a dialog showing its error message and upstream model; gates; commit `feat(web): polish overview screens and request details`.
