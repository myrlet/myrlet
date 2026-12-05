# Myrlet UI Design System

Visual and interaction principles for the Myrlet Web UI (`apps/web/`, React/TypeScript/Vite served same-origin by `hub`, with an optional Tauri 2 desktop shell in a later iteration). Product semantics remain owned by [the canonical architecture](../architecture/README.md).

## 1. Design Intent — Quiet Precision

Myrlet is operational infrastructure, not a chatbot or decorative SaaS dashboard.

- **Calm & precise**: restrained solid surfaces, clear labels, aligned identifiers, explicit state.
- **Truthful**: never invent percentages, step counts, running verdicts, or success/failure from `finished`, `cancelled`, or offline Workers.
- **Task operations are observational**: the workspace does not create/import/cancel/finish Tasks, add subtasks, or retry Executions. It may expose copy-to-CLI shortcuts, but copying a command never executes it. Worker enrollment and administration remain separate, explicit controls in the Workers surface and must use the Hub's authorization contract.
- **Accessible without color**: give every Task status a distinct 16px icon with an accessible Chinese name, and show the visible Chinese label in the Inspector and status filters; keep full keyboard reachability, visible focus rings, and reduced-motion support.
- **Avoid**: nested decorative cards, gradients/glows, ambient animation, hover-only critical actions, native `<select>` elements, or ad-hoc colors/spacing outside shared tokens.

### Reading workflow facts

Explain `held` with the blocking dependency IDs and statuses, and `queued` with the Slot and capability requirements. Display a Worker assignment only for a committed Claim. Use the latest Hub Result in Task Detail, refresh it on invalidation, and remove it after a confirmed clear. A disconnected Hub leaves the last observation stale. The Web workspace remains a reader of Task data; dependency edits and submission belong to the Owner CLI.

## 2. Tokens and Shared Controls

- **Appearance**: exactly two visual themes — **light** and **dark** — selected by **System** (default, follows `prefers-color-scheme`), **Light**, or **Dark**. `useAppearance` writes the resolved value to `<html data-theme>` and persists the selected preference in `myrlet.theme`.
- **Brand**: `BrandMark` (the ant collaboration silhouette) paints with `currentColor`; `public/favicon.svg` mirrors the same path and swaps ink to `prefers-color-scheme`.
- **Fact wording**: Single formatting source for Task status (`等依赖`, `待认领`, `已认领`, `已结束`, `已取消`), Claim milestones, and Progress provenance.
- **Spacing scale**: `4px`, `8px`, `12px`, `16px`, `24px`. Compact desktop controls `28–32px`; dense rows `28–38px`.
- **Typography**: System sans for UI, monospace only for IDs, shortcuts, and aligned numbers.
- **Motion**: `120ms` / `180ms` for state changes; respect `prefers-reduced-motion`. No ambient animation.
- **Storage**: only the non-sensitive appearance preference (`myrlet.theme`), Board layout offsets (`myrlet.atlas.positions`), and the origin-bound Admin session (`myrlet.authToken`: one token, two-hour expiry, cleared on disconnect or `401`) are persisted; **never** store bearer tokens in `localStorage`, URLs, or packaged assets.
- **Controls**: no native `<select>` anywhere. Segmented controls (`.mode-switch`, `.theme-segment`), pills, and buttons carry every choice.

## 3. Shared Visual and Interaction Rules

These rules make Quiet Precision actionable across the Canvas, List, Inspector, and Workers surfaces. They complement the layout below; they do not change product semantics or introduce new UI capabilities.

### Information hierarchy and density

- Design for operational scanning, not marketing presentation. A surface should make its primary object, current observed state, and most useful next piece of context easy to identify.
- Keep the overview concise: identity, state, and one or two decision-relevant signals belong in the primary surface. Put secondary metadata, full Activity, raw JSON, and long Results in the appropriate Inspector or reader view.
- Do not repeat the same fact in the Canvas, List, Inspector, and status bar without a clear difference in aggregation or interaction. Each surface should add a distinct level of detail.
- Use aligned columns for repeated records. Use the system monospace face only for IDs, code, shortcuts, and aligned numeric values; use the system sans face for labels and explanatory text.
- Prefer readable rows, section headings, and subtle dividers for operational data. Use a card when it represents a meaningful object or independently grouped surface, not as a wrapper around every field. Avoid nested decorative cards.
- Preserve the compact sizes defined in Tokens and Shared Controls. Density must come from hierarchy and alignment, not unreadably small text or undersized hit targets.

### Surfaces, color, and shape

- Use semantic CSS custom properties from `apps/web/src/styles/tokens.css`. Do not add raw colors, one-off spacing, arbitrary radii, or local theme overrides when an existing token expresses the same role.
- Use the accent for interactive emphasis such as primary actions, focus, and selection. Do not use the accent as a substitute for Task, Worker, or connection-state semantics.
- Every meaningful status must remain understandable without color: pair its semantic color with the shared icon and visible label. Unknown, stale, offline, and zero are different facts.
- Establish hierarchy primarily through surface tone, borders, typography, and spacing. Reserve shadows for overlays or an explicitly selected/elevated object; do not use shadow as the default separator between every content block.
- Use the shared radius scale consistently. Pills are for compact statuses, filters, and segmented choices; they are not a default shape for large content containers.

### Component state contract

Design and review every interactive or data-bearing component across the states that can actually occur. Do not treat the default screenshot as a complete design.

| State | Required presentation |
| --- | --- |
| Default | Show the current value and its semantic label with the normal surface hierarchy. |
| Hover | Provide transient pointer feedback only; do not make essential information or critical actions hover-only. |
| Focus | Keep a visible focus indicator and a usable keyboard path. |
| Selected | Distinguish persistent selection from transient hover; keep the selected object's identity readable. |
| Disabled | Make the unavailable action visibly unavailable; where useful, explain the unmet requirement rather than relying on opacity alone. |
| Loading | Indicate which region is loading. Preserve usable last-known data when it is still valid to display, and do not imply completion. |
| Empty | Distinguish an actually empty collection from a filter with no matches. Explain the scope where that helps the user understand the result. |
| Error | Show the failed operation or unavailable data source clearly. Offer retry only when retry is a valid and safe operation. |
| Stale / disconnected | Preserve the last observation when appropriate, label it stale, and show connection state separately. A disconnected Hub does not prove a Worker or Execution has stopped. |
| Unknown / missing | Do not render unknown as zero, healthy, offline, or a negative result. Preserve the distinction between absent data and a measured zero. |
| Partial / truncated | State what was loaded and what is missing when the source provides totals or truncation metadata. Never present a partial Snapshot as complete. |

### Interaction and accessibility

- Every meaningful pointer interaction must have a keyboard-accessible equivalent. Keep focus order aligned with visual reading order and preserve visible focus rings.
- Hover is transient feedback; selection is explicit state. Do not use hover styling to imply that an object is selected or that an operation has been committed.
- Do not hide critical actions behind hover. A hover-revealed convenience action must also appear on keyboard focus and remain available through an accessible path on touch layouts.
- Give icon-only controls an accessible name. Pair status icons with visible text wherever the surrounding layout permits; tooltips are supplementary, not the only label.
- Overlays must define Escape behavior, focus entry, and focus restoration to the actual triggering control. Keep the existing Inspector and Workers overlay interaction contracts.
- Task observation and Worker administration are separate interaction domains. Do not add Task-mutating controls to the observational Task workspace; keep explicitly authorized Worker administration in its dedicated surface.

### Motion

- Use the shared motion tokens for ordinary state and control transitions. Keep motion short and purposeful; do not add ambient animation or decorative looping effects.
- Motion may explain a real state change, a live relationship, or user-triggered navigation. It must not imply progress or execution activity that the Hub has not reported.
- Respect `prefers-reduced-motion`; reduce or remove non-essential movement without removing the underlying state change or information.

### Responsive behavior

- Adapt information hierarchy rather than simply scaling the desktop layout down. Preserve Task identity, status, and the primary navigation path before secondary metadata.
- Collapse labels or secondary columns only when the same action and information remain accessible through an explicit accessible name, Inspector, or supported compact control.
- Use the existing surface-width and stage-width behavior documented below. Add a new breakpoint only when a real layout transition requires it, and document the behavior it controls.
- Verify narrow layouts for overflow, clipped controls, inaccessible hover actions, focus traps, and content that silently disappears.

### Use of external design references

External products are references for interaction and information-design patterns, not visual templates. Borrow useful approaches to task scanning, developer-oriented data presentation, dense detail panels, and operational status communication. Do not copy another product's brand colors, logo, proprietary typography, signature shapes, or page composition. Myrlet's tokens, architecture, and product semantics remain authoritative.

## 4. Workspace Information Architecture

The workspace is a single, full-bleed **spatial canvas** workspace with floating glass islands, plus a dense `List` as the alternate view, a floating Inspector, and a modal Workers surface. The canvas fills the viewport edge to edge; there are no bar rows.

- **Floating islands (14px inset, translucent, 16px radius, backdrop blur)**: three at the top. Left: brand, live-connection pill, `Canvas`/`List` switch, and Workspace scope (which opens on `All Tasks`). Center: the `All`/`Active` perspective (`All` is the default), the multi-select status menu, and removable tokens for a Worker focus or a lineage isolation. Right: a mini slot strip (online pulse, short name, per-Slot squares, online/total) that reveals a quick fleet popover on hover and opens the Workers overlay on click, plus the settings menu. Bottom-left is the control cluster (collapsible OVERVIEW minimap, zoom, `Fit`, `Isolate`, dynamic `Restore`, `Arrange`, `Inspector`, and the `Parent`/`Dep` legend when edges exist). Bottom-right is the status pill (`on canvas · matching | loaded of total`).
- **Two spatial zones**: Zone 1 frames each Task tree in a translucent group frame with a title band, a multi-segment aggregate bar (one segment per Task, tinted by state, pulsing while anything is dispatched) and a collapse toggle that shrinks the frame to a summary card without moving other zones; Zone 2 places standalone Tasks that own no tree in a readable column. Every matched Task, including terminal history, remains on the canvas; there is no separate archive projection.
- **Living canvas**: active parent edges and dependency edges flow with an animated dash; hovering or selecting a Task highlights its lineage and dims the rest; `Isolate` (or `F` with a selection) holds that lineage at 15% for everything else and flies the camera to it; dragging a card re-routes its bezier edges live and reveals `Restore`, which snaps every card back to auto-layout; a jump from a Worker slot or a related Task flies the camera (~320ms, using the shared easing) and expands a collapsed group.
- **Floating Peek Inspector and workbench**: the Peek drawer is an inset glass card (460px, drag-resize 360–620px) with a left-edge grab strip inside the card so it can never clip a title; `⤢` expands it to the centered workbench.

- **Task List (`List`)**: A dense, scannable outline. One sticky column header (`Task`, `Status`, `Progress`, `Worker`, `Updated`, `Actions`, plus `Workspace` only in the `All Tasks` scope) sits above `28–34px` rows; opening the Inspector collapses `Workspace` and `Updated` so no horizontal scrollbar ever appears. The `TASK` column keeps a 200px minimum and the filter bar wraps instead of squeezing, so `TASK`/`STATUS` headers can never collide; `Status`, `Progress`, and `Updated` headers sort the outline (attention order for status) and mark `aria-sort`; `ArrowLeft`/`ArrowRight` collapse and expand the focused row's branch: the Task title leads and owns the flexible column, relationship micro-pills (`+n`, `deps`, `retry`) follow inline, and the state, Harness Progress summary (`resolvedSteps/totalSteps`, the floor `percentage` when the plan is non-empty, and the Harness-reported remaining estimate — unknown stays `—`, never a countdown), and assigned Worker align on the row's single line. Multi-node Task Groups are slim dividers, not repeated cards, and a divider shows only a subtree summary (`n subtasks · n queued · n dispatched · n ended`) with a tree glyph — never a repeated group title; independent root Tasks need no divider at all. Hover only tints the row; the desktop-only `Copy ID` action appears on hover/focus/selection and never overlaps the title. Rows are read-only; there is no `Subtask`, `Retry`, or other Task write. The `Expand all` / `Collapse all` control appears only when the scope actually contains a tree (a flat Workspace has nothing to expand). Truncated Snapshots (`tasksTruncated`) state `loaded of total` explicitly. **On phones (`≤820px`)** the column header disappears and the title takes the full row width (wrapping instead of truncating), `Copy ID` is absent from the row (copying lives in Task Detail), status and Worker share one compact line, the Progress line renders only when the Harness actually reported Progress, and empty Progress/Worker cells render nothing at all — no placeholder dash.
- **Work Atlas (Board — default read-only spatial canvas)**: Dot-grid canvas grouping independent root trees (`TASK GROUP`) with left-to-right tree spines (up to 5 levels) and live cubic Bézier curves for the three real Hub relationships (`parentTaskId`, sibling `dependencies`, and `sourceTaskId`). Board controls live in a real dock row above the canvas (`.atlas-dock`, a `Board controls` toolbar) with a read-only relationship legend (solid `Parent`, dashed `Dependency`, dotted `Retry` — the same three line styles the canvas draws), the active-filter pill, and `Fit`, `Focus` (only with a selection), `Restore` (only when a layout can be restored), `Arrange`, and the `Inspector` toggle — so nothing covers the Task Group labels or the first card row. The legend yields before any action on narrow stages, and at `≤480px` the action labels collapse to icon-only buttons (each keeping its accessible name) so `Inspector` never hides past the edge. Selecting a Task mutes unrelated cards (`.atlas-node[data-dimmed]`: subtle border, no shadow, head/meta/footer at `0.45` opacity, edges at `0.3`) while every card title stays fully rendered and readable. Every card is a fixed four-part rhythm at one height: a micro-meta row (one compact status icon with a named tooltip plus `⑂ n` / `dep` chips and the relative update age), a two-line title with tooltip, one no-wrap core signal per state (`已认领` shows a segmented step bar with one pill per reported step), and a borderless footer (executor icon + Worker name + presence dot, with a hover-revealed arrow). Terminal cards remain readable at full contrast. The former triple status (rail + bar + pill) is gone (`已认领` = meter + `1/4 · 25% · 4m`, `等依赖` = blocking count, `待认领` = waiting for a slot, `已结束` = compact `3/3 done · 0s` with no meter, `已取消` = its cancellation answer plus the same counts the List shows), and a closing line of the badge plus `• Worker · relative age`. The Harness kind lives in the Inspector, not on the card, so the closing line never truncates the Worker. `Dim` (default) keeps non-matching cards in place at 25% opacity when a status filter is active; the layout itself never moves a card under a narrowing. Task titles lead each node. The first desktop frame fits every visible card, never magnifying past 100% and never shrinking below the readable `0.5` floor; the fit reserves the `OVERVIEW` map's foot and the zoom cluster's inset, so a card is never framed underneath either overlay. A scope or status-filter change re-frames the visible set rather than keeping the previous camera, so no card starts cropped. On narrow screens the first root is framed for reading, the minimap starts collapsed on phones, and Fit shows the whole board. **The frame follows the stage, not the window**: the docked Workers rail narrows the stage without resizing the window, so opening or closing it re-frames the Board exactly as a first load at that stage width would. A camera the user panned, zoomed, or focused stays put across a resize; a filter or scope change hands it back to the automatic frame. The bottom gesture hint hides whenever the stage is under `960px`, so it cannot land on the `OVERVIEW` map. A cancelled card whose footer states its cancellation draws no Progress meter, so a bar never appears without the report label that explains it. Local presentation dragging, zoom LOD, and the `OVERVIEW` minimap never mutate Hub Task data or relationships.
- **Unified filter & view bar (44px, one row above the canvas/list)**: every narrowing action lives here instead of in four corners. Left: the `All` / `Active` perspective switch (`All` shows every loaded Task and is the default; `Active` = `等依赖` + `待认领` + `已认领`), the Workspace scope picker, a multi-select `Status` menu (each row pairs the shared status icon with its visible Chinese label and states its own count inside the perspective; a 0-count row is disabled), and removable pills for each selected status. Right: the current view's own actions — Board shows the relationship legend (only when the board draws an edge) plus `Fit` / `Focus` / `Restore` / `Arrange` / `Inspector`; List shows `Sort` (Attention / Progress / Updated), `Expand all` (only when a tree exists) and `Inspector`. Changing Workspace scope clears the status narrowing. No native `<select>`.
- **Filters**: the status dimension is a multi-select set, and the status bar's five counters stay a two-way shortcut into it. `Esc` clears the narrowing before it clears the selection. On email-width screens the bar wraps to two rows rather than overflowing. **On the Board** a status narrowing keeps every card in place and mutes non-matches to 25% so context is never lost; the layout does not drop or re-pack cards. There is still no free-text filter, and never a native `<select>`.
- **Filters (status bar counters)**: the five status counters remain a shortcut On desktop, clicking any of the five honest status counters in the status bar toggles `statusFilter`; List and Board both narrow to that status, and the dismissible `.active-filter-pill` (or `Esc`) clears it. **On phones** the five counters collapse into one `status-filter` trigger that names the current status and opens a `menuitemradio` menu (`All statuses` plus the five states, each with its count); choosing a state closes the menu and shows the same dismissible pill. Escape closes the menu first, then clears the filter. Changing Workspace scope clears the status filter, because a new scope is a fresh view. There is no free-text or per-Worker filter, and never a native `<select>`. **Workspace scope** is the picker in both views: a reserved `All Tasks` row (every loaded Task, listed first, with the Snapshot's total) plus one row per Workspace in the Hub catalog. The first frame still lands on one concrete Workspace (`general`, else the first catalog id); `All Tasks` is the operator's explicit choice.
- **Task detail** opens when a user selects a Task. The main view presents its state, progress, and available Result. Open execution details to load Activity in the same panel. Returning restores the previous scroll position and keyboard focus to the details button. The original prompt has its own disclosure. See the [panel tests](../../apps/web/src/components/TaskDetailPanel.test.tsx).
- **Workers** opens a fleet overlay with Worker inventory, approval state, and occupied or available Slots. Reported Executor entries show their kind and advisory `models` list read-only; an empty list reads as the Harness default. Operators can issue an enrollment code, review a pending Worker, and inspect its Tasks. The [authorization contract](../architecture/authorization.md) defines who can perform each action.
- **Keyboard**: use the shortcut sheet (`?`) for the bindings available in the current view. Escape dismisses the active overlay.

**Excluded from the UI**: Task creation/import/cancel/finish/subtask/retry entry points, graph canvas mutation/workflow editors, Saved Views managers, a raw SSE event browser (the former Events tab), static login topology diagrams, and production-bundled demo fixtures or component galleries (keep fixtures/galleries test-only).

### Activity timeline

Render the [typed Activity item](../architecture/hub-api.md#activity-item) by `kind`. Keep the original `seq` order when a timestamp is missing or a later update completes an earlier row. Use one compact action row for commands, file reads, file changes and other tools: action and icon at the start, original command or path in the middle, available range, counts, exit code or duration at the end. The row expands to show the available details. A read range describes the requested window; an open-ended read starting at line 1 may display `L1+`. A file change shows per-path counts such as `+12 −3` only when known. For partial multi-file totals, label the partial coverage or omit the total.

Messages use role-aware text presentation. Adjacent reasoning blocks start collapsed and retain their individual observations on expansion; an intervening action or message ends the group. Use a reported display summary or a simple thinking indicator. Mark bounded partial content as incomplete after an interruption. Background work has a single row that gains its outcome and duration on completion. Show standalone notices and explicit errors in sequence; render publication links only for HTTP(S). Lifecycle boundaries and grouped unknown types belong in the detailed view. Visual grouping preserves API counts, cursor order and row expansion across updates. All renderers use the normalized payload and work independently of raw archive download.

## 5. Frontend ownership

- `App` composes the authentication gate and authenticated workspace. Its hooks own the Hub session and notifications across workspace mounts. `useHub` owns Snapshot, SSE, and enrollment. `useTaskDetail` owns selection and its reads.
- The authenticated workspace owns Board/List mode, status filtering, tree expansion and Inspector behavior. The Task Detail panel owns the task view, execution details, and Result Reader interactions. Worker search belongs to Workers, with confirmation state local to each Worker card.
- The Atlas owns its viewport, pointer gestures, and saved positions. List, Task Detail and Atlas share Task ordering and parent indexing. Each view projects those relationships for its own presentation.
- `styles/app.css` imports feature styles in cascade order. `styles/tokens.css` defines the shared tokens. Tests under `src/__tests__/` follow feature ownership, with workspace flows covering the integration.

## 6. Verification

Before shipping a UI change:
1. Run the frontend typecheck, unit tests, and production build (`apps/web`), plus the Rust workspace checks (`hub` embeds `apps/web/dist`).
2. Inspect the running Web UI in both resolved appearances (light and dark, including System following the OS) at desktop widths, checking keyboard focus, truncation, and reduced motion.
3. Report automated tests and visual checks honestly as separate evidence.
