---
name: myrlet-design
description: Design, implement, refine and review Myrlet's Web UI in apps/web (React, TypeScript, and Vite) using the Quiet Precision design system.
---

# Myrlet Design

Use this skill for visual or interaction work in `apps/web/`: new screens, layout changes, component work, visual refinement, motion, accessibility, responsive behavior, UI refactors, and design reviews.

## Mandatory references

Read these repository files before changing the UI:

- `DESIGN.md` — canonical design principles and Web UI Design System.
- `docs/architecture/README.md` — canonical product boundaries and non-goals.
- `apps/web/src/styles/tokens.css` — implemented semantic tokens and theme values.
- The relevant feature component and styles under `apps/web/src/` — current ownership and cascade are authoritative for implementation details.

Do not assume that a pattern from another frontend framework or component library is available in this project. Verify component behavior against the existing React implementation and repository dependencies. The Web UI uses React, TypeScript, and Vite; NSH-specific instructions do not apply to this application.

## Design workflow

1. Inspect the target screen, neighboring components, state owner, and relevant styles. Identify the primary user task and authoritative data source.
2. Apply [the design principles](../../DESIGN.md#principles) and [Web UI Design System](../../DESIGN.md#web-ui-design-system). Use the component state contract and relevant craft, interaction, motion, live-data, and responsive rules there as the implementation checklist.
3. For Task and Worker presentation, follow [Reading workflow facts](../../DESIGN.md#reading-workflow-facts) and the canonical architecture. Keep the change within the requested scope.
4. Add deterministic tests for changed behavior and state transitions. Follow [UI verification](../../DESIGN.md#6-verification) and the repository verification instructions.

## Review output

Identify the affected surface, the design or architecture rule, the observed problem, and a focused recommendation. Review in the decision-priority order of the six design principles, then check the applicable concrete Web UI rules and verification evidence. Classify findings under the repository's P0–P3 review policy. Distinguish rendered observations, source inspection, and executed tests.
