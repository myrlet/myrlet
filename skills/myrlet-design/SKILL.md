---
name: myrlet-design
description: Design, implement, refine and review Myrlet's Web UI in apps/web (React, TypeScript, and Vite) using the Quiet Precision design system.
---

# Myrlet Design

Use this skill for visual or interaction work in `apps/web/`: new screens, layout changes, component work, visual refinement, motion, accessibility, responsive behavior, UI refactors, and design reviews.

## Mandatory references

Read these repository files before changing the UI:

- `docs/design/ui-system.md` — normative visual and interaction system.
- `docs/architecture/README.md` — canonical product boundaries and V1 non-goals.
- `apps/web/src/styles/tokens.css` — implemented semantic tokens and theme values.
- The relevant feature component and styles under `apps/web/src/` — current ownership and cascade are authoritative for implementation details.

Do not assume that a pattern from another frontend framework or component library is available in this project. Verify component behavior against the existing React implementation and repository dependencies. The Web UI uses React, TypeScript, and Vite; NSH-specific instructions do not apply to this application.

## Design workflow

1. Inspect the target screen, neighboring components, current theme, state owner, and relevant styles before proposing a change.
2. Identify the primary user task, displayed object, authoritative data source, and the states the screen can actually observe.
3. Follow **Quiet Precision**: calm, precise, dense-but-readable, operational, and truthful. Prefer hierarchy, alignment, and clear state communication over decoration.
4. Reuse semantic tokens and existing shared patterns. Do not introduce raw colors, arbitrary radii, ad-hoc typography, or page-specific variants when an existing token or component already expresses the need.
5. Specify the component-state coverage before implementation: default, hover, focus, selected, disabled, loading, empty, error, stale/disconnected, unknown, and partial/truncated where applicable.
6. Define the motion inventory for user actions, selections, live updates, overlays, and layout changes. Include `prefers-reduced-motion` behavior; never use animation to imply unreported execution progress.
7. Keep the change within the requested scope. Do not turn a focused UI task into a wholesale redesign or introduce new product capabilities.
8. Add deterministic tests for behavior and state transitions. Keep test fixtures and previews out of production bundles.
9. Run the frontend checks from `apps/web/`: `npm run typecheck`, `npm test`, and `npm run build`. Run Rust workspace checks when the change affects Rust code or Hub build integration.
10. Inspect the actual Web UI in light and dark themes at representative desktop and narrow widths. Check keyboard navigation, focus restoration, truncation, overflow, and reduced motion. Report automated checks and visual inspection separately; do not claim a visual check that was not performed.

## Product truth

Use the [UI data semantics](../../docs/design/ui-system.md#reading-workflow-facts) and canonical architecture when presenting the agent workflow.

- Keep Task, Delivery, Execution, and Session distinct.
- A wakeup leaves a Task queued. Only a committed Delivery establishes an assignment, and the Hub's observation may lag the Worker.
- Preserve stale, missing, and uncertain states explicitly. Do not turn missing progress into a percentage or `finished` / `cancelled` into a success/failure verdict.
- Do not infer process termination from Worker connectivity, or Worker health from Hub connectivity.
- Do not invent Task, Delivery, Execution, Worker, progress, authorization, or lifecycle facts.

## Review output

Review in this order:

1. Product task and information hierarchy.
2. Domain truth, source-of-truth boundaries, and state ownership.
3. Reuse of semantic tokens and shared components.
4. Component states, keyboard interaction, focus, and accessibility.
5. Responsive behavior and overflow.
6. Motion and reduced-motion behavior.
7. Actual target screenshots and verification evidence.

Classify findings under the repository's P0–P3 review policy. A visually plausible screenshot is not proof that keyboard, focus, responsive layout, dynamic content, or failure states work.
