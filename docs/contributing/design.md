# Myrlet Design

**Quiet Precision — calm by default, alive when working.**

Myrlet is agent-native operational infrastructure. Agents primarily operate it through the CLI/API; humans primarily use its graphical surfaces to understand distributed work. As mature workflows run with less direct intervention, the monitor becomes the user's everyday view of their work, not a secondary debug panel. It should offer situational awareness without becoming a decorative dashboard or a required Agent chat interface.

This document is the single source of truth for Myrlet's design principles and concrete [Web UI Design System](#web-ui-design-system). The [Product brief](product.md) defines positioning and scope; the [architecture contract](../architecture/README.md) remains authoritative for all system facts, permissions, and supported operations. Design does not expand that contract.

## Scope

The principles below apply to graphical product surfaces. The full Web UI Design System applies to `apps/web/` and a future desktop shell hosting that UI. The public website and documentation site (`site/`) use the principles as guidance, not the Web UI's tokens, layouts, or component contracts. CLI commands, output, and exit behavior remain owned by the [CLI reference](../../skills/myrlet/references/cli.md) and architecture contract.

## Principles

Apply these in decision-priority order. Truthfulness and authorization boundaries take precedence over visual simplicity.

### 1. Truthful by design

Present observed facts, not optimistic interpretations. Distinguish missing, stale, offline, uncertain, and measured zero. Never trade accurate state or uncertainty for a cleaner appearance. Keep observation distinct from control, especially authorized administration; acknowledging a request is not confirmation of its outcome.

### 2. Clarity and density without clutter

Optimize for frequent operational scanning. Make the primary object, its state, and the next useful context immediately recognizable. A returning user should be able to understand what changed, what is active, what was delivered, and which observed facts warrant further inspection without reconstructing every native Session. Use progressive disclosure rather than excessive whitespace, decorative cards, or hidden essential actions.

### 3. Typography is the interface

Establish hierarchy through weight, alignment, spacing, and contrast before adding borders or color. Make repeated records easy to compare and long-form content comfortable to read.

### 4. The operator owns the viewport

Background data must not take over the user's reading position, focus, selection, expansion, or spatial context. Keep the interface stable during live updates and design for loading, empty, error, stale, and unknown states, not just the ideal screenshot.

### 5. Calm surface, meaningful motion

Keep the surface quiet by default. Motion exists to explain observed state changes, spatial continuity, or interaction feedback; it must never block a newer action. Reduced motion must preserve information and functionality.

### 6. Keyboard-first and consistent

Treat efficient keyboard paths, deterministic focus, and predictable dismissal as first-class interaction design. Reuse established tokens, controls, terminology, and patterns; introduce a new pattern only for a concrete unmet need. Accessibility is part of the design, not a later cleanup.

## Applying these principles

Before changing or reviewing a graphical interface, read the principles and the rules applicable to that surface. Inspect the current implementation and, where possible, the actual rendered interface. Preserve accepted decisions unless the change explicitly proposes and justifies a revision.

For a design change, identify the user problem, the existing pattern, the proposed improvement, and the states affected. Prefer the smallest useful change. Review the result against the principles and the applicable verification rules below.

Keep unresolved explorations in their Issue or PR. Update this document when a new durable design rule is accepted, rather than duplicating it in implementation notes. Follow [documentation governance](../README.md) and the existing [verification process](verification.md).

## Web UI Design System

Visual and interaction principles for the Myrlet Web UI (`apps/web/`, React/TypeScript/Vite served same-origin by `hub`, with an optional Tauri 2 desktop shell in a later iteration). The following specifications apply the principles above. Product semantics remain owned by the [canonical architecture](../architecture/README.md).

### 1. Design Intent — Quiet Precision

The following constraints define the Web UI's product boundary and fact presentation.
- **Task workspace is strictly observational**: the Web UI is a fleet and Task monitor plus operator administration console with a separate **Space Chat** collaboration surface; the Task workspace itself is never a Task submission or live Harness control surface. The Task workspace never creates, imports, cancels, finishes, or messages Tasks, adds subtasks, retries Executions, edits dependencies, or changes Task status. Space Chat is not Task submission: it may post messages whose explicit `@task:<id>`, `@role:<name>`, or `@<handle>` mentions the Hub forwards through the existing live Task `append` control path to wake a live Task (including starting the next Round from idle); it never creates a Task or directly changes Task status. This approved lightweight Admin nudge adds no Task submission, lifecycle mutation, dependency/graph editor, or arbitrary live-Harness control to the workspace. Passive Space Chat messages and mentions without a live target wake nothing. Appended in-flight messages sent through the CLI appear passively in the Activity timeline. It may expose copy-to-CLI shortcuts, but copying a command never executes it. Worker, Prompt, capability, policy, and device administration remain separate, explicit controls in their dedicated surfaces and must use the Hub's authorization contract.

#### Reading workflow facts

- Make the monitor useful after unattended operation: foreground current work, reported outcomes, blockers and available Deliverables. Do not infer an action request or business verdict from a Task state or the absence of telemetry.
- Treat Workers as recognizable identities with different reported capabilities, execution environments, and access. Use existing identity and inventory information; distinguish operator-provided descriptions from actual runtime facts. When the Worker reports a known OS family, the Worker mark shows its distinct OS glyph with an accessible name while retaining the Worker name and enrollment color; missing or unrecognized values fall back to the existing initials without guessing. Apply the same Worker identity treatment in Worker views, Task cards, the Workbench, and the Inbox. Do not turn labels, OS family, or model names into verified permissions or introduce new routing logic in the UI.
- Keep stable Task IDs and copyable references easy to find in the relevant detail surface, so a user can hand investigation or intervention back to an external Owner Agent without copying entire logs. Copying is not a Task mutation.
- Make optional observations gracefully absent. Do not require a visually complete Activity timeline, Progress plan, or Session to present a useful Task Deliverable.

Keep Task, Claim, Execution, and Session distinct. Explain `held` with blocking dependency IDs and statuses and `queued` with Slot and capability requirements. A wakeup leaves a Task queued; display a Worker assignment only for a committed Claim. `starting`, `running`, `idle`, and `closing` are claimed states that retain the claim and Slot; `idle` is availability between Rounds, never completion. Show a protected claim after cancellation or a pending release rather than implying the Slot is free. Use the latest Hub Task Result in Task Detail, refresh it on invalidation, and remove it after a confirmed clear. Keep Round Results separate from the Task Result. Derive active execution time from measured Rounds and keep it distinct from elapsed wall time. Never invent percentages, step counts, or running verdicts; `finished`, `failed`, and `cancelled` are terminal facts, never success/failure verdicts. Hub connectivity does not establish Worker health or execution termination; show `workerOnline` and `controlAvailable` as separate freshness facts.

### 2. Tokens and Shared Controls

- **Appearance**: exactly two visual themes — **light** and **dark** — selected by **System** (default, follows `prefers-color-scheme`), **Light**, or **Dark**. `useAppearance` writes the resolved value to `<html data-theme>` and persists the selected preference in `myrlet.theme`.
- **Brand**: `BrandMark` (the ant collaboration silhouette) paints with `currentColor`; `public/favicon.svg` mirrors the same path and swaps ink to `prefers-color-scheme`.
- **Fact wording**: Single formatting source for Task status (`Draft`, `Held`, `Queued`, `Starting`, `Running`, `Idle`, `Closing`, `Finished`, `Failed`, `Cancelled`), Claim milestones, Round outcomes, and Progress provenance.
- **Spacing and controls**: Use the `tokens.css` `--space-*` scale on a 4px grid, with 4–8px between related items. Use `--control-compact` / `--control-default` for hit targets, not the text line height. Dense desktop rows stay within `28–38px`; preserve larger touch targets.
- **Typography**: System sans and monospace, with usage defined under Typography and visual craft.
- **Motion**: Use `--duration-fast` / `--duration-base`; see Motion below.
- **Storage**: keep persisted view state non-sensitive. The current UI uses `localStorage` for `myrlet.theme`, `myrlet.atlas.positions`, `myrlet.lastSpace`, `myrlet.lastView` and `myrlet.lastGroup`. These preferences can outlive a login on the same origin. `sessionStorage` temporarily holds selected route parameters (including Space, Task and message identifiers) for return after login; the UI consumes and removes that entry. Treat identifiers as visible to users of the same browser profile. The Web login credential and HttpOnly session do not belong in JavaScript state or web storage. **Never** store bearer tokens in `localStorage`, `sessionStorage`, URLs, or packaged assets.
- **Controls**: segmented controls (`.mode-switch`, `.theme-segment`), pills, and buttons carry most choices; the Activity filter, Space Chat participant filter and narrow Settings navigation use styled native `<select>` controls.

### 3. Shared Visual and Interaction Rules

These rules make Quiet Precision actionable across the Canvas, List, workbench, and Workers surfaces. They complement the layout below; they do not change product semantics or introduce new UI capabilities.

#### Information hierarchy and density

- Keep the overview concise: identity, state, and one or two decision-relevant signals belong in the primary surface. Put secondary metadata, full Activity, raw JSON, and long Results in the appropriate workbench or reader view.
- Do not repeat the same fact in the Canvas, List, workbench, and status bar without a clear difference in aggregation or interaction. Each surface should add a distinct level of detail.
- Keep one visible entry per destination in the same context. Do not repeat an action row or mirror a panel’s navigation in its launcher. Keep shortcuts, context-specific links and narrow-screen replacements when they serve a distinct path.
- Use aligned columns for repeated records; follow the typography rules below.
- Prefer readable rows, section headings, and subtle dividers for operational data. Use a card when it represents a meaningful object or independently grouped surface, not as a wrapper around every field. Never nest decorative cards or double-frame a surface with borders, inset shadows or another rounded panel.
- Do not repeat a text prefix in every row when the column header already names it; reserve row prefixes for values that vary by record. Use distinct semantic SVG glyphs, not generic colored dots, to carry status.
- Keep empty collections quiet and scope-honest. Never use celebratory "all caught up" copy, and never present loading, error, stale, or filtered-out data as an empty collection; follow the component state contract below.
- Never fabricate a visual fact: do not tween a displayed metric from zero, invent completion percentages, render unknown as zero, or flatten multiple target delivery outcomes into one success indicator. Preserve each target's outcome, or an honest aggregate that keeps failure visible.
- Preserve the compact sizes defined in Tokens and Shared Controls. Density must come from hierarchy and alignment, not unreadably small text or undersized hit targets.

#### Typography and visual craft

- Use the existing semantic type roles in `apps/web/src/styles/tokens.css` (`--type-meta`, `--type-fact`, `--type-body`, `--type-item-title`, `--type-panel-title`) before selecting a raw scale step. Keep heading hierarchy consistent across surfaces. Distinguish primary and secondary content with weight, contrast, and spacing rather than arbitrary size changes.
- Keep compact labels and single-line controls optically centered. Give multi-line explanations, Markdown, and error details enough line height to read comfortably. Avoid tight line heights that clip glyphs, blanket uppercase, and arbitrary letter spacing; tracking adjustments must suit the actual typeface and role.
- Use system sans for UI labels, prose, and inline numbers; use system monospace for technical IDs, code, shortcuts, and aligned numeric readouts or metric columns. For changing numbers embedded in sans text (durations, counts, token usage), use `font-variant-numeric: tabular-nums` where supported. Align comparable numeric columns, keep units consistent, and reserve enough space for expected values; do not switch an existing aligned monospace metric to sans merely to add tabular numerals.
- Truncate only where space is genuinely constrained. Preserve access to the full value through the existing detail or accessible disclosure path; wrap long prose and provide local overflow for long code or identifiers where appropriate.
- Align text baselines, control edges, and repeated row content. Review the rendered result rather than relying on identical CSS dimensions alone. Keep border weight, padding, and nested corner geometry visually coherent; use the existing spacing and radius tokens.

#### Iconography

- Reuse the existing icon vocabulary and semantic status glyphs. A familiar action must retain the same icon across surfaces; do not introduce a competing glyph or icon family for novelty.
- Match size, stroke weight, optical weight, and alignment to adjacent text and neighboring controls. Give each Task status a distinct `16×16` semantic glyph with an accessible English name and visible English label in the workbench and status filters; compact icons must not imply compact hit targets.
- Do not communicate destructive intent solely through a decorative symbol.

#### SVG visual grammar

- **One shape, one semantic fact.** Give status, direction, occupancy, and comparison distinct silhouettes that remain distinguishable in grayscale; color reinforces a shape, never substitutes for one.
- Semantic status glyphs use `16×16` geometry, `1.5–1.6px` strokes, round caps and joins, and `currentColor`. Pair each glyph with a visible label or accessible name, and align its optical ink weight to adjacent text baselines and control edges without shrinking accessible hit targets.
- Handoff connectors encode direction explicitly: a single arrow for one target, a fork for multiple targets, a stop-bar when nothing is delivered, and an explicit rejection marker for each rejected target. Keep authored handoff tags distinct from Hub delivery receipts so a sender's claim never reads as delivery confirmation.
- Compact Worker capacity micro-grids use one cell per known Slot: solid for an active claim, a distinct double-bar for `idle` while it still occupies its Slot, a light track for known free capacity, and neutral with a visible `Stale` label for offline or stale inventory. Fall back to the aggregate `used/total` count when capacity exceeds `12` Slots, is unknown, or conflicts with reported claims.
- Draw progress and share bars only with a known, positive denominator. Use the displayed fraction on its real scale (e.g. cache hit on 0–100%), never the largest sample as a quota. Zero stays zero width; missing data stays `—` without a bar. Align unbounded durations and counts as tabular numbers. Comparative plots need explicit axes or a clearly stated basis, not progress styling.
- Empty states use quiet monochrome line art marked `aria-hidden`, one semantic cue, scope-honest copy, and a recovery action when one applies. Show this treatment only for a known-empty state, never for loading or error.
- Telemetry and observability charts use native SVG with tabular axes, muted gridlines, and keyboard- and hover-readable values. Do not add a heavy chart library for routine product views.

#### Surfaces, color, and shape

- Use semantic CSS custom properties from `apps/web/src/styles/tokens.css`. Do not add raw colors, one-off spacing, arbitrary radii, or local theme overrides when an existing token expresses the same role.
- Use the accent for interactive emphasis such as primary actions, focus, and selection. Do not use the accent as a substitute for Task, Worker, or connection-state semantics.
- Every meaningful status must remain understandable without color: pair its semantic color with the shared icon and visible label.
- Use restrained solid surfaces. Decorative gradients, glassmorphism, glowing or pulsing status rings, and excessive status colors are prohibited. Reserve shadows for overlays or an explicitly selected/elevated object; do not use shadow as the default separator between every content block.
- Use the shared radius scale consistently. Pills are for compact statuses, filters, and segmented choices; they are not a default shape for large content containers.

#### Component state contract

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

#### Interaction and accessibility

- Every meaningful pointer interaction must have a keyboard-accessible equivalent. Keep focus order aligned with visual reading order. Hover or highlighted backgrounds never replace the shared `:focus-visible` ring.
- Do not hide critical actions behind hover. A hover-revealed convenience action must also appear on keyboard focus and remain available through an accessible path on touch layouts.
- Give icon-only controls an accessible name. Pair status icons with visible text wherever the surrounding layout permits; tooltips are supplementary, not the only label.
- Overlays must define Escape behavior, focus entry, and focus restoration to the actual triggering control. Dismiss the originating popover before handing off to a workbench; its exit layer must not intercept clicks. Restore focus to the stable opener.

#### Micro-interactions

- Give buttons and icon buttons immediate hover, focus, and pressed feedback using the shared control styles. A pressed appearance acknowledges input, not successful execution. On `:active`, apply `scale(0.97)` to an inner content layer rather than the hit-target box; surrounding layout and the clickable area stay stationary.
- Gate pointer-hover affordances with `@media (hover: hover) and (pointer: fine)`; keep the same action reachable by keyboard focus and touch.
- For an accepted asynchronous operator action, show its scoped pending state and prevent accidental duplicate submission where necessary. Report success or failure only after the corresponding result is known. A copy action may briefly change its label or icon after confirmed clipboard success; failure must not appear as success.
- Apply the component state contract to tabs, segmented controls, and filters. On pointer-driven sibling switches, move the shared `SelectionLine` with `translate` and `scaleX`; content changes and keyboard navigation (`J` / `K`, arrows, and `Escape`) update state, focus, and selection immediately rather than waiting for the indicator.
- Keep filter-to-empty transitions scoped to the affected list: mark exiting layers `inert`, cancel stale exit motion immediately when the filter reverses, and preserve focus and readable state through the change.
- Anchor popovers and menus to their trigger. Keep entry and exit consistent with the existing overlay/focus contract; expanding a section should preserve its heading and surrounding context.
- Prefer local inline feedback for routine actions. Use existing notifications for outcomes needing attention, and explicit confirmation for consequential operations where the existing product contract requires it. Avoid repeated toasts for passive telemetry.

#### Perceived performance

- Acknowledge input immediately and render available context without waiting on unrelated requests or transitions. Keep loading and errors scoped to the affected region, rather than replacing an entire usable workspace.
- Preserve valid last-known content during refresh with an honest freshness indicator when appropriate. Reserve stable space for initial loading content; avoid flashing skeletons for background updates or imposing artificial loading delays.
- Keep scrolling, typing, dragging, and keyboard navigation responsive during streaming and animation. Prefer updating affected content only. Optimize demonstrable rendering problems rather than introducing speculative caching or animation infrastructure.

#### Motion

- No ambient animation or decorative looping effects, including infinite pulse rings and looping plan spinners. Do not animate unreported progress or execution activity. Prefer existing CSS; do not add an animation dependency or change backend/protocol behavior for decorative effects.
- Anchor every transition to the existing tokens in `apps/web/src/styles/tokens.css`: `--duration-fast` (`120ms`), `--duration-base` (`180ms`), `--ease-out`, `--ease-settle`, and `--ease-drawer`, plus the existing composite color and control transitions. Prefer fast for direct control feedback and base for meaningful surface changes. Do not create per-component timing scales.
- Resolve the entire theme in one paint, including portals and System changes. Use `--duration-paint` for color, background, border, SVG ink and shadow transitions. Pause them only through the theme repaint and restore hover feedback immediately afterwards.
- Restrict movement and emphasis animation to compositor-friendly `transform` and `opacity`; use the existing color transitions only for color feedback. Never use `transition: all`, bouncy springs, or staggered refresh waterfalls. For entry, exit, or expansion, tie the visual origin to the initiating control or existing surface; use layout animation only where the relationship is important and measurement cost is justified, and never animate high-frequency telemetry.
- Motion must be interruptible: a second click, new state, Escape, or direct manipulation takes precedence over an unfinished transition. Retarget or cancel stale motion instead of queuing animations. Do not defer focus, action availability, or state correctness until a transition ends.
- Limit simultaneous motion to the elements whose meaning changed. Do not replay entry effects on re-render or animate every numeric tick. Prefer immediate static changes when movement provides no benefit.
- Under `prefers-reduced-motion: reduce`, remove non-essential movement and filter-to-empty transitions while preserving the underlying state change, focus, and static selection indicators.

#### Real-time presentation and spatial continuity

- Preserve stable Task and Worker identities, selection, expansion, scroll position, and Canvas viewport across ordinary Snapshot and Activity updates. Update the affected fields in place; do not replay a whole view's entrance on refresh.
- Do not automatically reorder a list solely for visual effect. Where an existing sort or filter legitimately changes membership or position, keep the selected or focused item identifiable and avoid unnecessary displacement. Animate movement only if it improves comprehension and does not conflict with direct manipulation.
- In Activity, follow new entries only while the user is already following the live end; otherwise preserve the reading anchor and offer a non-disruptive way to return to the latest content when needed. Late updates to an existing entry must not reset its expansion or reorder the observed sequence.
- Keep Worker connectivity, approval, Slot occupancy, and execution observation distinct. An occupied Slot never proves active execution; `idle` still occupies its Slot, so free-capacity counts must include it. Reflect known capacity changes without inventing activity, health, or progress; show stale or unknown facts explicitly. Distinguish measured active execution time from elapsed wall time and Idle time.
- On reconnect, reconcile to the authoritative observation without presenting an intermediate empty state as fact. Surface the connection change locally, not through repeated animation across the fleet.

#### Brand expression

- Use the [static Myrlet mark](../../assets/brand/README.md) in product and public surfaces. Preserve the separate collar, transparent cutout, and theme-specific geometry. Inline icons inherit the surrounding text color.
- Keep operational status separate from branding. Scope each indicator to one observed resource and include a text label. The archived Status Face studies do not apply to this mark.

#### Responsive behavior

- Adapt information hierarchy rather than simply scaling the desktop layout down. Preserve Task identity, status, and the primary navigation path before secondary metadata.
- Collapse labels or secondary columns only when the same action and information remain accessible through an explicit accessible name, workbench, or supported compact control.
- Use the existing surface-width and stage-width behavior documented below. Add a new breakpoint only when a real layout transition requires it, and document the behavior it controls.
- Generalize every UI change across real Snapshot shapes, not only the happy path: `0`, `1`, and `50+` Tasks; more than `12` Worker Slots; offline, draining, and unknown Workers; missing telemetry; `0`, `1`, and `N` Rounds; and long CJK and ASCII titles and handles.
- Verify those shapes across `1440`, `768`, and `390` widths in both `Light` and `Dark`, checking overflow, clipped controls, inaccessible hover actions, focus traps, and content that silently disappears.
- Preserve the free-form draggable and zoomable `Topology` canvas, including viewport, selection and direct manipulation across live updates. Keep its camera when switching to `List` and back.

#### Use of external design references

External products are references for interaction and information-design patterns, not visual templates. Borrow useful approaches to task scanning, developer-oriented data presentation, dense detail panels, and operational status communication. Do not copy another product's brand colors, logo, proprietary typography, signature shapes, or page composition. Myrlet's tokens, architecture, and product semantics remain authoritative.

### 4. Space Information Architecture

The workspace has two projections, Topology and List. Task and Worker details share a centered floating workbench with a dimmed backdrop. Clicking the backdrop closes the topmost dialog. Opening a task leaves the canvas camera and History scroll position in place.

- **Topology** groups related tasks and arranges independent active tasks in a grid. Status counts describe canvas-eligible tasks. The History dock holds standalone and archived terminal tasks. In List, History covers all terminal tasks. It opens automatically when only historical tasks remain. History and the finder each offer an Include archived toggle. Hover reveals Copy ID and Open within fixed slots. Keep the camera tools in a compact bottom-left row with labelled icons. The zoom percentage resets to 100%. Keep Prompts in Settings. After 80 ms, related cards and edges stand out. Atlas card density is compact below 55% zoom, regular from 55% through 115%, and expanded above 115%; below 75% zoom, keep the status and title visible.
- **List** groups unarchived Tasks by Status (default), Worker or Role. Group by the reported Task Role and claimed Worker ID, not tags or routing preferences. Keep unclaimed Tasks and Tasks without a Role visible. Align status, title, tags, Worker, Role and measured Round facts; drop secondary columns on narrow screens. A row opens the Task workbench in display order. Under Worker, **Slots and timeline** shows Staging, claims in Slot order, capacity, telemetry and observed time ranges.
- **Settings** opens directly from one gear. Keep **This Browser**, **Spaces & Work** and **Hub Configuration** inside the dialog, using a grouped selector instead of the rail at 768px and below. Never duplicate the section list in a launcher menu.
- **Task finder** opens with `⌘K` or `Ctrl+K`. Search filters its tree. Use the arrow keys to highlight a row, `Enter` to open it or `Shift+Enter` to locate a row in the current projection.
- **Task workbench** opens directly from cards, List rows, History, the finder or active executions. Execution tasks have two views. **Overview** can compare two or more loaded Rounds by time, tokens, tools and files, preserving unknown values and file provenance. It shows progress, measured times, deliverables and expandable instructions. Drafts show instructions directly. Without deliverables, label any fallback output with its settled Round number, never as a Task Result. **Activity** owns the full stream and the paginated ascending Round selector (rail on desktop, menu on phones). A selected Round shows its own plan, Result and attributed events. Keep unattributed events in All rounds. Start `starting`, `running` and `closing` on Activity and other executions on Overview. Keep the chosen mode during live updates. Distinguish active execution time from wall-clock elapsed time and Idle, and show last-known lifecycle separately from current Worker connectivity and control availability. Show links and file metadata before the Markdown Task Result. Keep raw JSON, log download and any secondary Harness output in the task menu. A matching Markdown file may open the existing Hub Result when their SHA-256 values agree. Follow the [artifact safety contract](../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox). See the [workbench tests](../../apps/web/src/components/TaskWorkbench.test.tsx).
- **Workers workbench** opens from the Workers count, settings or a worker header. Keep the inventory rail and selected worker independently scrollable. Link known occupied slots to their tasks. Keep enrollment below the identity and synchronize CPU, memory and disk charts to the same sample. Only show administrative controls when [authorization](../architecture/authorization.md) is confirmed. Pairing, editing and worker JSON open as nested dialogs.
- **Inbox** is a shared operator view outside Space filters. Keep the selected message in place when new messages arrive. Retain list position, reading position and focus when returning from a linked Task. On narrow screens, show the list and reader one at a time. Make the shared marker an explicit action. Follow [Inbox authority](../architecture/authorization.md#inbox-authority) and the [message contract](../architecture/hub-api.md#operator-inbox).
- **Pending tasks** show their next useful fact. A Draft opens on its instructions with its manual trigger. Held tasks show the declared condition on each dependency. Queued tasks without activity show [Hub eligibility](../architecture/hub-api.md#eligibility-diagnostics). The Workers workbench can inspect [Space grants](../architecture/spaces.md#worker-space-grants) without changing canvas scope.
- **Keyboard** navigation uses `J` / `K` or `↓` / `↑` within each workbench, outside editable fields. `Escape` closes the top layer and returns focus to its opener. `?` opens shortcuts.

**Additional exclusions** (beyond the Task workspace boundary in Design Intent): graph canvas mutation/workflow editors, Saved Views managers, a raw SSE event browser (the former Events tab), static login topology diagrams, and production-bundled demo fixtures or component galleries (keep fixtures/galleries test-only).

#### Activity timeline

Render the [typed Activity item](../architecture/hub-api.md#activity-item) by `kind`, including the reported `output` kind. Keep the original `seq` order when a timestamp is missing, a later update completes an earlier row, multiple items share a receipt time, or source clocks disagree. Use one flat log line per event. Start with the native source timestamp when valid, otherwise the first Hub receipt timestamp, otherwise the sequence number, and identify which time source is shown. Then show the short kind, preview and available `durationMs` independently. Render generic tool calls by their reported name, input, output and error status. An `omitted` row shows the byte count and points to the raw archive. Keep the filter strip, density scrubber and run details accessible while scrolling. Offer measured tool calls by duration on demand; selecting one reveals its source without sorting the timeline. Preserve expansion across same-sequence corrections and allow gaps. When reading one Round, show that Round's reported `roundNumber` and mark an item whose reported `parentSeq` is visible above it as a native child by indentation only.

Messages use role-aware text presentation. Adjacent reasoning blocks start collapsed and retain their individual observations on expansion; an intervening action or message ends the group. Use a reported display summary or a simple thinking indicator. Mark bounded partial content as incomplete after an interruption. Background work has a single row that gains its outcome and duration on completion. Show standalone notices and explicit errors in sequence; render publication links only for HTTP(S). Lifecycle boundaries and grouped unknown types belong in the detailed view. Visual grouping preserves API counts, cursor order and row expansion across updates. All renderers use the normalized payload and work independently of raw archive download.

### 5. Frontend ownership

- Keep Base UI imports in `src/shared/ui/`. Its thin adapters own focus, dismissal and positioning. Shared controls accept values and callbacks and stay independent of Myrlet models, state and clients. Keep task links and worker capacity displays in their domains. Extract common UI when multiple consumers share a real interaction.
- `App` composes authentication and the workspace. `useHub` and its hooks own transport, Snapshot, SSE, permissions and request lifetimes. `useTaskDetail` owns the active request target and response fencing. `useWorkspaceStore` owns shared navigation, the canvas highlight and one top-level surface. `useWorkspaceNavigation` pairs reading actions with detail requests. Keep local interactions in React and release workspace caches and navigation on unmount.
- Prefer Snapshot fields. Supplement visible cards only for missing facts, reuse selected records and tree reads, and reconcile in-flight requests by task ID and version. Keep cancellation and concurrency limits in the data hooks. Context distributes the resulting projections.
- Views consume hooks and pure `src/model/` projections. Models can use protocol types and pure utilities. Keep React, network requests and component imports out of models. The Atlas owns viewport, gestures and saved positions. Split graph calculations, layout and rendering by responsibility. Prefer existing mechanisms over speculative wrappers or new frameworks. The Web build checks import direction with `check-imports.mjs`.
- `styles/tokens.css` owns shared tokens and `styles/tailwind.css` maps semantic utilities to those tokens and declares the cascade layer order. `styles/app.css` imports the shared token, base, component, and reduced-motion layers; feature styles live beside their components and are imported there. Keep tests beside their feature. See [Frontend test boundary](web-tests.md).

### 6. Verification

Before shipping a UI change:
1. Run the checks in [Development verification](verification.md#local-checks); the
   Web build is required because `hub` embeds `apps/web/dist`. For affected layouts, see the separate [geometry check](web-tests.md#geometry-check).
2. Pass all four Ego Lite gates in an isolated TaskSpace for the surfaces changed:
   - Click the real controls, compare destinations for duplicate actions, and verify hit targets, keyboard paths, dismissal and return focus.
   - Measure the rendered box model via CDP `getComputedStyle` and bounding rectangles. Check actual padding, gaps, borders, shadows, hit areas and any proportional widths against their denominators.
   - Capture high-resolution close-ups of the affected controls and states, not just full-page thumbnails. Keep sensitive workspace data out of shared evidence.
   - Exercise Light and Dark at `1440`, `768` and `390` widths, including System following the OS. Check theme changes frame by frame, narrow-screen overflow and truncation, clipped controls, static indicators and reduced motion.
3. Exercise representative real Snapshot shapes: `0`, `1`, and `50+` Tasks; more than `12` Worker Slots; offline, draining, and unknown Workers; missing telemetry; `0`, `1`, and `N` Rounds; and long CJK and ASCII titles and handles.
4. Exercise the relevant state transitions, rapid repeated interactions, and live updates while reading or manipulating the view. Check typography, optical ink weight, numerical stability, focus retention, and unintended layout shifts in the affected surfaces.
5. Verify Topology stays draggable and zoomable after a List round trip. Check all three List groups, row navigation, and the Worker slot timeline.
6. Verify filter-to-empty transitions are scoped and interruptible, exiting layers become `inert`, reversal cancels stale motion, and `prefers-reduced-motion: reduce` preserves state, focus, and static indicators.
7. Report automated tests, visual and state checks, and any checks not run honestly as separate evidence.
