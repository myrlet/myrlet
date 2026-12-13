import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { ProgressStep } from '../../api/types';
import { PlanSection } from './ExecutionPlan';

afterEach(cleanup);

/** Ten steps keep the plan above the long-plan threshold. */
function longPlan(statuses: readonly ProgressStep['status'][]): ProgressStep[] {
  return statuses.map((status, i) => ({index: i + 1, title: `Step ${i + 1}`, estimateMin: 1, status}));
}

function foldedPrefix(container: HTMLElement): HTMLDetailsElement | null {
  return container.querySelector<HTMLDetailsElement>('details.plan-finished-prefix');
}

function stepIndexes(root: ParentNode): (string | null)[] {
  return Array.from(root.querySelectorAll('.overview-plan-step'), row => row.getAttribute('data-step-index'));
}

describe('finished prefix of a long execution plan', () => {
  it('folds only the resolved run before the first unfinished step, closed until opened', () => {
    const steps = longPlan([
      'done', 'skipped', 'done', 'running', 'pending',
      'done', 'pending', 'pending', 'pending', 'pending',
    ]);
    const view = render(<PlanSection status="dispatched" steps={steps} />);
    const folded = foldedPrefix(view.container)!;

    expect(folded.open).toBe(false);
    expect(folded.querySelector('summary')?.textContent).toContain('2 steps done · 1 skipped');
    expect(stepIndexes(folded)).toEqual(['1', '2', '3']);

    // The done step after the first unfinished row stays in the main list.
    const main = screen.getByRole('list', {name: 'Harness reported steps'});
    expect(stepIndexes(main)).toEqual(['4', '5', '6', '7', '8', '9', '10']);

    fireEvent.click(folded.querySelector('summary')!);
    expect(folded.open).toBe(true);
    expect(stepIndexes(folded)).toEqual(['1', '2', '3']);
  });

  it('does not fold a resolved prefix shorter than two steps or an all-resolved plan', () => {
    const oneResolved = longPlan(['done', 'running', 'pending', 'pending', 'pending',
      'pending', 'pending', 'pending', 'pending', 'pending']);
    const first = render(<PlanSection status="dispatched" steps={oneResolved} />);
    expect(foldedPrefix(first.container)).toBeNull();
    expect(stepIndexes(screen.getByRole('list', {name: 'Harness reported steps'}))).toHaveLength(10);
    first.unmount();

    const allResolved = longPlan(Array(10).fill('done'));
    const second = render(<PlanSection status="dispatched" steps={allResolved} />);
    expect(foldedPrefix(second.container)).toBeNull();
  });

  it('keeps a manually opened prefix open across refreshes of the same dispatched plan', () => {
    const steps = longPlan(['done', 'done', 'running', 'pending', 'pending',
      'pending', 'pending', 'pending', 'pending', 'pending']);
    const view = render(<PlanSection status="dispatched" steps={steps} />);
    const folded = foldedPrefix(view.container)!;
    fireEvent.click(folded.querySelector('summary')!);
    expect(folded.open).toBe(true);

    view.rerender(<PlanSection status="dispatched" steps={steps.map(step => ({...step}))} />);
    expect(foldedPrefix(view.container)?.open).toBe(true);
    expect(stepIndexes(foldedPrefix(view.container)!)).toEqual(['1', '2']);
  });

  it('shows both the reported duration and the estimate inline on the step row', () => {
    const steps: ProgressStep[] = [
      {index: 1, title: 'Build', status: 'done', startedAtMs: 0, estimateMin: 2, endedAtMs: 180_000},
      {index: 2, title: 'Ship', estimateMin: 1, status: 'running'},
    ];
    const view = render(<PlanSection status="dispatched" steps={steps} />);
    const row = view.container.querySelector<HTMLElement>('[data-step-index="1"]')!;

    expect(row.querySelector('.overview-plan-duration')?.textContent).toBe('3m / Est. 2m');
    expect(row.querySelector('.overview-plan-detail')).toBeNull();
  });
});

it('starts a completed six-step plan folded and opens a plan with a blocked step', () => {
  const steps = longPlan(Array(6).fill('done'));
  const view = render(<PlanSection status="finished" steps={steps} />);
  const disclosure = screen.getByText('Expand all').closest('details')!;
  expect(disclosure.open).toBe(false);
  fireEvent.click(screen.getByText('Expand all'));
  expect(disclosure.open).toBe(true);
  view.rerender(<PlanSection status="dispatched" steps={longPlan([...Array(5).fill('done'), 'blocked'])} />);
  expect(screen.queryByText('Expand all')).toBeNull();
  expect(view.container.querySelector<HTMLDetailsElement>('.overview-plan-disclosure')?.open).toBe(true);
});
