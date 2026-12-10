# Myrlet Design

**Quiet Precision — calm by default, alive when working.**

Myrlet is operational infrastructure for developers and operators. Its interfaces should make distributed work understandable, observable, and manageable without becoming a decorative dashboard or an Agent chat interface.

This document is the single source of truth for Myrlet's design principles and concrete [Web UI Design System](#web-ui-design-system). The [Product brief](PRODUCT.md) defines positioning and scope; the [architecture contract](docs/architecture/README.md) remains authoritative for all system facts, permissions, and supported operations. Design does not expand that contract.

## Principles

### 1. Clarity over decoration

Make the primary object, its observed state, and the next useful piece of context immediately recognizable. Every visual element should help users read, understand, navigate, or operate the system. Prefer removal over adding another visual layer.

### 2. Calm by default. Alive when working.

The interface should remain visually stable during ordinary monitoring. Use restrained, localized feedback to communicate real changes and user actions. An active system does not require an animated interface; avoid competing motion, ambient loops, and visual noise.

### 3. Motion carries meaning

Motion should explain a transition, preserve spatial continuity, or acknowledge an interaction. Keep it short, interruptible where applicable, and subordinate to direct interaction. Never delay a valid action merely to finish an animation. Respect reduced-motion preferences; the same information and actions must remain available without motion.

### 4. Typography is the interface

Use typography, alignment, spacing, and contrast to establish hierarchy before reaching for more cards, colors, or borders. Keep repeated records easy to scan and long-form content comfortable to read. Stabilize frequently changing numeric values and align comparable measurements. Follow the existing typography and spacing system rather than inventing a separate type scale.

### 5. Truthful by design

Present observed facts, not optimistic interpretations. Distinguish missing, stale, uncertain, and confirmed information. Never manufacture progress, execution activity, health, or success/failure verdicts from an unrelated state. Acknowledgment of a request is not confirmation of its outcome. Design must preserve the distinctions and authority boundaries in the architecture contract.

### 6. Density without clutter

Optimize for frequent operational use rather than marketing presentation. Keep primary information visible and secondary detail available through progressive disclosure. Preserve readable labels, useful context, and accessible controls. Density is achieved through hierarchy and alignment, not by shrinking text or hiding essential actions.

### 7. Consistency before novelty

Reuse established tokens, controls, icons, interaction behavior, and terminology. Improve a shared pattern at its existing owner when multiple surfaces need the same improvement. Introduce a new pattern only when an existing one cannot adequately address a concrete need. Treat external products as references for principles, not visual templates.

### 8. Details define quality

Care about optical alignment, text wrapping, focus, selection, press feedback, loading, empty and error states, and the transitions between them. Preserve the user's reading position, selection, and focus during live updates when possible. Quality comes from coherent details, not from the number of visual effects.

## Design practice

- **Visual language:** use the established brand, semantic colors, solid surfaces, and shared typography and spacing. The [brand assets](assets/brand/README.md) own the canonical mark; any runtime expression must remain separate from the static identity and must not replace explicit state labels.
- **Interaction:** make feedback immediate and proportionate. Use keyboard-accessible controls, visible focus, clear labels, and appropriate target sizes. Do not depend on hover or color alone.
- **Live data:** keep stable identities and layout during updates. Do not reset views or steal focus merely because data arrived. Preserve the distinction between live and last-known information, and let users read historical activity without unsolicited scrolling.
- **Motion:** prefer existing CSS and shared motion tokens. Add no animation framework or runtime dependency solely for decorative effects; justify any new dependency with a concrete need. Do not change backend behavior or the protocol merely to enable visual effects.
- **Responsive design:** adapt hierarchy to available space without silently removing essential information or functionality.
- **Accessibility:** treat keyboard interaction, readable contrast, accessible names, and reduced motion as part of the design, not an optional cleanup.

Concrete Web UI values and surface-specific rules are defined in the [Web UI Design System](#web-ui-design-system) below; the shared tokens and components implement them. Do not create a second token catalog or component specification.

## Design anti-patterns

Avoid decorative gradients, glows, glass effects, redundant cards, arbitrary radii, excessive status colors, theatrical page entrances, and animation on every live update. Do not add a new visual vocabulary for a single component, use fake data to make a view feel active, or turn operational activity into a generic chat feed.

These are defaults for product design, not a reason to rewrite a working interface without evidence of a problem.

## Applying these principles

Before changing a user-facing interface, read this document, including its applicable design-system rules. Inspect the current implementation and, where possible, the actual rendered interface. Preserve accepted decisions unless the change explicitly proposes and justifies a revision.

For a design change, identify the user problem, the existing pattern, the proposed improvement, and the states affected. Prefer the smallest useful change. Review the resulting interface against these principles, including relevant keyboard, appearance, responsive, live-update, and reduced-motion behavior. Report runtime observations separately from source inspection and automated checks; do not claim checks that did not run.

Keep unresolved explorations in their Issue or PR. Update this document when a new durable design rule is accepted, rather than duplicating it in implementation notes. Follow [documentation governance](docs/README.md) and the existing [verification process](docs/contributing/verification.md).

## Web UI Design System

Visual and interaction principles for the Myrlet Web UI (`apps/web/`, React/TypeScript/Vite served same-origin by `hub`, with an optional Tauri 2 desktop shell in a later iteration). The following specifications apply the principles above. Product semantics remain owned by the [canonical architecture](docs/architecture/README.md).

### 1. Design Intent — Quiet Precision

Apply Quiet Precision through the following Web-specific constraints.

- **Calm & precise**: restrained solid surfaces, clear labels, aligned identifiers, explicit state.
- **Truthful**: never invent percentages, step counts, running verdicts, or success/failure from `finished`, `cancelled`, or offline Workers.
- **Task workspace is strictly observational**: the Web UI is a fleet and Task monitor plus operator administration console, never a Task submission or live Harness control/chat surface. The workspace never creates, imports, cancels, finishes, or messages Tasks, adds subtasks, retries Executions, or changes Task status. Appended in-flight messages sent through the CLI appear passively in the Activity timeline. It may expose copy-to-CLI shortcuts, but copying a command never executes it. Worker, Prompt, capability, policy, and device administration remain separate, explicit controls in their dedicated surfaces and must use the Hub's authorization contract.
- **Accessible without color**: give every Task status a distinct 16px icon with an accessible English name, and show the visible English label in the Inspector and status filters; keep full keyboard reachability, visible focus rings, and reduced-motion support.
- **Avoid**: nested decorative cards, gradients/glows, ambient animation, hover-only critical actions, native `<select>` elements, or ad-hoc colors/spacing outside shared tokens.

#### Reading workflow facts

Explain `held` with the blocking dependency IDs and statuses, and `queued` with the Slot and capability requirements. Display a Worker assignment only for a committed Claim. Use the latest Hub Result in Task Detail, refresh it on invalidation, and remove it after a confirmed clear. A disconnected Hub leaves the last observation stale. The Web workspace remains a read-only monitor of Task lifecycle and execution data; submission, in-flight `append`, dependency edits, cancellation, and retry belong to the CLI.

### 2. Tokens and Shared Controls

- **Appearance**: exactly two visual themes — **light** and **dark** — selected by **System** (default, follows `prefers-color-scheme`), **Light**, or **Dark**. `useAppearance` writes the resolved value to `<html data-theme>` and persists the selected preference in `myrlet.theme`.
- **Brand**: `BrandMark` (the ant collaboration silhouette) paints with `currentColor`; `public/favicon.svg` mirrors the same path and swaps ink to `prefers-color-scheme`.
- **Fact wording**: Single formatting source for Task status (`Draft`, `Held`, `Queued`, `Dispatched`, `Finished`, `Cancelled`), Claim milestones, and Progress provenance.
- **Spacing scale**: `4px`, `8px`, `12px`, `16px`, `24px`. Compact desktop controls `28–32px`; dense rows `28–38px`.
- **Typography**: System sans for UI, monospace only for IDs, shortcuts, and aligned numbers.
- **Motion**: `120ms` / `180ms` for state changes; respect `prefers-reduced-motion`. No ambient animation.
- **Storage**: only non-sensitive view state is persisted — the appearance preference (`myrlet.theme`) and Board layout offsets (`myrlet.atlas.positions`). Neither the Web login credential nor its browser session is in JavaScript or web storage: the Hub keeps the credential server-side and sets only an opaque session in the HttpOnly `myrlet_admin` cookie. **Never** store bearer tokens in `localStorage`, `sessionStorage`, URLs, or packaged assets.
- **Controls**: no native `<select>` anywhere. Segmented controls (`.mode-switch`, `.theme-segment`), pills, and buttons carry every choice.

### 3. Shared Visual and Interaction Rules

These rules make Quiet Precision actionable across the Canvas, List, Inspector, and Workers surfaces. They complement the layout below; they do not change product semantics or introduce new UI capabilities.

#### Information hierarchy and density

- Design for operational scanning, not marketing presentation. A surface should make its primary object, current observed state, and most useful next piece of context easy to identify.
- Keep the overview concise: identity, state, and one or two decision-relevant signals belong in the primary surface. Put secondary metadata, full Activity, raw JSON, and long Results in the appropriate Inspector or reader view.
- Do not repeat the same fact in the Canvas, List, Inspector, and status bar without a clear difference in aggregation or interaction. Each surface should add a distinct level of detail.
- Use aligned columns for repeated records. Use the system monospace face only for IDs, code, shortcuts, and aligned numeric values; use the system sans face for labels and explanatory text.
- Prefer readable rows, section headings, and subtle dividers for operational data. Use a card when it represents a meaningful object or independently grouped surface, not as a wrapper around every field. Avoid nested decorative cards.
- Preserve the compact sizes defined in Tokens and Shared Controls. Density must come from hierarchy and alignment, not unreadably small text or undersized hit targets.

#### Typography and visual craft

- Use the existing semantic type roles in `styles/tokens.css` (metadata, facts, body, item title, panel title) before selecting a raw scale step. Keep heading hierarchy consistent across surfaces. Distinguish primary and secondary content with weight, contrast, and spacing rather than arbitrary size changes.
- Keep compact labels and single-line controls optically centered. Give multi-line explanations, Markdown, and error details enough line height to read comfortably. Avoid tight line heights that clip glyphs, blanket uppercase, and arbitrary letter spacing; tracking adjustments must suit the actual typeface and role.
- Use tabular numerals where the current font supports them for changing durations, counts, token usage, and comparable metrics; retain monospace for technical identifiers and code. Align comparable numeric columns, keep units consistent, and reserve enough space for expected values to avoid width changes on every update.
- Truncate only where space is genuinely constrained. Preserve access to the full value through the existing detail or accessible disclosure path; wrap long prose and provide local overflow for long code or identifiers where appropriate.
- Align text baselines, control edges, and repeated row content. Review the rendered result rather than relying on identical CSS dimensions alone. Keep border weight, padding, and nested corner geometry visually coherent; use the existing spacing and radius tokens.

#### Iconography

- Reuse the existing icon vocabulary and semantic status glyphs. A familiar action must retain the same icon across surfaces; do not introduce a competing glyph or icon family for novelty.
- Match size, stroke weight, optical weight, and alignment to adjacent text and neighboring controls. Maintain the existing 16px Task status icon contract; compact icons must not imply compact hit targets.
- Keep icon-only actions discoverable with accessible names and supplementary tooltips. Do not communicate selection, status, or destructive intent solely through a color or decorative symbol.

#### Surfaces, color, and shape

- Use semantic CSS custom properties from `apps/web/src/styles/tokens.css`. Do not add raw colors, one-off spacing, arbitrary radii, or local theme overrides when an existing token expresses the same role.
- Use the accent for interactive emphasis such as primary actions, focus, and selection. Do not use the accent as a substitute for Task, Worker, or connection-state semantics.
- Every meaningful status must remain understandable without color: pair its semantic color with the shared icon and visible label. Unknown, stale, offline, and zero are different facts.
- Establish hierarchy primarily through surface tone, borders, typography, and spacing. Reserve shadows for overlays or an explicitly selected/elevated object; do not use shadow as the default separator between every content block.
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

- Every meaningful pointer interaction must have a keyboard-accessible equivalent. Keep focus order aligned with visual reading order and preserve visible focus rings.
- Hover is transient feedback; selection is explicit state. Do not use hover styling to imply that an object is selected or that an operation has been committed.
- Do not hide critical actions behind hover. A hover-revealed convenience action must also appear on keyboard focus and remain available through an accessible path on touch layouts.
- Give icon-only controls an accessible name. Pair status icons with visible text wherever the surrounding layout permits; tooltips are supplementary, not the only label.
- Overlays must define Escape behavior, focus entry, and focus restoration to the actual triggering control. Keep the existing Inspector and Workers overlay interaction contracts.
- Task observation and operator administration are separate interaction domains. Never add Task lifecycle or live-Harness controls — create, import, append, cancel, finish, retry, or dependency edits — to the Task workspace; keep explicitly authorized administration in its dedicated surfaces.

#### Micro-interactions

- Give buttons and icon buttons immediate hover, focus, and pressed feedback using the shared control styles. A pressed appearance acknowledges input, not successful execution. Avoid feedback that shifts surrounding layout or moves the hit target.
- For an accepted asynchronous operator action, show its scoped pending state and prevent accidental duplicate submission where necessary. Report success or failure only after the corresponding result is known. A copy action may briefly change its label or icon after confirmed clipboard success; failure must not appear as success.
- Keep selection indicators for tabs, segmented controls, and filters distinct from hover. A moving indicator is optional when it clarifies selection; selected content and keyboard navigation must update without waiting for its animation.
- Anchor popovers and menus to their trigger. Keep entry and exit consistent with the existing overlay/focus contract; expanding a section should preserve its heading and surrounding context. Never require a hover animation to reveal an essential action.
- Prefer local inline feedback for routine actions. Use existing notifications for outcomes needing attention, and explicit confirmation for consequential operations where the existing product contract requires it. Avoid repeated toasts for passive telemetry.

#### Perceived performance

- Acknowledge input immediately and render available context without waiting on unrelated requests or transitions. Keep loading and errors scoped to the affected region, rather than replacing an entire usable workspace.
- Preserve valid last-known content during refresh with an honest freshness indicator when appropriate. Reserve stable space for initial loading content; avoid flashing skeletons for background updates or imposing artificial loading delays.
- Keep scrolling, typing, dragging, and keyboard navigation responsive during streaming and animation. Prefer updating affected content only. Optimize demonstrable rendering problems rather than introducing speculative caching or animation infrastructure.

#### Motion

- Use the shared motion tokens for ordinary state and control transitions. Keep motion short and purposeful; do not add ambient animation or decorative looping effects.
- Motion may explain a real state change, a live relationship, or user-triggered navigation. It must not imply progress or execution activity that the Hub has not reported.
- Use the existing fast/base durations and easing curves (`--duration-fast`, `--duration-base`, `--ease-out`, `--ease-drawer`). Prefer the fast transition for ordinary control feedback and the base transition for meaningful surface changes. Do not create per-component timing scales or add spring physics by default.
- For entry/exit or expansion, keep the visual origin tied to the initiating control or existing surface. Prefer explicit property transitions (opacity, transform, colors) over `transition: all`; use layout animation only where the relationship is important and measurement cost is justified. Avoid animating size changes on high-frequency telemetry.
- Motion must be interruptible: a second click, new state, Escape, or direct manipulation takes precedence over an unfinished transition. Retarget or cancel stale motion instead of queuing animations. Do not defer focus, action availability, or state correctness until a transition ends.
- Limit simultaneous motion to the elements whose meaning changed. Do not stagger routine live updates, replay entry effects on re-render, or animate every numeric tick. Prefer immediate static changes when movement provides no benefit.
- Respect `prefers-reduced-motion`; reduce or remove non-essential movement without removing the underlying state change or information.

#### Real-time presentation and spatial continuity

- Preserve stable Task and Worker identities, selection, expansion, scroll position, and Canvas viewport across ordinary Snapshot and Activity updates. Update the affected fields in place; do not replay a whole view's entrance on refresh.
- Do not automatically reorder a list solely for visual effect. Where an existing sort or filter legitimately changes membership or position, keep the selected or focused item identifiable and avoid unnecessary displacement. Animate movement only if it improves comprehension and does not conflict with direct manipulation.
- In Activity, follow new entries only while the user is already following the live end; otherwise preserve the reading anchor and offer a non-disruptive way to return to the latest content when needed. Late updates to an existing entry must not reset its expansion or reorder the observed sequence.
- Keep Worker connectivity, approval, Slot occupancy, and execution observation distinct. An occupied Slot or dispatched Task does not by itself prove active execution. Reflect known capacity changes without inventing activity, health, or progress; show stale or unknown facts explicitly.
- On reconnect, reconcile to the authoritative observation without presenting an intermediate empty state as fact. Surface the connection change locally, not through repeated animation across the fleet.

#### Brand expression

- Keep official branding static. If a product status indicator uses the existing Status Face family, follow the [state-to-face mapping](assets/brand/expressions/README.md#state-to-face-mapping) and [motion specification](assets/brand/expressions/motion-spec.md). They own the approved geometry, expression mapping, and face-specific motion exception.
- Scope a runtime expression to one observed resource; never let a Hub face imply Worker execution state or vice versa. Keep explicit status labels, and use the static Default mark where no supported mapping exists. Do not introduce new operational states solely for animation.
- Runtime expressions are optional enhancements, not a requirement to animate the logo or ship a new component. Do not add independent eye loops, emotional expressions, or decorative idle motion outside the existing brand guidance.

#### Responsive behavior

- Adapt information hierarchy rather than simply scaling the desktop layout down. Preserve Task identity, status, and the primary navigation path before secondary metadata.
- Collapse labels or secondary columns only when the same action and information remain accessible through an explicit accessible name, Inspector, or supported compact control.
- Use the existing surface-width and stage-width behavior documented below. Add a new breakpoint only when a real layout transition requires it, and document the behavior it controls.
- Verify narrow layouts for overflow, clipped controls, inaccessible hover actions, focus traps, and content that silently disappears.

#### Use of external design references

External products are references for interaction and information-design patterns, not visual templates. Borrow useful approaches to task scanning, developer-oriented data presentation, dense detail panels, and operational status communication. Do not copy another product's brand colors, logo, proprietary typography, signature shapes, or page composition. Myrlet's tokens, architecture, and product semantics remain authoritative.

### 4. Space Information Architecture

The workspace is a full-bleed **spatial canvas** workspace beneath a compact two-row top chrome (primary navigation bar for brand, `Workers`, `Prompts`, and Settings; secondary filter bar for `All`/`Active` perspective, multi-select `Status` menu, `Space` picker, and the `List` (`⌘K`) finder trigger), paired with a bottom-left canvas control cluster (`OVERVIEW` minimap, zoom, `Fit`, `Related nodes`, `Rearrange`, `Restore`, and relationship legend) and a bottom status bar (`Hub`, `Workers`, and matching count).

- **Two spatial zones**: Zone 1 frames each Task tree in a group frame with a title band, a multi-segment aggregate bar (one segment per Task, tinted by state), truthful per-state counts (`dispatched`, `queued`, `held`, `ended`, `cancelled`), and a counter-scaled collapse toggle that stays clickable across zoom levels without moving other zones; Zone 2 places standalone Tasks in a responsive multi-column grid beside or below Zone 1. Every matched Task, including terminal history, remains on the canvas at full text contrast (`opacity: 1`); there is no separate archive projection.
- **Canvas interaction & readable floor**: non-adjacent same-column dependency edges route through a right-side gutter channel in neutral slate (`--atlas-edge-dependency`) so curves never cross card text or collide with `queued` amber; hovering or selecting a Task highlights its lineage (and flows active `dispatched` edges only while highlighted); dragging a card re-routes edges live and reveals `Restore`; both initial framing and `Fit` respect the `0.75` readable scale floor (`minScale` for manual zoom remains `0.25`), while the `OVERVIEW` minimap provides whole-board navigation.
- **Task List Panel (`List` / `⌘K`)**: A centered `aria-modal` tree finder (`role="tree"` / `role="treeitem"`) with an Escape layer and focus return, live search filtering, `Task`, `Worker`, `Steps`, and `Updated` aligned columns on desktop, keyboard navigation (`↑`/`↓`), `Enter` to fly the canvas to a Task, and `Shift+Enter` or the row-end button to open Task Detail directly. The workbench sheet, not this panel, is what marks the background `inert`.
- **Task Detail & Peek Inspector**: Clicking a Task opens the centered workbench modal (adaptive height up to `86vh`, immediate loading skeleton, Overview and Activity tabs, inline JSON toggle, and eager Markdown Result reader with `← Back to task`). The floating Peek Inspector clears the bottom status bar so status counts remain unobstructed. See the [panel tests](apps/web/src/components/TaskDetailPanel.test.tsx).
- **Workers**: Opens a centered master–detail modal overlay with Worker inventory, approval state, and occupied or available Slots. Reported Executor entries show their kind and advisory `models` list read-only; an empty list reads as the Harness default. A unified `useEscapeLayer` stack dismisses `Pair a Worker` → Worker Detail drawer → Workers overlay in strict order, and on desktop the detail drawer sits beside the table rather than overlapping columns. The [authorization contract](docs/architecture/authorization.md) defines who can perform each action.
- **Keyboard**: Use `⌘K` / `Ctrl+K` for the Task finder and `?` for the shortcut sheet. `Escape` dismisses the topmost active overlay layer before clearing filters or selection.

**Excluded from the UI**: Task creation/import/cancel/finish/subtask/retry entry points, live Harness control/chat panels, graph canvas mutation/workflow editors, Saved Views managers, a raw SSE event browser (the former Events tab), static login topology diagrams, and production-bundled demo fixtures or component galleries (keep fixtures/galleries test-only).

#### Activity timeline

Render the [typed Activity item](docs/architecture/hub-api.md#activity-item) by `kind`. Keep the original `seq` order when a timestamp is missing or a later update completes an earlier row. Use one compact action row for commands, file reads, file changes and other tools: action and icon at the start, original command or path in the middle, available range, counts, exit code or duration at the end. The row expands to show the available details. A read range describes the requested window; an open-ended read starting at line 1 may display `L1+`. A file change shows per-path counts such as `+12 −3` only when known. For partial multi-file totals, label the partial coverage or omit the total.

Messages use role-aware text presentation. Adjacent reasoning blocks start collapsed and retain their individual observations on expansion; an intervening action or message ends the group. Use a reported display summary or a simple thinking indicator. Mark bounded partial content as incomplete after an interruption. Background work has a single row that gains its outcome and duration on completion. Show standalone notices and explicit errors in sequence; render publication links only for HTTP(S). Lifecycle boundaries and grouped unknown types belong in the detailed view. Visual grouping preserves API counts, cursor order and row expansion across updates. All renderers use the normalized payload and work independently of raw archive download.

### 5. Frontend ownership

- `App` composes the authentication gate and authenticated workspace. Its hooks own the Hub session and notifications across workspace mounts. `useHub` owns Snapshot, SSE, and enrollment. `useTaskDetail` owns selection and its reads.
- The authenticated workspace owns Board/List mode, status filtering, tree expansion and Inspector behavior. The Task Detail panel owns the task view, execution details, and Result Reader interactions. Worker search belongs to Workers, with confirmation state local to each Worker card.
- The Atlas owns its viewport, pointer gestures, and saved positions. List, Task Detail and Atlas share Task ordering and parent indexing. Each view projects those relationships for its own presentation.
- `styles/app.css` imports feature styles in cascade order. `styles/tokens.css` defines the shared tokens. Tests are colocated with the feature they cover (`*.test.ts` / `*.test.tsx`), with workspace flows covering the integration; see [Frontend test boundary](apps/web/TESTS.md).

### 6. Verification

Before shipping a UI change:
1. Run the frontend typecheck, unit tests, and production build (`apps/web`), plus the Rust workspace checks (`hub` embeds `apps/web/dist`).
2. Inspect the running Web UI in both resolved appearances (light and dark, including System following the OS) at desktop widths, checking keyboard focus, truncation, and reduced motion.
3. Exercise the relevant state transitions, rapid repeated interactions, and live updates while reading or manipulating the view. Check typography, optical alignment, numerical stability, focus retention, and unintended layout shifts in the affected surfaces.
4. Report automated tests and visual checks honestly as separate evidence.
