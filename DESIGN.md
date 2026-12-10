# Myrlet Design Principles

**Quiet Precision — calm by default, alive when working.**

Myrlet is operational infrastructure for developers and operators. Its interfaces should make distributed work understandable, observable, and manageable without becoming a decorative dashboard or an Agent chat interface.

This document owns the cross-surface design principles. The [Web UI Design System](docs/design/ui-system.md) owns concrete Web UI rules, tokens, component behavior, and layout. The [Product brief](PRODUCT.md) defines positioning and scope; the [architecture contract](docs/architecture/README.md) remains authoritative for all system facts, permissions, and supported operations. Design does not expand that contract.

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

Concrete values and surface-specific rules belong in the [Web UI Design System](docs/design/ui-system.md) and its implementation. Do not create a second token catalog or component specification here.

## Design anti-patterns

Avoid decorative gradients, glows, glass effects, redundant cards, arbitrary radii, excessive status colors, theatrical page entrances, and animation on every live update. Do not add a new visual vocabulary for a single component, use fake data to make a view feel active, or turn operational activity into a generic chat feed.

These are defaults for product design, not a reason to rewrite a working interface without evidence of a problem.

## Applying these principles

Before changing a user-facing interface, read this document and the applicable design-system rules. Inspect the current implementation and, where possible, the actual rendered interface. Preserve accepted decisions unless the change explicitly proposes and justifies a revision.

For a design change, identify the user problem, the existing pattern, the proposed improvement, and the states affected. Prefer the smallest useful change. Review the resulting interface against these principles, including relevant keyboard, appearance, responsive, live-update, and reduced-motion behavior. Report runtime observations separately from source inspection and automated checks; do not claim checks that did not run.

Keep unresolved explorations in their Issue or PR. Update the owning design document when a new durable rule is accepted, rather than duplicating it in implementation notes. Follow [documentation governance](docs/README.md) and the existing [verification process](docs/contributing/verification.md).
