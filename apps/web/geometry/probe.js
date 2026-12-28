// Browser measurements on the actual painted surfaces, not snapshots of class names.
// Checks are composed from probe/checks.js; every failure reports its selector
// and measured values while the geometry flow supplies scenario and viewport context.
import {
  checkAxis, checkCards, checkContrast, checkDrag, checkFocus, checkHitTargets,
  checkLayout, checkMotion, checkRuntime, checkStableY, checkTypography,
  checkVisibleRows, createAuditor,
} from './probe/checks.js';

export function audit(options) {
  const { width, theme, shell = '.workspace-root', panel, hit, text, icons, cards, axis, motion, focus, stableY, visibleRows, drag, typography } = options;
  const auditor = createAuditor();
  checkRuntime(auditor, { width, theme });
  checkLayout(auditor, { width, shell, panel });
  checkHitTargets(auditor, { hit });
  checkContrast(auditor, { text, icons });
  if (cards) checkCards(auditor, { width, cards });
  if (visibleRows) checkVisibleRows(auditor, { visibleRows });
  if (drag) checkDrag(auditor, { drag });
  if (typography) checkTypography(auditor, { typography });
  if (stableY) checkStableY(auditor, { stableY });
  if (axis) checkAxis(auditor, { axis });
  if (motion) checkMotion(auditor, { motion });
  if (focus) checkFocus(auditor, { focus });
  return { checks: auditor.checks, errors: auditor.errors };
}
